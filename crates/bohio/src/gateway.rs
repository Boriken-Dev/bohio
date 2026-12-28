//! A node that leads to other machines: `bohio-machines/1` and `bohio-machine/1`.
//!
//! The application says which machines a peer has and what is behind one, as a [`Gateway`]
//! ([`Node::with_gateway`](crate::node::Node::with_gateway)). Whoever opens a machine then has a link of its own to that
//! machine's node, over a stream of its link to this one: the peer proves its own key to it, and that node's grants decide
//! what the peer does there.
//!
//! What a peer has is asked again at every open, and at every `[link] recheck` of what runs: a machine withdrawn ends the
//! link to it.

#![forbid(unsafe_code)]

pub mod rights;

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError, RwLock};
use std::thread;
use std::time::Duration;

use bohio_client::dial::Endpoint;
use bohio_client::link::Settings;
use bohio_client::relay::Relay;
use bohio_proto::gateway::{
    Complete, Left, ListRequest, MAX_ROWS, News, OpenRequest, Opened, Ready, is_id,
};
pub use bohio_proto::gateway::{Machine, Reach, Why};
use bohio_proto::{ErrorBody, ErrorCode};
use cabuya::mux::{CloseReason, LinkStream as _};
use coqui_peer::PeerId;
use coqui_transport::{Channel, Failure};

use crate::config::GatewayConfig;
use crate::limit::Slots;
use crate::node::Node;

/// Which machines a node leads to, for each peer.
///
/// Its methods run on the threads of the peers' streams: [`Gateway::machines`] and [`Gateway::offers`] answer at once, from
/// what the application knows. Only [`Gateway::way`] may take the time that reaching a machine takes.
pub trait Gateway: Send + Sync {
    /// The machines `peer` has now, each id once. A machine never offered to it is not among them.
    ///
    /// # Errors
    ///
    /// Why they cannot be told now, for the peer.
    fn machines(&self, peer: &PeerId) -> Result<Vec<Machine>, String>;

    /// Whether `peer` may open the machine `id` now.
    ///
    /// # Errors
    ///
    /// [`NoWay`]. A machine never offered to `peer` is [`NoWay::Unknown`], as one that does not exist is.
    fn offers(&self, peer: &PeerId, id: &str) -> Result<(), NoWay>;

    /// What is behind the machine `id`, for `peer`, who was offered it a moment ago.
    ///
    /// # Errors
    ///
    /// [`NoWay`].
    fn way(&self, peer: &PeerId, id: &str) -> Result<Way, NoWay>;

    /// Waits at most `limit` for a change of any peer's machines after the state `seen` names, and says which state it is
    /// now; `seen` when nothing changed. The first call has 0.
    ///
    /// The default knows no changes: it waits, and what [`Gateway::machines`] says is compared.
    fn changed(&self, seen: u64, limit: Duration) -> u64 {
        thread::sleep(limit);
        seen
    }
}

/// What is behind a machine.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum Way {
    /// A node of its own, which must prove itself as `node`. This node carries the sealed messages and sees none of them;
    /// what the peer may do is what that node grants the peer's key.
    Far {
        /// Where it listens.
        endpoint: Endpoint,
        /// Who it is.
        node: PeerId,
    },
    /// A node the application made for a machine without Bohío, with that machine's sources, an identity kept for it, and
    /// keys and grants that answer for the gateway's peers.
    Here(Arc<Node>),
}

/// The machine a made node is for ([`NodeConfig::made_for`](crate::config::NodeConfig::made_for)): its `info` names the
/// gateway that vouches for the machine, and the machine's system in place of this host's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MadeFor {
    /// The id of the gateway's own node.
    pub by: PeerId,
    /// How the machine is reached, as `ssh` or `vnc`.
    pub kind: Option<String>,
    /// Its operating system, as `std::env::consts::OS` names it, when it is known.
    pub os: Option<String>,
    /// Its processor architecture, as `std::env::consts::ARCH` names it, when it is known.
    pub arch: Option<String>,
}

/// Why a peer is not led to a machine.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum NoWay {
    /// There is none, or none that was ever offered to this peer. The peer cannot tell which.
    Unknown,
    /// There was one, and it is no more.
    Gone,
    /// It was offered to this peer and is not any more.
    Withdrawn,
    /// It does not answer; the text says why, for the peer.
    Away(String),
}

impl NoWay {
    fn body(&self) -> ErrorBody {
        match self {
            Self::Unknown | Self::Gone => {
                ErrorBody::new(ErrorCode::NotFound, "there is no such machine")
            }
            Self::Withdrawn => ErrorBody::new(
                ErrorCode::Denied,
                "that machine is not offered to this peer any more",
            ),
            Self::Away(why) => ErrorBody::new(ErrorCode::Unreachable, why.clone()),
        }
    }
}

/// The gateway of a node and what its peers use of it.
pub(crate) struct Gate {
    gateway: RwLock<Option<Arc<dyn Gateway>>>,
    lists: Slots,
    links: Slots,
}

impl Gate {
    pub(crate) fn new(config: &GatewayConfig) -> Self {
        Self {
            gateway: RwLock::default(),
            lists: Slots::with_share(config.max_lists, config.max_lists_per_peer),
            links: Slots::with_share(config.max_links, config.max_links_per_peer),
        }
    }

    pub(crate) fn set(&self, gateway: Arc<dyn Gateway>) {
        *self.gateway.write().unwrap_or_else(PoisonError::into_inner) = Some(gateway);
    }

    fn get(&self) -> Result<Arc<dyn Gateway>, ErrorBody> {
        self.gateway
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .ok_or_else(|| ErrorBody::new(ErrorCode::Unsupported, "this host leads to no machines"))
    }
}

/// What serving a peer's stream needs.
pub(crate) struct Context<'a> {
    pub(crate) gate: &'a Gate,
    pub(crate) config: &'a GatewayConfig,
    pub(crate) settings: &'a Settings,
    pub(crate) recheck: Duration,
    pub(crate) peer: PeerId,
    pub(crate) own: PeerId,
}

fn busy(what: &str) -> ErrorBody {
    ErrorBody::new(
        ErrorCode::Busy,
        format!("the host serves as many {what} as it allows"),
    )
}

/// The longest a list waits before it looks whether its peer is still there.
const LOOK: Duration = Duration::from_secs(1);

/// Serves one `bohio-machines/1` stream.
pub(crate) fn serve_list(relay: &Relay, metadata: &[u8], context: &Context<'_>) {
    if let Err(error) = tell(relay, metadata, context) {
        tracing::info!(code = ?error.code, "machines refused");
        if let Ok(frame) = News::Error(error).encode() {
            let _ = relay.send(&frame);
        }
    }
}

fn tell(relay: &Relay, metadata: &[u8], context: &Context<'_>) -> Result<(), ErrorBody> {
    let request = ListRequest::from_metadata(metadata)
        .map_err(|_| ErrorBody::new(ErrorCode::BadRequest, "the request cannot be read"))?;
    let gateway = context.gate.get()?;
    let peer = context.peer.to_string();
    let _held = context
        .gate
        .lists
        .acquire_for(&peer)
        .ok_or_else(|| busy("lists of machines"))?;
    let mut told: BTreeMap<String, Machine> = BTreeMap::new();
    let (mut seen, mut is_first) = (0, true);
    loop {
        // The state is asked before the rows, so a change between the two is looked at again.
        seen = gateway.changed(seen, Duration::ZERO);
        let (now, untold) = current(gateway.as_ref(), context)?;
        let left: Vec<Left> = told
            .keys()
            .filter(|id| !now.contains_key(*id))
            .map(|id| Left {
                id: id.clone(),
                why: match gateway.offers(&context.peer, id) {
                    Err(NoWay::Gone) => Why::Gone,
                    _ => Why::Withdrawn,
                },
            })
            .collect();
        let changed: Vec<Machine> = now
            .iter()
            .filter(|(id, row)| told.get(*id) != Some(row))
            .map(|(_, row)| row.clone())
            .collect();
        let mut news: Vec<News> = left
            .chunks(MAX_ROWS)
            .map(|rows| News::Left(rows.to_vec()))
            .collect();
        news.extend(
            changed
                .chunks(MAX_ROWS)
                .map(|rows| News::Machines(rows.to_vec())),
        );
        if core::mem::take(&mut is_first) {
            news.push(News::Complete(Complete { untold }));
        }
        for part in news {
            let frame = part.encode().map_err(|_| {
                ErrorBody::new(ErrorCode::Internal, "the machines cannot be written")
            })?;
            if relay.send(&frame).is_err() {
                return Ok(());
            }
        }
        told = now;
        if !request.watch {
            return Ok(());
        }
        // The peer sends nothing: a message, its end or a failure ends the list.
        let wait = context.recheck.min(LOOK);
        if gateway.changed(seen, wait) == seen
            && !matches!(relay.receive(Some(Duration::ZERO)), Err(Failure::Timeout))
        {
            return Ok(());
        }
    }
}

/// The machines of the peer now, by id and cut to their bounds, and how many past the bound were left out.
fn current(
    gateway: &dyn Gateway,
    context: &Context<'_>,
) -> Result<(BTreeMap<String, Machine>, u64), ErrorBody> {
    let rows = gateway
        .machines(&context.peer)
        .map_err(|why| ErrorBody::new(ErrorCode::Unavailable, why))?;
    let (mut now, mut untold) = (BTreeMap::new(), 0_u64);
    for row in rows {
        if !row.is_named() {
            tracing::warn!("a machine without a usable id is not told");
        } else if now.len() >= context.config.max_machines && !now.contains_key(&row.id) {
            untold += 1;
        } else {
            now.entry(row.id.clone()).or_insert_with(|| row.bounded());
        }
    }
    Ok((now, untold))
}

/// Serves one `bohio-machine/1` stream: the way to a machine, then its link until either side ends it.
pub(crate) fn serve_machine(relay: &Arc<Relay>, metadata: &[u8], context: &Context<'_>) {
    if let Err(error) = lead(relay, metadata, context) {
        tracing::info!(code = ?error.code, "a machine was not opened");
        if let Ok(frame) = Opened::Error(error).encode() {
            let _ = relay.send(&frame);
        }
    }
}

fn lead(relay: &Arc<Relay>, metadata: &[u8], context: &Context<'_>) -> Result<(), ErrorBody> {
    let request = OpenRequest::from_metadata(metadata)
        .map_err(|_| ErrorBody::new(ErrorCode::BadRequest, "the request cannot be read"))?;
    let gateway = context.gate.get()?;
    let id = request.machine;
    if !is_id(&id) {
        return Err(NoWay::Unknown.body());
    }
    gateway.offers(&context.peer, &id).map_err(|no| no.body())?;
    let peer = context.peer.to_string();
    let _held = context
        .gate
        .links
        .acquire_for(&peer)
        .ok_or_else(|| busy("links to machines"))?;
    let way = gateway.way(&context.peer, &id).map_err(|no| no.body())?;
    let far = match &way {
        Way::Far { endpoint, .. } => Some(
            endpoint
                .dial(context.config.dial_timeout.0, context.settings)
                .map_err(|error| {
                    tracing::info!("a machine's node was not reached: {error}");
                    ErrorBody::new(ErrorCode::Unreachable, "the machine does not answer")
                })?,
        ),
        Way::Here(node) if node.host() == context.own => {
            return Err(ErrorBody::new(
                ErrorCode::Internal,
                "that machine is this host itself",
            ));
        }
        Way::Here(_) => None,
    };
    let ready = match &way {
        Way::Far { node, .. } => Ready {
            node: node.to_string(),
            made: false,
        },
        Way::Here(node) => Ready {
            node: node.host().to_string(),
            made: true,
        },
    };
    let frame = Opened::Ready(ready)
        .encode()
        .map_err(|_| ErrorBody::new(ErrorCode::Internal, "the answer cannot be written"))?;
    if relay.send(&frame).is_err() {
        return Ok(());
    }
    tracing::info!(peer = %context.peer, machine = %id, "a machine was opened");
    let over = Over::default();
    thread::scope(|scope| {
        let watcher = thread::Builder::new()
            .name("bohio-gateway".to_owned())
            .spawn_scoped(scope, || {
                while !over.wait(context.recheck) {
                    if let Err(no) = gateway.offers(&context.peer, &id)
                        && !matches!(no, NoWay::Away(_))
                    {
                        tracing::info!(peer = %context.peer, machine = %id, "a machine was withdrawn");
                        relay.close_with(CloseReason::Revoked, &no.body().message);
                        return;
                    }
                }
            });
        // Without what looks again a withdrawn machine would stay open, so it is not served.
        if watcher.is_ok() {
            match (&way, far) {
                (Way::Here(node), _) => node.serve_channel(&**relay, None),
                (_, Some(far)) => carry(&**relay, far.as_ref(), context),
                _ => {}
            }
        }
        over.end();
    });
    tracing::info!(peer = %context.peer, machine = %id, "a machine was closed");
    Ok(())
}

/// Moves whole messages between the peer and a machine's node until either ends. Neither is read further than the other
/// takes, and nothing is looked into.
fn carry(near: &dyn Channel, far: &dyn Channel, context: &Context<'_>) {
    let most = near
        .capabilities()
        .max_send
        .map_or(context.settings.max_message, |most| {
            most.min(context.settings.max_message)
        });
    far.set_max_message(most);
    let stopped = AtomicBool::new(false);
    let pump = |from: &dyn Channel, to: &dyn Channel| {
        while !stopped.load(Ordering::SeqCst) {
            match from.receive(None) {
                Ok(Some(message)) if to.send(&message).is_ok() => {}
                _ => break,
            }
        }
        stopped.store(true, Ordering::SeqCst);
        near.close();
        far.close();
    };
    thread::scope(|scope| {
        let back = thread::Builder::new()
            .name("bohio-gateway-back".to_owned())
            .spawn_scoped(scope, || pump(far, near));
        if back.is_ok() {
            pump(near, far);
        } else {
            near.close();
            far.close();
        }
    });
}

/// Whether what a thread watches has ended.
#[derive(Default)]
struct Over {
    ended: Mutex<bool>,
    changed: Condvar,
}

impl Over {
    /// Waits at most `limit`; whether it ended.
    fn wait(&self, limit: Duration) -> bool {
        let ended = self.ended.lock().unwrap_or_else(PoisonError::into_inner);
        *self
            .changed
            .wait_timeout_while(ended, limit, |ended| !*ended)
            .unwrap_or_else(PoisonError::into_inner)
            .0
    }

    fn end(&self) {
        *self.ended.lock().unwrap_or_else(PoisonError::into_inner) = true;
        self.changed.notify_all();
    }
}
