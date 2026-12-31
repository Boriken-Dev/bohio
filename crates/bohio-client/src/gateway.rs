//! The machines a node leads to (`bohio-machines/1`), and a link to one of them (`bohio-machine/1`).
//!
//! [`list`] and [`Watch`] tell the machines; [`open`] gives the same [`Connection`] a node reached directly gives, proven
//! end to end: with this side's own key, to the node behind the machine.

pub mod change;

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use bohio_proto::gateway::{Complete, Left, ListRequest, Machine, News, OpenRequest, Opened};
use bohio_proto::{ErrorBody, ErrorCode, protocol};
use cabuya::auth::{Identity, Proof, Trust};
use cabuya::mux::LinkStream;
use coqui_peer::PeerId;
use coqui_transport::Failure;

use crate::connect::{Cause, Connection};
use crate::link::Settings;
use crate::relay::Under;
use crate::{Error, Open};

/// What a gateway may tell before its first list is whole; past either the list is [`Error::Protocol`].
pub use bohio_proto::gateway::{MAX_LIST_BYTES, MAX_MACHINES};

/// What a gateway leads to, once.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Listing {
    /// The machines, by id.
    pub machines: Vec<Machine>,
    /// How many more there are that the gateway did not tell.
    pub untold: u64,
}

/// The machines `link` leads this side to now, waiting at most `timeout` for all of them (`None`: without limit).
///
/// # Errors
///
/// [`Error::Remote`] when the node refused (`unsupported` for one that is no gateway), [`Error::Timeout`],
/// [`Error::Closed`], or whatever `link` reports.
pub fn list(link: &dyn Open, timeout: Option<Duration>) -> Result<Listing, Error> {
    let until = timeout.map(|limit| Instant::now() + limit);
    let watch = Watch::begin(link, false)?;
    let mut machines = BTreeMap::new();
    loop {
        let left = until.map(|until| until.saturating_duration_since(Instant::now()));
        match watch.next(left)?.ok_or(Error::Closed)? {
            Change::Machine(row) => {
                machines.insert(row.id.clone(), *row);
            }
            Change::Left(gone) => {
                machines.remove(&gone.id);
            }
            Change::Complete { untold } => {
                return Ok(Listing {
                    machines: machines.into_values().collect(),
                    untold,
                });
            }
        }
    }
}

/// One thing a [`Watch`] heard.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Change {
    /// A machine, new or changed: it replaces the one with its id.
    Machine(Box<Machine>),
    /// A machine that is told no more, and why.
    Left(Left),
    /// Every machine was told once; what follows are changes. It comes again when `untold` changes.
    Complete {
        /// How many more there are that the gateway did not tell.
        untold: u64,
    },
}

/// The machines of a gateway and each change to them, until it is dropped.
pub struct Watch {
    stream: Box<dyn LinkStream>,
    heard: std::sync::Mutex<Heard>,
}

#[derive(Default)]
struct Heard {
    waiting: std::collections::VecDeque<Change>,
    /// The rows and bytes of the first list so far; `None` once it is whole.
    first: Option<(usize, usize)>,
}

impl core::fmt::Debug for Watch {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Watch").finish_non_exhaustive()
    }
}

impl Watch {
    /// Begins to watch the machines `link` leads this side to.
    ///
    /// # Errors
    ///
    /// Whatever `link` reports. A refusal comes from [`Watch::next`].
    pub fn start(link: &dyn Open) -> Result<Self, Error> {
        Self::begin(link, true)
    }

    fn begin(link: &dyn Open, watch: bool) -> Result<Self, Error> {
        let stream = link.open(protocol::MACHINES, &ListRequest { watch }.to_metadata()?)?;
        Ok(Self {
            stream,
            heard: std::sync::Mutex::new(Heard {
                first: Some((0, 0)),
                ..Heard::default()
            }),
        })
    }

    /// The next change, waiting at most `timeout` for it; `None` once the gateway ended the list.
    ///
    /// # Errors
    ///
    /// [`Error::Timeout`] when nothing changed in that time (call again), [`Error::Remote`] when the node refused, else
    /// why the stream failed.
    pub fn next(&self, timeout: Option<Duration>) -> Result<Option<Change>, Error> {
        let mut heard = self
            .heard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        loop {
            if let Some(change) = heard.waiting.pop_front() {
                return Ok(Some(change));
            }
            let Some(frame) = self.stream.receive(timeout)? else {
                return Ok(None);
            };
            let news = News::decode(&frame)?;
            if let Some((rows, bytes)) = &mut heard.first {
                *bytes += frame.len();
                if let News::Machines(told) = &news {
                    *rows += told.len();
                }
                if *rows > MAX_MACHINES || *bytes > MAX_LIST_BYTES {
                    self.stream.close();
                    return Err(Error::Protocol(bohio_proto::Error::Decode));
                }
            }
            match news {
                News::Machines(rows) => heard.waiting.extend(
                    rows.into_iter()
                        .filter(Machine::is_named)
                        .map(|row| Change::Machine(Box::new(row.bounded()))),
                ),
                News::Left(rows) => heard.waiting.extend(rows.into_iter().map(Change::Left)),
                News::Complete(Complete { untold }) => {
                    heard.first = None;
                    heard.waiting.push_back(Change::Complete { untold });
                }
                News::Error(body) => return Err(Error::Remote(body)),
                _ => return Err(Error::Protocol(bohio_proto::Error::Decode)),
            }
        }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stream.close();
    }
}

/// A machine that was opened.
#[derive(Debug)]
#[non_exhaustive]
pub struct Reached {
    /// The link to the machine's node.
    pub link: Connection,
    /// Whether the gateway made that node, and so sees what is done and vouches for the machine.
    pub made: bool,
}

/// Links to the machine `id` that `link` leads to, as `identity`, waiting at most `timeout` ([`Settings::proof_timeout`] without
/// one) for the way and as long again for the node's first answer.
///
/// `known` is the id the machine's node proved before. The node must then prove that one; without it, it must prove the one
/// the gateway names, which is as much worth as the gateway's word.
///
/// It returns once that node has accepted this side's key. The link keeps `link` alive and ends with it.
///
/// # Errors
///
/// [`Error::Remote`] when the gateway does not lead there: `not_found`, `denied` for a machine withdrawn from this side or
/// when the gateway gives it no `machines`, `busy`, `unreachable` for one that is away. [`Error::GatewayItself`] when it names itself. [`Error::OtherKey`] when the machine's node is not `known`, or another one proved itself
/// than the gateway named. [`Error::Transport`] or
/// [`Error::Link`] when the node behind it refused this side's key or did not prove itself. [`Error::Timeout`].
pub fn open(
    link: Arc<dyn Open>,
    id: &str,
    known: Option<&PeerId>,
    identity: &Identity,
    settings: &Settings,
    timeout: Option<Duration>,
) -> Result<Reached, Error> {
    let request = OpenRequest {
        machine: id.to_owned(),
    };
    let wait = timeout.unwrap_or(settings.proof_timeout);
    let (stream, cause) = link
        .open_cause(protocol::MACHINE, &request.to_metadata()?)
        .map_err(|error| by_the_gateway(error, &Cause::unknown()))?;
    let frame = stream
        .receive(Some(wait))
        .map_err(|failure| by_the_gateway(failure.into(), &cause))?
        .ok_or(Error::Closed)?;
    let ready = match Opened::decode(&frame)? {
        Opened::Ready(ready) => ready,
        Opened::Error(body) => return Err(Error::Remote(body)),
        _ => return Err(Error::Protocol(bohio_proto::Error::Decode)),
    };
    let node: PeerId = ready
        .node
        .parse()
        .map_err(|_| Error::Protocol(bohio_proto::Error::Decode))?;
    if let Some(known) = known.filter(|known| **known != node) {
        return Err(Error::OtherKey {
            known: known.to_string(),
            found: node.to_string(),
        });
    }
    // It would take with its own key what is meant for the machine.
    if link.proven_host() == Some(node) {
        return Err(Error::GatewayItself);
    }
    let only = Only::new(node);
    let proof = Proof::builder(identity.clone())
        .responders(only.trust())
        .build()
        .map_err(|error| Error::Link(error.to_string()))?;
    let connection = Connection::over(Under(stream), &proof, settings)
        .map_err(|error| only.told(error))?
        .carried_by(link);
    // This side has proven itself before the node said whether it accepts the key: its first answer says so.
    connection.opener().capabilities(wait)?;
    Ok(Reached {
        link: connection,
        made: ready.made,
    })
}

/// A refusal of the stream to the gateway as the gateway's answer: later the same failure is one of the machine's node.
fn by_the_gateway(error: Error, cause: &Cause) -> Error {
    match error {
        Error::Transport(Failure::Permission) => Error::Remote(if cause.over_a_limit() {
            ErrorBody::new(ErrorCode::Busy, "it serves as many streams as it may")
        } else {
            ErrorBody::new(
                ErrorCode::Denied,
                "this side does not hold the permission `machines` there",
            )
        }),
        other => other,
    }
}

/// Trust in one node, which remembers the other one that proved itself instead.
pub(crate) struct Only {
    node: PeerId,
    other: Arc<OnceLock<PeerId>>,
}

impl Only {
    pub(crate) fn new(node: PeerId) -> Self {
        Self {
            node,
            other: Arc::default(),
        }
    }

    pub(crate) fn trust(&self) -> Trust {
        let (node, other) = (self.node, Arc::clone(&self.other));
        Trust::asked(move |key, _, _| {
            let found = key.id();
            if found != node {
                let _ = other.set(found);
            }
            found == node
        })
    }

    /// What a link that was not made ended with: [`Error::OtherKey`] when another node proved itself, else `error`.
    pub(crate) fn told(&self, error: Error) -> Error {
        match self.other.get() {
            Some(found) => Error::OtherKey {
                known: self.node.to_string(),
                found: found.to_string(),
            },
            None => error,
        }
    }
}
