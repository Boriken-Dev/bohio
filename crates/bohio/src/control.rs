//! The control stream (`bohio/1`): hello, info and the small filesystem calls, one request and
//! one response per call.

#![forbid(unsafe_code)]

use std::sync::Arc;

use bohio_proto::control::{Call, Reply, Request, Response};
use bohio_proto::info::Info;
use bohio_proto::{ErrorBody, ErrorCode, PROTOCOL_VERSION, decode, encode};
use coqui_transport::{Channel, Failure};

use crate::fs;
use crate::policy::{Grant, Permission};
use crate::stream::{message_limit, send_waiting};

/// What [`serve`] needs besides the stream.
#[derive(Debug, Clone, Copy)]
pub struct Context<'a> {
    /// The filesystem engines' context: the peer's grant, the `[filesystem]` settings and the
    /// transfer bound.
    pub filesystem: fs::Context<'a>,
    /// What `info` answers.
    pub info: &'a Info,
    /// Where the peer's grant is read before each call, so a grant narrowed while the stream is open
    /// applies to its next call; `filesystem.grant` is used when absent.
    pub current: Option<Current<'a>>,
    /// What `info` says of the desktop to a peer with a given grant, asked at every `info`; `info.gui` is used when absent.
    pub gui: Option<GuiProbe<'a>>,
    /// What `info` says of the sources to a peer with a given grant, asked at every `info`; none is reported when absent.
    pub access: Option<AccessProbe<'a>>,
    /// Which files source a call names; the stream's own (`filesystem.source`) serves every call when absent.
    pub files: Option<FilesProbe<'a>>,
    /// The node's sessions and the peer asking, for `sessions` and `end_session`; they are `unsupported` when absent.
    pub sessions: Option<SessionsView<'a>>,
    /// The host's own `PATH`, where `which` looks; `which` is `unsupported` when absent.
    pub path: Option<&'a std::ffi::OsStr>,
}

/// The node's detached sessions, as the peer on this stream may use them.
#[derive(Clone, Copy)]
pub struct SessionsView<'a> {
    /// The sessions.
    pub registry: &'a crate::session::Sessions,
    /// The peer's id as text: a peer lists and ends the sessions it owns.
    pub peer: &'a str,
}

impl core::fmt::Debug for SessionsView<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("SessionsView")
    }
}

/// The sources part of `info` for a grant, as it is now.
#[derive(Clone, Copy)]
pub struct AccessProbe<'a>(pub &'a dyn Fn(&Grant) -> bohio_proto::info::AccessInfo);

impl core::fmt::Debug for AccessProbe<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("AccessProbe")
    }
}

/// The files source a call names, for a grant as it is now: the default source when the call names none. It is asked for calls
/// that use one.
#[derive(Clone, Copy)]
pub struct FilesProbe<'a>(pub &'a dyn Fn(&Grant, Option<&str>) -> fs::Picked);

impl core::fmt::Debug for FilesProbe<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("FilesProbe")
    }
}

/// The desktop part of `info` for a grant, as it is now.
#[derive(Clone, Copy)]
pub struct GuiProbe<'a>(pub &'a dyn Fn(&Grant) -> bohio_proto::gui::GuiInfo);

impl core::fmt::Debug for GuiProbe<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("GuiProbe")
    }
}

/// The peer's grant as it is now, or the error to answer a call with when it cannot be read.
#[derive(Clone, Copy)]
pub struct Current<'a>(pub &'a dyn Fn() -> Result<Grant, ErrorBody>);

impl core::fmt::Debug for Current<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Current")
    }
}

/// Serves one `bohio/1` stream until the peer closes it or it fails, answering each request in
/// the order it arrives; returns how many it answered.
///
/// A request that cannot be read is answered with id `0` and `bad_request`. `hello` needs no
/// permission, `info` needs `info`, and each filesystem call needs what [`fs::call`] checks. A
/// reply too large for the stream is replaced by an `internal` error. The stream is not closed.
pub fn serve(channel: &Arc<dyn Channel>, context: &Context<'_>) -> u64 {
    let poll = context.filesystem.config.poll_interval.0;
    let idle = context.filesystem.config.idle_timeout.0;
    let limit = message_limit(channel.as_ref());
    let mut answered = 0_u64;
    loop {
        let frame = match channel.receive(Some(poll)) {
            Ok(Some(frame)) => frame,
            Err(Failure::Timeout) if !channel.is_closed() => continue,
            _ => return answered,
        };
        let response = match decode::<Request>(&frame) {
            Ok(request) => {
                let id = request.id;
                match answer(context, &request.call, request.source.as_deref(), limit) {
                    Ok(reply) => Response::ok(id, reply),
                    Err(error) => Response::failed(id, error),
                }
            }
            Err(_) => Response::failed(
                0,
                ErrorBody::new(ErrorCode::BadRequest, "the request cannot be read"),
            ),
        };
        let id = response.id;
        let mut bytes = encode(&response).unwrap_or_default();
        if bytes.is_empty() || bytes.len() > limit {
            let error = ErrorBody::new(ErrorCode::Internal, "the reply does not fit the stream");
            bytes = encode(&Response::failed(id, error)).unwrap_or_default();
        }
        if !send_waiting(channel.as_ref(), &bytes, poll, idle) {
            return answered;
        }
        answered += 1;
    }
}

fn answer(
    context: &Context<'_>,
    call: &Call,
    source: Option<&str>,
    limit: usize,
) -> Result<Reply, ErrorBody> {
    let grant = match context.current {
        Some(current) => (current.0)()?,
        None => context.filesystem.grant.clone(),
    };
    let uses_files = !matches!(
        call,
        Call::Hello { .. }
            | Call::Info
            | Call::Stats
            | Call::Which { .. }
            | Call::Sessions
            | Call::EndSession { .. }
    );
    // Opening a source may read its secret, and every call after this one waits for it.
    let picked = context.files.filter(|_| uses_files);
    let picked = picked.map(|probe| (probe.0)(&grant, source));
    let filesystem = fs::Context {
        grant: &grant,
        source: picked
            .as_ref()
            .map_or(context.filesystem.source, fs::Picked::by_ref),
        ..context.filesystem
    };
    answer_with(context, filesystem, call, limit)
}

fn answer_with(
    context: &Context<'_>,
    filesystem: fs::Context<'_>,
    call: &Call,
    limit: usize,
) -> Result<Reply, ErrorBody> {
    let (info, gui, access) = (context.info, context.gui, context.access);
    match call {
        Call::Sessions | Call::EndSession { .. } => {
            let Some(view) = context.sessions else {
                return Err(ErrorBody::new(
                    ErrorCode::Unsupported,
                    "this host does not run sessions",
                ));
            };
            if !filesystem.grant.allows(Permission::Session) {
                return Err(ErrorBody::new(
                    ErrorCode::Denied,
                    "this peer does not hold session",
                ));
            }
            let admin = filesystem.grant.allows(Permission::Admin);
            match call {
                Call::EndSession { id, signal } => view
                    .registry
                    .end(view.peer, admin, id, *signal)
                    .map(|()| Reply::Done),
                _ => Ok(Reply::Sessions {
                    sessions: view.registry.list(view.peer, admin, &|source| {
                        filesystem.grant.permits_source(source)
                    }),
                }),
            }
        }
        Call::Stats | Call::Which { .. } => {
            if !filesystem.grant.allows(Permission::Info) {
                return Err(ErrorBody::new(
                    ErrorCode::Denied,
                    "this peer does not hold info",
                ));
            }
            match call {
                Call::Which { names } => {
                    let Some(path) = context.path else {
                        return Err(ErrorBody::new(
                            ErrorCode::Unsupported,
                            "this host does not look programs up",
                        ));
                    };
                    if names.is_empty() {
                        return Err(ErrorBody::new(
                            ErrorCode::BadRequest,
                            "which needs at least one name",
                        ));
                    }
                    let found = names
                        .iter()
                        .map(|name| {
                            // A bare name is searched for, as an exec of one is; a name with a directory in it
                            // names a path of its own and is not looked up.
                            let located = (std::path::Path::new(name).components().count() == 1)
                                .then(|| crate::platform::find_program(name, path))
                                .flatten()
                                .and_then(|found| std::path::absolute(found).ok())
                                .map(|found| found.to_string_lossy().into_owned());
                            (name.clone(), located)
                        })
                        .collect();
                    Ok(Reply::Which { found })
                }
                _ => Ok(Reply::Stats(Box::new(crate::stats::collect()))),
            }
        }
        Call::Hello { version, .. } => {
            if *version == 0 {
                return Err(ErrorBody::new(
                    ErrorCode::BadRequest,
                    "a protocol version is at least 1",
                ));
            }
            Ok(Reply::Hello {
                version: (*version).min(PROTOCOL_VERSION),
                transfer: info.transfer.clone(),
            })
        }
        Call::Info => {
            if !filesystem.grant.allows(Permission::Info) {
                return Err(ErrorBody::new(
                    ErrorCode::Denied,
                    "this peer does not hold info",
                ));
            }
            let mut info = info.clone();
            if let Some(probe) = gui {
                info.gui = (probe.0)(filesystem.grant);
            }
            if let Some(probe) = access {
                info.access = (probe.0)(filesystem.grant);
            }
            Ok(Reply::Info(Box::new(info)))
        }
        other => fs::call(&filesystem, other, limit),
    }
}
