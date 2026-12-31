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

pub mod change;
mod configured;
pub mod rights;

use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError, RwLock};
use std::thread;
use std::time::{Duration, Instant};

use bohio_client::dial::{Address, OpenError, Opening, open};
use bohio_client::link::Settings;
use bohio_client::relay::{Relay, Under};
use bohio_proto::gateway::{
    Complete, Left, ListRequest, MAX_LIST_BYTES, MAX_MACHINES, MAX_ROWS, News, OpenRequest, Opened,
    Ready, is_id,
};
pub use bohio_proto::gateway::{Machine, Reach, Why};
use bohio_proto::{ErrorBody, ErrorCode};
use cabuya::mux::{CloseReason, LinkStream as _};
use coqui_peer::PeerId;
use coqui_transport::{Channel, Failure};

use crate::config::GatewayConfig;
use crate::limit::Slots;
use crate::node::Node;
pub use configured::Configured;

/// Which machines a node leads to, for each peer.
///
/// Its methods run on the threads of the peers' streams: all but [`Gateway::way`] answer at once, from what the application
/// knows. Only [`Gateway::way`] may take the time that reaching a machine takes.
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

    /// Whether `peer` may stay on the machine `id`, which it reached by `way`: asked again and again while the link is open.
    ///
    /// The default asks what [`Gateway::offers`] says. An application whose machines can change what is behind them also
    /// compares `way`, and answers [`NoWay::Moved`] when it leads elsewhere now.
    ///
    /// # Errors
    ///
    /// [`NoWay`], which ends the link; [`NoWay::Away`] does only once it was the answer several times in a row.
    fn stands(&self, peer: &PeerId, id: &str, way: &Way) -> Result<(), NoWay> {
        let _ = way;
        self.offers(peer, id)
    }

    /// Waits at most `limit` for a change of any peer's machines after the state `seen` names, and says which state it is
    /// now; `seen` when nothing changed. The first call has 0.
    ///
    /// The default knows no changes: it waits, and what [`Gateway::machines`] says is compared.
    fn changed(&self, seen: u64, limit: Duration) -> u64 {
        thread::sleep(limit);
        seen
    }

    /// What changes the machines for the peers that may. The default has none: `bohio-machine-change/1` is `unsupported`.
    ///
    /// A [`Machine`]'s `acts` then name the rights of [`rights`] that a peer holds on it, so that it offers a person no more.
    fn keeper(&self) -> Option<&dyn change::Keeper> {
        None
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
        address: Box<Address>,
        /// How it is opened, within the node's `dial_timeout`; `None` as [`Settings::opening`] does, which opens no device and
        /// starts no program.
        ///
        /// [`Settings::opening`]: bohio_client::link::Settings::opening
        opening: Option<Box<Opening>>,
        /// Who it is.
        node: PeerId,
    },
    /// A node the application made for a machine without Bohío, with that machine's sources, an identity kept for it, and
    /// keys and grants that answer for the gateway's peers.
    ///
    /// It serves the peer the machine was opened for and no other key.
    Here(Arc<Node>),
}

impl Way {
    /// To the node `node`, which listens at `address`.
    pub fn far(address: Address, node: PeerId) -> Self {
        Self::Far {
            address: Box::new(address),
            opening: None,
            node,
        }
    }

    /// As [`Way::far`], opened as `opening` says: for an address with a certificate of its own, or one the application's user gave
    /// that starts a program or opens a device.
    pub fn far_by(address: Address, opening: Opening, node: PeerId) -> Self {
        Self::Far {
            address: Box::new(address),
            opening: Some(Box::new(opening)),
            node,
        }
    }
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
    /// It is still offered, and what is behind it is not what the peer reached: opening it again leads there.
    Moved,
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
            Self::Moved => ErrorBody::new(
                ErrorCode::Unreachable,
                "what is behind that machine changed; open it again",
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
    /// The links of one peer to one machine.
    on_machine: Slots,
}

impl Gate {
    pub(crate) fn new(config: &GatewayConfig) -> Self {
        Self {
            gateway: RwLock::default(),
            lists: Slots::with_share(config.max_lists, config.max_lists_per_peer),
            links: Slots::with_share(config.max_links, config.max_links_per_peer),
            on_machine: Slots::with_share(config.max_links, config.max_links_per_machine),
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

/// What the application answers. A panic in its code is this request's error and nobody else's: what holds a place or watches
/// over a link goes on to its end.
fn asked<T>(ask: impl FnOnce() -> T) -> Result<T, ErrorBody> {
    catch_unwind(AssertUnwindSafe(ask)).map_err(|_| {
        tracing::error!("the application's code panicked while it answered for a peer");
        ErrorBody::new(ErrorCode::Internal, "the gateway failed")
    })
}

/// The longest a list waits before it looks whether its peer is still there.
const LOOK: Duration = Duration::from_secs(1);

/// How many looks in a row may find a machine away before the link to it ends: one that cannot be asked about is not known to
/// be offered still.
const LOOKS_AWAY: u32 = 6;

/// The most bytes of rows a list holds, with room for the message that ends it.
const LIST_BYTES: usize = MAX_LIST_BYTES - 1024;

/// The least time between two looks of a list at the machines, however often they change.
const PAUSE: Duration = Duration::from_millis(50);

/// The most bytes of rows in one message, when the link takes that many.
const PACK: usize = 256 * 1024;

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
    let most = relay
        .capabilities()
        .max_send
        .map_or(PACK, |most| most.min(PACK));
    let (mut seen, mut last_untold) = (0, None);
    loop {
        // The state is asked before the rows, so a change between the two is looked at again.
        seen = asked(|| gateway.changed(seen, Duration::ZERO))?;
        let looked = Instant::now();
        let (now, untold) = current(gateway.as_ref(), context, &told)?;
        let left = told
            .keys()
            .filter(|id| !now.contains_key(*id))
            .map(|id| {
                let why = match asked(|| gateway.offers(&context.peer, id))? {
                    Err(NoWay::Gone) => Why::Gone,
                    _ => Why::Withdrawn,
                };
                Ok(Left {
                    id: id.clone(),
                    why,
                })
            })
            .collect::<Result<Vec<Left>, ErrorBody>>()?;
        let changed: Vec<Machine> = now
            .iter()
            .filter(|(id, row)| told.get(*id) != Some(row))
            .map(|(_, row)| row.clone())
            .collect();
        let mut news: Vec<News> = left
            .chunks(MAX_ROWS)
            .map(|rows| News::Left(rows.to_vec()))
            .collect();
        news.extend(packed(changed, most)?);
        if last_untold != Some(untold) {
            last_untold = Some(untold);
            news.push(News::Complete(Complete { untold }));
        }
        for part in news {
            match relay.send(&written(&part)?) {
                Ok(()) => {}
                Err(Failure::Protocol) => {
                    return Err(ErrorBody::new(
                        ErrorCode::Internal,
                        "a machine's row is larger than a message of this link",
                    ));
                }
                Err(_) => return Ok(()),
            }
        }
        told = now;
        if !request.watch {
            return Ok(());
        }
        let wait = context.recheck.min(LOOK);
        asked(|| gateway.changed(seen, wait))?;
        // The peer sends nothing: a message, its end or a failure ends the list. This is looked at every time round, also when
        // the machines of others change all the time.
        let rest = PAUSE.saturating_sub(looked.elapsed());
        if !matches!(relay.receive(Some(rest)), Err(Failure::Timeout)) {
            return Ok(());
        }
    }
}

fn written(news: &News) -> Result<Vec<u8>, ErrorBody> {
    news.encode()
        .map_err(|_| ErrorBody::new(ErrorCode::Internal, "the machines cannot be written"))
}

/// `rows` as messages of at most [`MAX_ROWS`] rows and `most` bytes; a row larger than that has a message of its own.
fn packed(rows: Vec<Machine>, most: usize) -> Result<Vec<News>, ErrorBody> {
    let mut messages = Vec::new();
    let (mut message, mut bytes) = (Vec::new(), 0);
    for row in rows {
        // Alone it is a little more than what it adds to a message.
        let alone = News::Machines(vec![row.clone()]);
        let size = written(&alone)?.len();
        if !message.is_empty() && (message.len() == MAX_ROWS || bytes + size > most) {
            messages.push(News::Machines(core::mem::take(&mut message)));
            bytes = 0;
        }
        message.push(row);
        bytes += size;
    }
    if !message.is_empty() {
        messages.push(News::Machines(message));
    }
    Ok(messages)
}

/// The machines of the peer now, by id and cut to their bounds, and how many past the bounds of a list were left out. Those already
/// `told` keep their place, so that none seems withdrawn for want of room.
fn current(
    gateway: &dyn Gateway,
    context: &Context<'_>,
    told: &BTreeMap<String, Machine>,
) -> Result<(BTreeMap<String, Machine>, u64), ErrorBody> {
    let rows = asked(|| gateway.machines(&context.peer))?
        .map_err(|why| ErrorBody::new(ErrorCode::Unavailable, why))?;
    let mut now = BTreeMap::new();
    for row in rows {
        if row.is_named() {
            now.entry(row.id.clone()).or_insert_with(|| row.bounded());
        } else {
            tracing::warn!("a machine without a usable id is not told");
        }
    }
    let all = now.len();
    let kept = now.iter().filter(|(id, _)| told.contains_key(*id));
    let (mut rows, mut bytes) = kept.fold((0, 0), |(rows, bytes), (_, row)| {
        (rows + 1, bytes + row.size())
    });
    let most = context.config.max_machines.min(MAX_MACHINES);
    now.retain(|id, row| {
        if told.contains_key(id) {
            return true;
        }
        let size = row.size();
        let fits = rows < most && bytes + size <= LIST_BYTES;
        if fits {
            (rows, bytes) = (rows + 1, bytes + size);
        }
        fits
    });
    let untold = all - now.len();
    Ok((now, u64::try_from(untold).unwrap_or(u64::MAX)))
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
    let offered = || asked(|| gateway.offers(&context.peer, &id));
    offered()?.map_err(|no| no.body())?;
    let peer = context.peer.to_string();
    let _held = context
        .gate
        .links
        .acquire_for(&peer)
        .ok_or_else(|| busy("links to machines"))?;
    // A machine's node sees every peer come from this host: one peer must not take all it allows a source.
    let _on_machine = context
        .gate
        .on_machine
        .acquire_for(&format!("{peer} {id}"))
        .ok_or_else(|| busy("links to that machine"))?;
    let way = asked(|| gateway.way(&context.peer, &id))?.map_err(|no| no.body())?;
    let far = match &way {
        Way::Far {
            address, opening, ..
        } => {
            let mut opening = opening
                .as_deref()
                .cloned()
                .unwrap_or_else(|| context.settings.opening());
            opening.within = context.config.dial_timeout.0;
            Some(open(address, &opening).map_err(|error| {
                tracing::info!("a machine's node was not reached: {error}");
                let why = match error {
                    OpenError::Unresolved(_) => "the machine's address was not found",
                    _ => "the machine does not answer",
                };
                ErrorBody::new(ErrorCode::Unreachable, why)
            })?)
        }
        Way::Here(node) if node.host() == context.own => {
            return Err(ErrorBody::new(
                ErrorCode::Internal,
                "that machine is this host itself",
            ));
        }
        Way::Here(_) => None,
    };
    // Reaching it took its time, in which it may have been withdrawn.
    if let Err(no) = offered()?
        && !matches!(no, NoWay::Away(_))
    {
        return Err(no.body());
    }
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
    let far = far.as_deref();
    thread::scope(|scope| {
        let _ends = Ends(&over);
        let watcher = thread::Builder::new()
            .name("bohio-gateway".to_owned())
            .spawn_scoped(scope, || {
                let mut away = 0;
                while !over.wait(context.recheck) {
                    // An application that cannot say whether the peer may stay has not said that it may.
                    let why = match asked(|| gateway.stands(&context.peer, &id, &way)) {
                        Ok(Ok(())) => {
                            away = 0;
                            continue;
                        }
                        Ok(Err(NoWay::Away(_))) if away + 1 < LOOKS_AWAY => {
                            away += 1;
                            continue;
                        }
                        Ok(Err(no)) => no.body(),
                        Err(failed) => failed,
                    };
                    tracing::info!(peer = %context.peer, machine = %id, "a machine was withdrawn");
                    relay.close_with(CloseReason::Revoked, &why.message);
                    return far.into_iter().for_each(Channel::close);
                }
            });
        // Without what looks again a withdrawn machine would stay open, so it is not served.
        if watcher.is_ok() {
            match (&way, far) {
                (Way::Here(node), _) => {
                    let _ = asked(|| node.serve_only(&Under(&**relay), &context.peer));
                }
                (_, Some(far)) => carry(&**relay, far, context),
                _ => {}
            }
        }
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
                // A stream's `send` does not wait for room; this does.
                Ok(Some(message)) if to.send_timeout(&message, None).is_ok() => {}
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

/// Tells the watcher that what it watches ended, also when that was a panic.
struct Ends<'a>(&'a Over);

impl Drop for Ends<'_> {
    fn drop(&mut self) {
        self.0.end();
    }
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
