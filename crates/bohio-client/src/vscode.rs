//! `bohio-vscode/1`: the VS Code server of a host, installed, started and reached through streams of the link.

use std::io::{self, Read};
use std::net::TcpListener;
use std::thread;
use std::time::Duration;

use bohio_proto::vscode::{Answer, Op, Reply, Request, State};
use bohio_proto::{ErrorBody, ErrorCode, protocol};
use cabuya::forward::{self, Options as PumpOptions};
use cabuya::mux::{LinkStream, StreamEnd};
use coqui_transport::Failure;

use crate::connect::Cause;
use crate::{Error, Open};

/// The size of one message of an uploaded archive: under the link's own message bound, which a proof leaves at 64 KiB for the
/// whole link.
pub const UPLOAD_CHUNK: usize = 16 * 1024;

/// Where an archive to upload comes from, asked for only when the host cannot download the server itself.
pub type Archive<'a> = &'a mut dyn FnMut() -> io::Result<Box<dyn Read + Send>>;

/// The words of a stream's end, as the host's own error: a refusal (`vscode` not granted, a request it does not accept) or a
/// revocation says why, with the text its peer gave.
pub(crate) fn ended(cause: &Cause) -> Error {
    let denied = |text: String| Error::Remote(ErrorBody::new(ErrorCode::Denied, text));
    match cause.end() {
        Some(StreamEnd::Refused(why)) => denied(format!("refused: {why}")),
        Some(StreamEnd::Revoked(why)) => denied(format!("the permission was taken away: {why}")),
        Some(StreamEnd::Superseded(why)) => denied(format!("superseded: {why}")),
        Some(StreamEnd::LinkLost(lost)) => Error::Transport(lost),
        Some(StreamEnd::Broken | StreamEnd::PeerClosed) | None => Error::Closed,
        Some(_) => Error::Closed,
    }
}

fn open(link: &dyn Open, request: &Request) -> Result<(Box<dyn LinkStream>, Cause), Error> {
    link.open_cause(protocol::VSCODE, &request.to_metadata()?)
}

fn answer(
    stream: &dyn LinkStream,
    cause: &Cause,
    timeout: Option<Duration>,
) -> Result<Reply, Error> {
    match stream.receive(timeout) {
        Ok(Some(frame)) => match Answer::decode(&frame)? {
            Answer::Reply(reply) => Ok(reply),
            Answer::Error(body) => Err(Error::Remote(body)),
            _ => Err(Error::Protocol(bohio_proto::Error::Decode)),
        },
        Ok(None) => Err(ended(cause)),
        Err(Failure::Timeout) => Err(Error::Timeout),
        Err(failure) => match cause.end() {
            Some(_) => Err(ended(cause)),
            None => Err(Error::from(failure)),
        },
    }
}

/// Installs the server of `request.commit` on the host, or finds it installed: [`State::Present`] or [`State::Installed`]. When
/// the host cannot download it, `archive` makes the `.tar.gz` to send, whose SHA-256 `request.sha256` must state. `timeout`
/// bounds the wait for each answer of the host (`None` waits without limit: a download takes as long as it takes).
///
/// # Errors
///
/// [`Error::Remote`] when the host refused (`vscode` not granted to this key, a request it does not accept) or the operation
/// failed there, [`Error::Closed`] when the host asked for an upload and no `archive` was given, [`Error::Local`] when the
/// archive cannot be read, or whatever the link reports.
pub fn prepare(
    link: &dyn Open,
    request: &Request,
    archive: Option<Archive<'_>>,
    timeout: Option<Duration>,
) -> Result<Reply, Error> {
    let (stream, cause) = open(link, request)?;
    let reply = answer(&*stream, &cause, timeout)?;
    if reply.state != State::Upload {
        stream.close();
        return Ok(reply);
    }
    let Some(archive) = archive else {
        let _ = stream.finish();
        stream.close();
        return Err(Error::Remote(ErrorBody::new(
            ErrorCode::Unavailable,
            format!(
                "the host could not download the server{} and no archive was given to send",
                reply.why.map(|why| format!(" ({why})")).unwrap_or_default()
            ),
        )));
    };
    let mut source = archive().map_err(|error| Error::local("reading the archive", &error))?;
    let mut buffer = vec![0_u8; UPLOAD_CHUNK];
    loop {
        let read = source
            .read(&mut buffer)
            .map_err(|error| Error::local("reading the archive", &error))?;
        if read == 0 {
            break;
        }
        loop {
            match stream.send_timeout(&buffer[..read], None) {
                Ok(()) => break,
                Err(Failure::NoProgress) => thread::sleep(Duration::from_millis(1)),
                Err(failure) => {
                    return Err(match cause.end() {
                        Some(_) => ended(&cause),
                        None => Error::from(failure),
                    });
                }
            }
        }
    }
    stream.finish().map_err(Error::from)?;
    let installed = answer(&*stream, &cause, timeout);
    stream.close();
    installed
}

/// Starts the server on the host, or finds it running: the answer's `port` and `token`. `request.accept_license` must be true.
///
/// # Errors
///
/// As [`prepare`].
pub fn start(
    link: &dyn Open,
    request: &Request,
    timeout: Option<Duration>,
) -> Result<Reply, Error> {
    let (stream, cause) = open(link, request)?;
    let reply = answer(&*stream, &cause, timeout);
    stream.close();
    reply
}

/// A stream piped to the host's running server: one connection of the editor's, with the handle that says why the host ended
/// it. Bytes go both ways raw; the host's refusal (the server is not running) is the end of the stream.
///
/// # Errors
///
/// Whatever the link reports when the stream cannot be opened.
pub fn connect(link: &dyn Open, request: &Request) -> Result<(Box<dyn LinkStream>, Cause), Error> {
    open(link, request)
}

/// Accepts connections on `listener` and pipes each to the host's server by its own `connect` stream, until the link ends.
/// `request.op` is [`Op::Connect`].
///
/// # Errors
///
/// An error of the listener other than there being nothing to accept, or [`io::ErrorKind::InvalidInput`] for options that
/// mean nothing.
pub fn listen(
    link: &dyn Open,
    listener: &TcpListener,
    request: &Request,
    options: &PumpOptions,
) -> io::Result<()> {
    options
        .validate()
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    debug_assert_eq!(request.op, Op::Connect);
    listener.set_nonblocking(true)?;
    thread::scope(|scope| {
        loop {
            if !link.is_up() {
                return Ok(());
            }
            match listener.accept() {
                Ok((connection, _)) => {
                    scope.spawn(move || {
                        if connection.set_nonblocking(false).is_err() {
                            return;
                        }
                        if let Ok((stream, _)) = connect(link, request) {
                            forward::pump_with(&*stream, &connection, options);
                            stream.close();
                        }
                    });
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(options.listen_poll);
                }
                Err(error) if error.kind() == io::ErrorKind::ConnectionAborted => {}
                Err(error) => return Err(error),
            }
        }
    })
}
