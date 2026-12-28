//! The machines a node leads to (`bohio-machines/1`), and a link to one of them (`bohio-machine/1`).
//!
//! [`list`] and [`Watch`] tell the machines; [`open`] gives the same [`Connection`] a node reached directly gives, proven
//! end to end: with this side's own key, to the node behind the machine.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bohio_proto::gateway::{
    Complete, Left, ListRequest, MAX_ROWS, Machine, News, OpenRequest, Opened,
};
use bohio_proto::protocol;
use cabuya::auth::{Identity, Proof, Trust};
use cabuya::mux::LinkStream;
use coqui_peer::PeerId;
use coqui_transport::{Capabilities, Channel, Failure};

use crate::connect::Connection;
use crate::link::Settings;
use crate::{Error, Open};

/// The most machines [`list`] keeps of one gateway, and a [`Watch`] lets it tell before it is ended.
pub const MAX_MACHINES: usize = 65_536;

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
        if machines.len() > MAX_MACHINES {
            return Err(Error::Protocol(bohio_proto::Error::Decode));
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
    /// Every machine was told once; what follows are changes.
    Complete {
        /// How many more there are that the gateway did not tell.
        untold: u64,
    },
}

/// The machines of a gateway and each change to them, until it is dropped.
pub struct Watch {
    stream: Box<dyn LinkStream>,
    waiting: std::sync::Mutex<std::collections::VecDeque<Change>>,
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
            waiting: std::sync::Mutex::default(),
        })
    }

    /// The next change, waiting at most `timeout` for it; `None` once the gateway ended the list.
    ///
    /// # Errors
    ///
    /// [`Error::Timeout`] when nothing changed in that time (call again), [`Error::Remote`] when the node refused, else
    /// why the stream failed.
    pub fn next(&self, timeout: Option<Duration>) -> Result<Option<Change>, Error> {
        let mut waiting = self
            .waiting
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        loop {
            if let Some(change) = waiting.pop_front() {
                return Ok(Some(change));
            }
            let Some(frame) = self.stream.receive(timeout)? else {
                return Ok(None);
            };
            match News::decode(&frame)? {
                News::Machines(rows) if rows.len() <= MAX_ROWS => waiting.extend(
                    rows.into_iter()
                        .filter(Machine::is_named)
                        .map(|row| Change::Machine(Box::new(row.bounded()))),
                ),
                News::Left(rows) if rows.len() <= MAX_ROWS => {
                    waiting.extend(rows.into_iter().map(Change::Left));
                }
                News::Complete(Complete { untold }) => {
                    waiting.push_back(Change::Complete { untold });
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

/// Links to the machine `id` that `link` leads to, as `identity`, waiting at most `timeout` for the way and as long again
/// for the node's first answer.
///
/// `known` is the id the machine's node proved before. The node must then prove that one; without it, it must prove the one
/// the gateway names, which is as much worth as the gateway's word.
///
/// It returns once that node has accepted this side's key. The link keeps `link` alive and ends with it.
///
/// # Errors
///
/// [`Error::Remote`] when the gateway does not lead there: `not_found`, `denied` for a machine withdrawn from this side,
/// `unreachable` for one that is away. [`Error::OtherKey`] when the machine's node is not `known`. [`Error::Transport`] or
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
    let stream = Carried(link.open(protocol::MACHINE, &request.to_metadata()?)?);
    let frame = stream.receive(timeout)?.ok_or(Error::Closed)?;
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
    let proof = Proof::builder(identity.clone())
        .responders(Trust::pinned([node]))
        .build()
        .map_err(|error| Error::Link(error.to_string()))?;
    let connection = Connection::over(stream, &proof, settings)?.carried_by(link);
    // This side has proven itself before the node said whether it accepts the key: its first answer says so.
    connection
        .opener()
        .capabilities(timeout.unwrap_or(settings.proof_timeout))?;
    Ok(Reached {
        link: connection,
        made: ready.made,
    })
}

/// A stream of a link as the channel of another link.
struct Carried(Box<dyn LinkStream>);

impl Channel for Carried {
    fn send(&self, message: &[u8]) -> Result<(), Failure> {
        self.0.send(message)
    }

    fn send_timeout(&self, message: &[u8], timeout: Option<Duration>) -> Result<(), Failure> {
        self.0.send_timeout(message, timeout)
    }

    fn receive(&self, timeout: Option<Duration>) -> Result<Option<Vec<u8>>, Failure> {
        self.0.receive(timeout)
    }

    fn close(&self) {
        self.0.close();
    }

    fn capabilities(&self) -> Capabilities {
        self.0.capabilities()
    }
}

impl Drop for Carried {
    fn drop(&mut self) {
        self.0.close();
    }
}
