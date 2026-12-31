//! Other apps see and open what the person shares: this program is a Bohío node that leads to the machines of the
//! collection.
//!
//! An app proves its key, and the person lets that key in ([`Collection::let_in`]) and says what it may do with a folder, a
//! host or a connection ([`Collection::share`]). A machine that runs Bohío is reached through this program sealed end to end,
//! and what the app may do there is that machine's word. For any other machine this program makes a node ([`made`]).

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use bohio::config::{ListenConfig, NodeConfig};
use bohio::gateway::rights::{self, Acl, Allowed, Child, Entry, Inherit, Person, Roles, Subject};
use bohio::gateway::{Gateway, Machine, MadeFor, NoWay, Way};
use bohio::link::{GrantsError, Keys, NodeEvent, NodeEvents};
use bohio::listen;
use bohio::node::{Grants, Node};
use bohio::{Grant, Permission};
use bohio_app_collection::{Collection, Resolved, Share, Shared, Shelf};
use bohio_mdns::{Announced, Announcement};
use cabuya::auth::Identity;
use coqui_peer::{KeyMaterial, PeerId};
use sha2::{Digest as _, Sha256};

use crate::address;
use crate::app::{Error, Maker, Memory, Session};
use crate::here::{self, Target};
use crate::link;
use crate::made::{self, Asks};
use crate::model::{Event, Served, Serving};
use crate::saved;
use crate::vault::Keeper;

#[cfg(test)]
mod tests;

/// How long a node that was made for a machine is kept for the next app after the last one left.
const KEPT: Duration = Duration::from_secs(60);
/// How often the nodes nobody uses are looked for.
const TIDY: Duration = Duration::from_secs(5);
/// How often the collection is asked whether something changed, while somebody waits for that.
const LOOK: Duration = Duration::from_millis(250);
/// What an app hears of a machine that cannot be opened: the rest is for the person here.
const NOT_NOW: &str = "that machine cannot be opened now";
/// The same, of one that another node leads this app to.
const NOT_PASSED_ON: &str = "that machine is reached through another app, and is not passed on";
/// Of one whose connection goes through a relay.
const NOT_THROUGH: &str = "that machine is reached through a relay, and is not shared";
/// How many streams a minute one app may open on a machine: many short commands, or small pieces of files.
const OPENS_PER_MINUTE: u32 = 6000;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The collection as it was when it last changed.
struct View {
    changes: i64,
    shelf: Shelf,
    shared: Shared,
}

/// What a machine was opened from, and the session that asks for it.
struct Opening {
    id: String,
    from: Resolved,
    session: Arc<Session>,
}

impl Opening {
    /// Whether opening the machine now would lead to the same one in the same way, and nobody ended this.
    fn stands(&self, view: &View) -> bool {
        let same = view.shelf.connections.get(&self.id);
        same.is_some_and(|kept| view.shelf.resolve(kept) == self.from)
            && !self.session.closing()
            && !self.session.is_forgotten()
    }
}

/// A node that was made for a machine.
struct Made {
    node: Arc<Node>,
    opening: Arc<Opening>,
    maker: Maker,
    /// When it was last in use.
    used: Instant,
}

impl Drop for Made {
    fn drop(&mut self) {
        self.maker.over(&self.opening.session);
    }
}

/// What the person shares, as a node asks for it.
struct Gate {
    me: Weak<Self>,
    collection: Arc<Collection>,
    maker: Maker,
    /// The id of this program's own node.
    own: PeerId,
    /// The folder with the key of each node that was made.
    keys: PathBuf,
    roles: Roles,
    view: Mutex<Option<Arc<View>>>,
    made: Mutex<HashMap<String, Made>>,
    /// The machines each app was told of, so that one taken back is not one that never was.
    told: Mutex<HashMap<PeerId, HashSet<String>>>,
    /// Nobody is let in any more.
    closed: AtomicBool,
}

impl Gate {
    fn view(&self) -> Result<Arc<View>, String> {
        let said = |why: bohio_app_collection::Error| {
            tracing::warn!(%why, "what is shared cannot be read");
            "what is shared here cannot be read now".to_owned()
        };
        let mut view = lock(&self.view);
        let changes = self.collection.shared_changes().map_err(said)?;
        if let Some(view) = view.as_ref().filter(|view| view.changes == changes) {
            return Ok(Arc::clone(view));
        }
        let read = Arc::new(View {
            changes,
            shelf: self.collection.contents().map_err(said)?.into(),
            shared: self.collection.shared().map_err(said)?,
        });
        *view = Some(Arc::clone(&read));
        Ok(read)
    }

    fn is_let_in(&self, peer: &PeerId) -> bool {
        let id = peer.to_string();
        let is_let_in = !self.closed.load(Ordering::SeqCst)
            && self
                .view()
                .is_ok_and(|view| view.shared.guests.iter().any(|guest| guest.id == id));
        if !is_let_in {
            // Let in again, it is as one that never was.
            lock(&self.told).remove(peer);
        }
        is_let_in
    }

    /// What `peer` may do with the connection `id`.
    fn allowed(&self, view: &View, peer: &PeerId, id: &str) -> Allowed {
        let peer = peer.to_string();
        if !view.shared.guests.iter().any(|guest| guest.id == peer) {
            return Allowed::default();
        }
        let mut person = Person::default();
        person.name.clone_from(&peer);
        person.id.clone_from(&peer);
        let list = shared_list(view, &peer, id);
        self.roles.allowed(&list, &person).unwrap_or_else(|why| {
            tracing::warn!(%why, "what is shared with an app cannot be read, so nothing is");
            Allowed::default()
        })
    }

    /// Whether `peer` may open the connection `id`, and what it may do there.
    fn offered(&self, view: &View, peer: &PeerId, id: &str) -> Result<Allowed, NoWay> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(NoWay::Withdrawn);
        }
        let there = view.shelf.connections.get(id);
        if there.is_some_and(|kept| can_lead(&kept.scheme)) {
            let allowed = self.allowed(view, peer, id);
            if allowed.holds(rights::SEE) {
                return Ok(allowed);
            }
        }
        let known = lock(&self.told)
            .get(peer)
            .is_some_and(|told| told.contains(id));
        Err(match (known, there) {
            (false, _) => NoWay::Unknown,
            (true, None) => NoWay::Gone,
            (true, Some(_)) => NoWay::Withdrawn,
        })
    }

    /// The node made for the connection `id`, which opens as `resolved` says.
    fn made(
        &self,
        view: &View,
        id: &str,
        name: &str,
        resolved: &Resolved,
    ) -> Result<Arc<Node>, String> {
        // Declared first, so that it ends once the lock is free, however this returns.
        let before;
        let mut made = lock(&self.made);
        if self.closed.load(Ordering::SeqCst) {
            return Err("nothing is shared any more".to_owned());
        }
        if let Some(there) = made.get_mut(id)
            && there.opening.stands(view)
        {
            there.used = Instant::now();
            return Ok(Arc::clone(&there.node));
        }
        // The one there was opens the machine as it was.
        before = made.remove(id);
        if saved::through(resolved).is_some() {
            return Err(NOT_THROUGH.to_owned());
        }
        let request = saved::request(resolved)?;
        let (target, address) = Target::new(&resolved.scheme, request)?;
        let kind = resolved.scheme.clone();
        let identity = link::identity(&self.key_of(id)?)?;
        let memory = Memory::new(&self.collection, &kind, &address, None);
        let keeper = self.maker.vaults.as_ref().map(|vaults| {
            Keeper::of_connection(vaults, &self.collection, (id, name), resolved, &address)
        });
        let session = self.maker.aside(Some(memory), keeper);
        let asks = Asks::new(Arc::clone(&session));
        let ended = |why: String| {
            self.maker.over(&session);
            why
        };
        let sources = made::sources(target, &asks).map_err(ended)?;
        let me = self.me.upgrade().ok_or("nothing is shared any more")?;
        let opening = Arc::new(Opening {
            id: id.to_owned(),
            from: resolved.clone(),
            session: Arc::clone(&session),
        });
        let grants = Arc::new(OnMachine {
            gate: Arc::clone(&me),
            opening: Arc::clone(&opening),
            limits: limits(&kind),
        });
        let events = Arc::new(Visits {
            gate: Weak::clone(&self.me),
            opening: Arc::clone(&opening),
        });
        let node = Node::new(settings_of(self.own, name, &kind), identity, me, grants)
            .map_err(|why| ended(why.to_string()))?
            .with_events(events)
            .with_sources(sources);
        let node = Arc::new(node);
        made.insert(
            id.to_owned(),
            Made {
                node: Arc::clone(&node),
                opening,
                maker: self.maker.clone(),
                used: Instant::now(),
            },
        );
        drop(made);
        drop(before);
        Ok(node)
    }

    /// The file with the key of the node made for the connection `id`.
    fn key_of(&self, id: &str) -> Result<PathBuf, String> {
        std::fs::create_dir_all(&self.keys)
            .map_err(|why| format!("no key can be kept in {}: {why}", self.keys.display()))?;
        // An id is any text, and two that a file system takes for one name are still two machines.
        let name: String = Sha256::digest(id.as_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        Ok(self.keys.join(name))
    }

    /// Lets go of the nodes nobody has used for a while.
    fn tidy(&self) {
        let mut made = lock(&self.made);
        let unused = |_: &String, each: &mut Made| {
            // Whoever has the machine open holds its node.
            if Arc::strong_count(&each.node) > 1 {
                each.used = Instant::now();
            }
            each.used.elapsed() >= KEPT
        };
        let over: Vec<_> = made.extract_if(unused).collect();
        drop(made);
        // Its connections end outside of the lock.
        drop(over);
    }

    /// Where the node of a connection to one is, and who it must be.
    fn far(&self, resolved: &Resolved) -> Result<Way, NoWay> {
        let away = |why: String| {
            tracing::warn!(%why, "an app cannot open a machine");
            NoWay::Away(NOT_NOW.to_owned())
        };
        if saved::through(resolved).is_some() {
            return Err(NoWay::Away(NOT_THROUGH.to_owned()));
        }
        let open = saved::request(resolved).map_err(away)?;
        // An app would reach the node before the machine, and not what was shared with it.
        if address::behind(&open.address).map_err(away)?.1.is_some() {
            return Err(NoWay::Away(NOT_PASSED_ON.to_owned()));
        }
        let known_as = address::full(&open.address).map_err(away)?;
        let trusted = match open.node {
            Some(node) => Some(node),
            None => {
                let trusted = self.collection.trusted(&known_as);
                let trusted = trusted.map_err(|why| away(why.to_string()))?;
                trusted.map(|trusted| trusted.fingerprint)
            }
        };
        let node = trusted
            .ok_or_else(|| {
                let why = "nobody has said yet that this machine is the one that is meant";
                NoWay::Away(why.to_owned())
            })?
            .parse()
            .map_err(|_| away("what is kept of this node is not an id".to_owned()))?;
        let endpoint = address::endpoint(&open.address).map_err(away)?;
        Ok(Way::far(endpoint, node))
    }
}

/// How `served` is announced: the first place that other computers reach over plain TCP. The computer's name is not in it.
fn announced(served: &Served) -> Option<Announced> {
    let at = served.endpoints.iter().find_map(|endpoint| {
        let at: SocketAddr = endpoint.strip_prefix("tcp://")?.parse().ok()?;
        (!at.ip().is_loopback()).then_some(at)
    })?;
    let letters: Vec<char> = served
        .id
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect();
    let end: String = letters[letters.len().saturating_sub(6)..].iter().collect();
    let host = format!("bohio-{}", end.to_ascii_lowercase());
    let mut what = Announced::new("_bohio._tcp", &format!("Boh\u{ed}o {end}"), &host, at);
    what.id = Some(served.id.clone());
    Some(what)
}

/// Whether this program can lead to a connection of `scheme`. It never leads to a shell of this computer.
fn can_lead(scheme: &str) -> bool {
    scheme == saved::SCHEME || (here::opens(scheme) && scheme != here::LOCAL)
}

/// What is said of the connection `id` for the app `guest`, with what is said of all it is in.
fn shared_list(view: &View, guest: &str, id: &str) -> Acl {
    // From the innermost out; what a wrong record makes a circle is walked once.
    let mut around: Vec<&str> = Vec::new();
    let kept = view.shelf.connections.get(id);
    let mut at = kept.and_then(|kept| kept.parent.as_deref());
    while let Some(parent) = at.filter(|parent| !around.contains(parent)) {
        around.push(parent);
        at = match view.shelf.hosts.get(parent) {
            Some(host) => host.parent.as_deref(),
            None => view
                .shelf
                .folders
                .get(parent)
                .and_then(|folder| folder.parent.as_deref()),
        };
    }
    let own = |record: Option<&str>| {
        let shares = view.shared.shares.iter();
        shares
            .filter(|share| share.guest == guest && share.record.as_deref() == record)
            .fold(rights::list(), |list, share| list.entry(entry(share)))
    };
    let mut list = own(None);
    for record in around.into_iter().rev() {
        list = rights::inherited(&list, Child::Container, &own(Some(record)), None);
    }
    rights::inherited(&list, Child::Item, &own(Some(id)), None)
}

/// Whether Bohío has a role or an act of each name in `share`.
pub(crate) fn check(share: &Share) -> Result<(), String> {
    let nobody = Person::default();
    let list = rights::list().entry(entry(share));
    let read = Roles::default().allowed(&list, &nobody);
    read.map(drop).map_err(|why| why.to_string())
}

fn entry(share: &Share) -> Entry {
    let guest = Subject::Person(share.guest.clone());
    let entry = if share.denied {
        Entry::deny(guest, share.rights.clone())
    } else {
        Entry::allow(guest, share.rights.clone())
    };
    entry.inherit(Inherit::new(true, true))
}

/// All that a machine opened with `scheme` gives anybody.
fn limits(scheme: &str) -> Grant {
    // The account the machine is opened with is what bounds its files.
    Grant::allowing(made::acts(scheme).iter().copied()).with_fs_roots(["/"])
}

fn settings_of(own: PeerId, name: &str, kind: &str) -> NodeConfig {
    let mut config = NodeConfig {
        name: name.to_owned(),
        made_for: Some(MadeFor {
            by: own,
            kind: Some(kind.to_owned()),
            os: None,
            arch: None,
        }),
        ..NodeConfig::default()
    };
    config.link.max_opens_per_minute = OPENS_PER_MINUTE;
    // Many a server cannot be asked to flush a file, and would then take none.
    config.filesystem.sync_writes = false;
    config.gui.enabled = here::shows_a_screen(kind);
    // The lock is the machine's own: whoever may type there may type its password too.
    config.gui.input_when_locked = true;
    config.gui.input_when_lock_unknown = true;
    config
}

/// The folders and the host a connection is in, outermost first.
fn group_of(shelf: &Shelf, parent: Option<&str>) -> Vec<String> {
    let mut names = Vec::new();
    let mut seen = HashSet::new();
    let mut at = parent;
    while let Some(id) = at.filter(|id| seen.insert(*id)) {
        let (name, outer) = match (shelf.hosts.get(id), shelf.folders.get(id)) {
            (Some(host), _) => (&host.name, &host.parent),
            (None, Some(folder)) => (&folder.name, &folder.parent),
            (None, None) => break,
        };
        names.push(name.clone());
        at = outer.as_deref();
    }
    names.reverse();
    names
}

impl Gateway for Gate {
    fn machines(&self, peer: &PeerId) -> Result<Vec<Machine>, String> {
        let view = self.view()?;
        let mut rows = Vec::new();
        for (id, kept) in &view.shelf.connections {
            // What another node leads to is not passed on.
            let elsewhere = kept.scheme == saved::SCHEME
                && kept.path.as_ref().is_some_and(|path| path.contains('#'));
            if elsewhere || !can_lead(&kept.scheme) {
                continue;
            }
            let allowed = self.allowed(&view, peer, id);
            if !allowed.holds(rights::SEE) {
                continue;
            }
            let mut row = Machine::new(id, &kept.name);
            row.group = group_of(&view.shelf, kept.parent.as_deref());
            row.kind = Some(kept.scheme.clone());
            row.made = kept.scheme != saved::SCHEME;
            // Of another node only that node knows what the app may do there.
            if row.made {
                let grant = allowed.grant(&limits(&kept.scheme));
                row.acts = grant
                    .permissions()
                    .map(|act| act.name().to_owned())
                    .collect();
            }
            rows.push(row);
        }
        let mut told = lock(&self.told);
        let told = told.entry(*peer).or_default();
        told.extend(rows.iter().map(|row| row.id.clone()));
        Ok(rows)
    }

    fn offers(&self, peer: &PeerId, id: &str) -> Result<(), NoWay> {
        let view = self.view().map_err(NoWay::Away)?;
        self.offered(&view, peer, id).map(drop)
    }

    fn way(&self, peer: &PeerId, id: &str) -> Result<Way, NoWay> {
        let view = self.view().map_err(NoWay::Away)?;
        self.offered(&view, peer, id)?;
        let kept = view.shelf.connections.get(id).ok_or(NoWay::Gone)?;
        let resolved = view.shelf.resolve(kept);
        tracing::info!(app = %peer, machine = %kept.name, kind = %kept.scheme, "an app opens a machine");
        if kept.scheme == saved::SCHEME {
            return self.far(&resolved);
        }
        let made = self.made(&view, id, &kept.name, &resolved);
        made.map(Way::Here).map_err(|why| {
            tracing::warn!(machine = %kept.name, %why, "an app cannot open a machine");
            NoWay::Away(NOT_NOW.to_owned())
        })
    }

    fn stands(&self, peer: &PeerId, id: &str, way: &Way) -> Result<(), NoWay> {
        let view = self.view().map_err(NoWay::Away)?;
        self.offered(&view, peer, id)?;
        let stands = match way {
            Way::Here(node) => lock(&self.made)
                .get(id)
                .is_some_and(|made| Arc::ptr_eq(&made.node, node) && made.opening.stands(&view)),
            Way::Far { address, node, .. } => {
                let kept = view.shelf.connections.get(id).ok_or(NoWay::Gone)?;
                kept.scheme == saved::SCHEME
                    && matches!(
                        self.far(&view.shelf.resolve(kept)),
                        Ok(Way::Far { address: now, node: who, .. }) if now == *address && who == *node
                    )
            }
            _ => false,
        };
        if stands { Ok(()) } else { Err(NoWay::Moved) }
    }

    fn changed(&self, seen: u64, limit: Duration) -> u64 {
        let until = Instant::now() + limit;
        loop {
            // One more than the count, since a caller that has seen nothing yet names 0.
            let now = self.collection.shared_changes().ok();
            let now = now.and_then(|changes| u64::try_from(changes).ok()?.checked_add(1));
            let left = until.saturating_duration_since(Instant::now());
            match now {
                Some(now) if now != seen => return now,
                _ if left.is_zero() => return seen,
                _ => thread::sleep(LOOK.min(left)),
            }
        }
    }
}

impl Keys for Gate {
    fn is_accepted(&self, peer: &PeerId) -> bool {
        self.is_let_in(peer)
    }

    fn stranger(&self, peer: &PeerId, _: &KeyMaterial, source: Option<SocketAddr>) {
        let from = source.map(|source| source.to_string());
        self.maker.queue.knocked(peer.to_string(), from);
    }
}

/// What the apps may do on this program's own node: be led to machines, and nothing on this computer.
struct AtTheGate(Arc<Gate>);

impl Grants for AtTheGate {
    fn grant(&self, peer: &PeerId) -> Result<Grant, GrantsError> {
        Ok(if self.0.is_let_in(peer) {
            Grant::allowing([Permission::Machines])
        } else {
            Grant::none()
        })
    }
}

/// What the apps may do on one machine.
struct OnMachine {
    gate: Arc<Gate>,
    opening: Arc<Opening>,
    limits: Grant,
}

impl Grants for OnMachine {
    fn grant(&self, peer: &PeerId) -> Result<Grant, GrantsError> {
        let view = self.gate.view().map_err(GrantsError::new)?;
        Ok(match self.gate.offered(&view, peer, &self.opening.id) {
            Ok(allowed) if self.opening.stands(&view) => allowed.grant(&self.limits),
            _ => Grant::none(),
        })
    }
}

/// Tells the person which app is on a machine, and the log what it does there.
struct Visits {
    gate: Weak<Gate>,
    opening: Arc<Opening>,
}

impl NodeEvents for Visits {
    fn event(&self, event: &NodeEvent) {
        let Opening { id, session, .. } = &*self.opening;
        let (app, here) = match event {
            NodeEvent::LinkUp { peer, .. } => (peer, true),
            NodeEvent::LinkDown { peer } => (peer, false),
            NodeEvent::Opened { peer, protocol } => {
                tracing::info!(app = %peer, machine = %id, %protocol, "an app uses a machine");
                return;
            }
            NodeEvent::Refused { peer, protocol } | NodeEvent::Revoked { peer, protocol } => {
                tracing::info!(app = %peer, machine = %id, %protocol, "an app may not do that on a machine");
                return;
            }
            _ => return,
        };
        // Nothing is told of a session after its end.
        if let Some(gate) = self.gate.upgrade().filter(|_| !session.closing()) {
            gate.maker.queue.push(Event::Visited {
                session: session.id(),
                app: app.to_string(),
                connection: id.clone(),
                here,
            });
        }
    }
}

/// The node of this program, while it serves.
pub(crate) struct Open {
    gate: Arc<Gate>,
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
    pub(crate) served: Served,
    /// Taken back when this is closed.
    announcement: Mutex<Option<Announcement>>,
}

impl Open {
    /// Listens as `how` says, with what `collection` shares.
    pub(crate) fn new(
        how: &Serving,
        identity: Identity,
        keys: &Path,
        collection: &Arc<Collection>,
        maker: Maker,
    ) -> Result<Self, Error> {
        let own = identity.peer_id();
        let gate = Arc::new_cyclic(|me| Gate {
            me: Weak::clone(me),
            collection: Arc::clone(collection),
            maker,
            own,
            keys: keys.to_owned(),
            roles: Roles::default(),
            view: Mutex::default(),
            made: Mutex::default(),
            told: Mutex::default(),
            closed: AtomicBool::new(false),
        });
        let config = NodeConfig {
            name: "bohio-app".to_owned(),
            ..NodeConfig::default()
        };
        let settings = config.link.settings();
        let refused = |why: String| Error::NotServed(why);
        let mut listening = Vec::new();
        for endpoint in &how.endpoints {
            let entry = ListenConfig {
                endpoint: endpoint.clone(),
                ..ListenConfig::default()
            };
            let bound =
                listen::bind(&entry, &settings, None).map_err(|why| refused(why.to_string()))?;
            listening.push(bound);
        }
        if listening.is_empty() {
            return Err(refused("it is not said where to listen".to_owned()));
        }
        let node = Node::new(
            config,
            identity,
            Arc::clone(&gate) as Arc<dyn Keys>,
            Arc::new(AtTheGate(Arc::clone(&gate))),
        )
        .map_err(|why| refused(why.to_string()))?
        .with_sources(bohio::access::Sources::unconfigured())
        .with_gateway(Arc::clone(&gate) as Arc<dyn Gateway>);
        let node = Arc::new(node);
        let endpoints = listening
            .iter()
            .map(|listener| listener.address().to_string())
            .collect();
        let mut open = Self {
            gate,
            stop: Arc::default(),
            threads: Vec::new(),
            served: Served {
                id: own.to_string(),
                endpoints,
                announced_as: None,
                not_announced: None,
            },
            announcement: Mutex::default(),
        };
        for listener in listening {
            let (node, stop) = (Arc::clone(&node), Arc::clone(&open.stop));
            open.spawn("app-gate", move || {
                if let Err(why) = node.serve_listening(&listener, &stop) {
                    tracing::warn!(address = %listener.address(), %why, "nothing is served there any more");
                }
            })?;
        }
        let (gate, stop) = (Arc::downgrade(&open.gate), Arc::clone(&open.stop));
        open.spawn("app-gate-tidy", move || {
            while !stop.load(Ordering::SeqCst) {
                thread::park_timeout(TIDY);
                let Some(gate) = gate.upgrade() else { break };
                gate.tidy();
            }
        })?;
        if how.announce
            && let Some(what) = announced(&open.served)
        {
            match Announcement::start(&what) {
                Ok(announcement) => {
                    open.served.announced_as = Some(what.name);
                    *lock(&open.announcement) = Some(announcement);
                }
                Err(why) => open.served.not_announced = Some(why),
            }
        }
        Ok(open)
    }

    fn spawn(&mut self, name: &str, work: impl FnOnce() + Send + 'static) -> Result<(), Error> {
        let started = thread::Builder::new().name(name.to_owned()).spawn(work);
        self.threads
            .push(started.map_err(|why| Error::Thread(why.to_string()))?);
        Ok(())
    }
}

impl Open {
    /// Lets nobody in any more and ends every question, without waiting for what is still open.
    pub(crate) fn close(&self) {
        self.gate.closed.store(true, Ordering::SeqCst);
        self.stop.store(true, Ordering::SeqCst);
        let announcement = lock(&self.announcement).take();
        drop(announcement);
        // The nodes hold the gate, so it would keep itself.
        let made = std::mem::take(&mut *lock(&self.gate.made));
        drop(made);
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // What waits for an answer would hold the threads up.
        self.close();
        for thread in self.threads.drain(..) {
            thread.thread().unpark();
            let _ = thread.join();
        }
    }
}
