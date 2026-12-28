//! The bounds on a waiting queue, kept apart from where its entries are stored.

use alloc::collections::VecDeque;
use core::cmp::Reverse;
use core::net::{IpAddr, SocketAddr};
use core::time::Duration;
use std::collections::{HashMap, HashSet};
use std::time::Instant;

use crate::id::PeerId;
use crate::store::{DEFAULT_IPV6_PREFIX, WaitingLimits, source_key};

/// The least time between two new records from one source, unless
/// [`record_interval`](WaitingQueueBuilder::record_interval) says otherwise.
pub const DEFAULT_RECORD_INTERVAL: Duration = Duration::from_secs(1);

/// What a source at [`per_source`](WaitingLimits::per_source) entries does with a newcomer.
///
/// In text `refuse` or `replace-oldest`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, coqui_builder::Leaf)]
#[map(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum WhenFull {
    /// Refuses the newcomer and leaves those waiting alone. A flood can fill a source, so that
    /// nobody new is recorded from it until an operator clears it, but cannot remove anyone.
    #[default]
    Refuse,
    /// Replaces the source's oldest entry. Peers sharing a source (everyone behind one reverse
    /// proxy, when it is what connects) can then flush each other from the queue.
    ReplaceOldest,
}

/// What a host at [`total`](WaitingLimits::total) entries does with a newcomer.
///
/// In text `refuse` or `replace-largest-source`. Neither protects everyone: refusing lets
/// strangers from enough sources fill the queue and shut every newcomer out until an operator
/// clears it; replacing lets them push out those who wait, so that a peer is listed only until
/// enough others arrive. The host chooses which of the two it can live with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, coqui_builder::Leaf)]
#[map(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum WhenTotalFull {
    /// Refuses the newcomer and leaves those waiting alone.
    #[default]
    Refuse,
    /// The source with the most entries loses its oldest, the newcomer counted in its own
    /// source; among sources with as many, the entry waiting longest goes. A source that floods
    /// so pushes out its own, and a peer alone at its source is kept while another source holds
    /// more.
    ReplaceLargestSource,
}

/// What [`WaitingQueue::admit`] decided for one peer.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Admission {
    /// Whether to record the peer as waiting now.
    pub record: bool,
    /// Entries to remove before recording: the oldest of the newcomer's source past its share
    /// ([`WhenFull::ReplaceOldest`]), then those pushed out for the total
    /// ([`WhenTotalFull::ReplaceLargestSource`]). Empty when `record` is false.
    ///
    /// Each was stored as far as the queue knows. A host where a removal fails, or that did not
    /// tell the queue what it removed ([`forget`](WaitingQueue::forget),
    /// [`prune`](WaitingQueue::prune)), may free no place by removing these: it records the
    /// newcomer only when, with them gone, it stores fewer than
    /// [`total`](WaitingLimits::total).
    pub evict: Vec<PeerId>,
}

/// What a remembered entry is to the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// The host stores it.
    Stored,
    /// The host no longer stores it (accepted, removed, or recorded from another source). It
    /// keeps its source's place until `rerecord` passed.
    Gone,
    /// Pushed out for the total. It holds the peer and its source back, and takes no place.
    PushedOut,
}

#[derive(Debug, Clone, Copy)]
struct Entry {
    id: PeerId,
    at: Instant,
    /// Tells entries of one instant apart: the one remembered first is the older.
    order: u64,
    state: State,
}

/// An entry's source, as the queue groups them.
type Bucket = Option<IpAddr>;

/// Decides which unaccepted peers are recorded as waiting, without storing anything: the
/// policy of [`TrustStore::record_waiting`](crate::TrustStore::record_waiting), for a host
/// that keeps its waiting entries elsewhere.
///
/// A source is an IPv4 address (an IPv4-mapped IPv6 address counts as its IPv4 address), an
/// IPv6 prefix of [`ipv6_prefix`](WaitingQueueBuilder::ipv6_prefix) bits (/64 unless set,
/// since one holder controls every address of a /64), or no address at all, which is one
/// source. The queue remembers what it admitted, per source, oldest first. On its own it
/// forgets only what a source gives up past `per_source`, and, under
/// [`WhenTotalFull::ReplaceLargestSource`], pushed-out entries past their time.
#[derive(Debug, Clone, coqui_builder::Configured)]
pub struct WaitingQueue {
    #[configured]
    settings: WaitingSettings,
    sources: HashMap<Bucket, VecDeque<Entry>>,
    next: u64,
}

/// What a [`WaitingQueue`] is built from, in the form a file, a form or a peer fills.
///
/// Every key is optional (an absent one is its default) and an unknown key is refused. The type
/// is `Describe`, so a `Partial<WaitingSettings>` is filled from text and built, and it is
/// `#[non_exhaustive]`: start from [`Default`] and assign the fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq, coqui_builder::Describe)]
#[builder(setters_on = WaitingQueueBuilder)]
#[map(deny_unknown_fields)]
#[non_exhaustive]
pub struct WaitingSettings {
    /// The bounds on entries. Default [`WaitingLimits::default`].
    #[map(default = WaitingSettings::default().limits)]
    pub limits: WaitingLimits,
    /// The IPv6 prefix length sources are grouped by: 64, since one holder controls every address
    /// of a /64. 128 counts each address alone, which lets the holder of a subnet fill the queue;
    /// values above 128 are 128. IPv4 sources, IPv4-mapped IPv6 ones included, count per address.
    #[map(default = WaitingSettings::default().ipv6_prefix)]
    pub ipv6_prefix: u8,
    /// What a source at its limit does with a newcomer. Default [`WhenFull::Refuse`], so that
    /// strangers sharing a source cannot flush those already waiting.
    #[map(default = WaitingSettings::default().when_full)]
    pub when_full: WhenFull,
    /// What a newcomer gets once [`total`](WaitingLimits::total) entries are stored. Default
    /// [`WhenTotalFull::Refuse`].
    #[map(default = WaitingSettings::default().when_total_full)]
    pub when_total_full: WhenTotalFull,
    /// The least time between two new records from one source, each record being a synced write
    /// a stranger can cause. Default [`DEFAULT_RECORD_INTERVAL`]; zero is no limit.
    #[map(default = WaitingSettings::default().record_interval)]
    pub record_interval: Duration,
}

impl Default for WaitingSettings {
    fn default() -> Self {
        Self {
            limits: WaitingLimits::default(),
            ipv6_prefix: DEFAULT_IPV6_PREFIX,
            when_full: WhenFull::default(),
            when_total_full: WhenTotalFull::default(),
            record_interval: DEFAULT_RECORD_INTERVAL,
        }
    }
}

impl WaitingSettings {
    /// Every setting that differs from its default, named by key path (`limits.per_source`).
    pub fn non_defaults(&self) -> Vec<coqui_builder::NonDefault> {
        coqui_builder::non_defaults(self)
    }
}

/// What a [`WaitingQueueBuilder`] collects: the settings.
///
/// Build the queue with [`WaitingQueue::builder`].
#[derive(coqui_builder::Builder, Debug)]
#[builder(build = WaitingQueue)]
pub struct WaitingQueueParts {
    settings: WaitingSettings,
}

impl From<WaitingQueueParts> for WaitingQueue {
    fn from(parts: WaitingQueueParts) -> Self {
        Self::from_settings(parts.settings)
    }
}

impl WaitingQueue {
    /// An empty queue under `settings`; an IPv6 prefix above 128 is 128.
    pub(crate) fn from_settings(settings: WaitingSettings) -> Self {
        Self {
            settings: WaitingSettings {
                ipv6_prefix: settings.ipv6_prefix.min(128),
                ..settings
            },
            sources: HashMap::new(),
            next: 0,
        }
    }

    /// An empty queue under `limits` with every other setting at its default:
    /// `WaitingQueue::builder().limits(limits).build()`.
    pub fn new(limits: WaitingLimits) -> Self {
        Self::from_settings(WaitingSettings {
            limits,
            ..WaitingSettings::default()
        })
    }

    /// The settings it was built from.
    pub fn settings(&self) -> WaitingSettings {
        self.settings
    }

    /// What it does with a newcomer to a full source.
    pub fn when_full(&self) -> WhenFull {
        self.settings.when_full
    }

    /// What it does with a newcomer once [`total`](WaitingLimits::total) entries are stored.
    pub fn when_total_full(&self) -> WhenTotalFull {
        self.settings.when_total_full
    }

    /// The least time between two new records from one source.
    pub fn record_interval(&self) -> Duration {
        self.settings.record_interval
    }

    /// The limits it applies.
    pub fn limits(&self) -> WaitingLimits {
        self.settings.limits
    }

    /// The IPv6 prefix length sources are grouped by.
    pub fn ipv6_prefix(&self) -> u8 {
        self.settings.ipv6_prefix
    }

    /// Decides whether `id`, from `source`, is recorded now.
    ///
    /// `stored` is how many waiting entries the host holds. The host checks itself whether `id`
    /// is already stored, and does not call this then. A newcomer is refused, and nothing is
    /// evicted for it, when:
    ///
    /// - the same peer from the same source was recorded within
    ///   [`rerecord`](WaitingLimits::rerecord);
    /// - its source recorded anyone within [`record_interval`](WaitingQueue::record_interval);
    /// - its source is at [`per_source`](WaitingLimits::per_source) and [`WhenFull::Refuse`]
    ///   holds (with [`WhenFull::ReplaceOldest`] the source's oldest entries are listed in
    ///   [`Admission::evict`] instead);
    /// - `stored` is at [`total`](WaitingLimits::total) or above and [`WhenTotalFull::Refuse`]
    ///   holds, even for a source that would have replaced its own.
    ///
    /// Under [`WhenTotalFull::ReplaceLargestSource`], a newcomer that passes these and finds no
    /// place gets as many entries listed as leave one below `total`. Only entries the queue
    /// knows the host stores are counted and chosen: it learns of others through
    /// [`remember`](WaitingQueue::remember), and of accepted or removed ones through
    /// [`forget`](WaitingQueue::forget) or [`prune`](WaitingQueue::prune), which the host calls
    /// before this. When it knows too few to make the place, the newcomer is refused.
    pub fn admit(
        &mut self,
        id: PeerId,
        source: Option<SocketAddr>,
        stored: usize,
        now: Instant,
    ) -> Admission {
        let refused = Admission {
            record: false,
            evict: Vec::new(),
        };
        let WaitingLimits {
            per_source,
            total,
            rerecord,
            ..
        } = self.settings.limits;
        let replaces = self.settings.when_total_full == WhenTotalFull::ReplaceLargestSource;
        if total == 0 || per_source == 0 || (stored >= total && !replaces) {
            return refused;
        }
        let interval = self.settings.record_interval;
        let bucket = self.bucket(source);
        // What the newcomer's source gives up to take one more.
        let mut given_up = Vec::new();
        let mut evict = Vec::new();
        if let Some(held) = self.sources.get(&bucket) {
            let throttled = held.iter().any(|entry| {
                let age = now.saturating_duration_since(entry.at);
                age < interval || (entry.id == id && age < rerecord)
            });
            if throttled {
                return refused;
            }
            let share = || {
                held.iter()
                    .filter(|entry| entry.id != id && entry.state != State::PushedOut)
            };
            let excess = (share().count() + 1).saturating_sub(per_source);
            if excess > 0 && self.settings.when_full == WhenFull::Refuse {
                return refused;
            }
            for entry in share().take(excess) {
                given_up.push(entry.order);
                if entry.state == State::Stored {
                    evict.push(entry.id);
                }
            }
        }
        let wanted = stored
            .saturating_sub(evict.len())
            .saturating_add(1)
            .saturating_sub(total);
        let Some(pushed) = self.largest(bucket, id, &given_up, wanted) else {
            return refused;
        };

        for held in self.sources.values_mut() {
            for entry in held {
                // Recorded from here, it is stored from nowhere else.
                if entry.id == id && entry.state == State::Stored {
                    entry.state = State::Gone;
                }
                if pushed.iter().any(|(order, _)| *order == entry.order) {
                    entry.state = State::PushedOut;
                }
            }
        }
        if let Some(held) = self.sources.get_mut(&bucket) {
            held.retain(|entry| !given_up.contains(&entry.order));
        }
        if !pushed.is_empty() {
            let throttle = rerecord.max(interval);
            for held in self.sources.values_mut() {
                held.retain(|entry| {
                    entry.state != State::PushedOut
                        || now.saturating_duration_since(entry.at) < throttle
                });
            }
            self.sources.retain(|_, held| !held.is_empty());
        }
        self.insert(bucket, id, now);
        evict.extend(pushed.into_iter().map(|(_, pushed)| pushed));
        Admission {
            record: true,
            evict,
        }
    }

    /// The `wanted` entries to push out for `newcomer` from `own`, as `(order, id)`: each the
    /// oldest of the source then holding the most, `own` counting one more; `None` when fewer
    /// are known to be stored.
    fn largest(
        &self,
        own: Bucket,
        newcomer: PeerId,
        given_up: &[u64],
        wanted: usize,
    ) -> Option<Vec<(u64, PeerId)>> {
        if wanted == 0 {
            return Some(Vec::new());
        }
        let mut sources: Vec<(usize, VecDeque<&Entry>)> = self
            .sources
            .iter()
            .map(|(bucket, held)| {
                let stored: VecDeque<&Entry> = held
                    .iter()
                    .filter(|entry| {
                        entry.state == State::Stored
                            && entry.id != newcomer
                            && !given_up.contains(&entry.order)
                    })
                    .collect();
                (stored.len() + usize::from(*bucket == own), stored)
            })
            .collect();
        let mut chosen = Vec::new();
        while chosen.len() < wanted {
            let (count, entries) = sources
                .iter_mut()
                .filter(|(_, entries)| !entries.is_empty())
                .max_by_key(|(count, entries)| {
                    let oldest = entries.front().map(|entry| (entry.at, entry.order));
                    (*count, Reverse(oldest))
                })?;
            let entry = entries.pop_front()?;
            *count -= 1;
            chosen.push((entry.order, entry.id));
        }
        Some(chosen)
    }

    fn bucket(&self, source: Option<SocketAddr>) -> Bucket {
        source.map(|source| source_key(source.ip(), self.settings.ipv6_prefix))
    }

    /// Puts `id` among the entries of `bucket`, placed by `at`, as one the host stores.
    fn insert(&mut self, bucket: Bucket, id: PeerId, at: Instant) {
        let order = self.next;
        self.next += 1;
        let held = self.sources.entry(bucket).or_default();
        held.retain(|entry| entry.id != id);
        let position = held
            .iter()
            .position(|entry| entry.at > at)
            .unwrap_or(held.len());
        held.insert(
            position,
            Entry {
                id,
                at,
                order,
                state: State::Stored,
            },
        );
    }

    /// [`remember`](WaitingQueue::remember) keeping what is past `per_source` too, so that a
    /// source that stores more counts all of it.
    pub(crate) fn seed(&mut self, id: PeerId, source: Option<SocketAddr>, at: Instant) {
        self.insert(self.bucket(source), id, at);
    }

    /// The ids the queue knows the host stores.
    pub(crate) fn stored_ids(&self) -> HashSet<PeerId> {
        self.sources
            .values()
            .flatten()
            .filter(|entry| entry.state == State::Stored)
            .map(|entry| entry.id)
            .collect()
    }

    /// Remembers that `id` from `source` was recorded at `at` and is stored, for a host that
    /// seeds the queue from entries it stored earlier, or that another process wrote. Entries
    /// past `per_source` for that source are forgotten, oldest first, and returned: unless the
    /// host removes them, the queue neither counts nor evicts them.
    pub fn remember(&mut self, id: PeerId, source: Option<SocketAddr>, at: Instant) -> Vec<PeerId> {
        let bucket = self.bucket(source);
        self.insert(bucket, id, at);
        let mut forgotten = Vec::new();
        if let Some(held) = self.sources.get_mut(&bucket) {
            let takes_place = |entry: &Entry| entry.state != State::PushedOut;
            let places = held.iter().filter(|entry| takes_place(entry)).count();
            for _ in self.settings.limits.per_source..places {
                let oldest = held.iter().position(takes_place);
                if let Some(entry) = oldest.and_then(|at| held.remove(at))
                    && entry.state == State::Stored
                {
                    forgotten.push(entry.id);
                }
            }
        }
        self.sources.retain(|_, held| !held.is_empty());
        forgotten
    }

    /// Notes which entries the host no longer stores (`stored` is false for them), and forgets
    /// each once its [`rerecord`](WaitingLimits::rerecord) time has passed. Within it the entry
    /// still keeps the same peer from being recorded again from its source and holds its place
    /// there, but is not counted among the source's entries for the
    /// [`total`](WaitingLimits::total), nor evicted for it.
    ///
    /// For a host whose entries another process may accept or remove: without it, the queue
    /// remembers them, and its memory grows with every source it has seen.
    pub fn prune(&mut self, now: Instant, stored: impl Fn(&PeerId) -> bool) {
        let rerecord = self.settings.limits.rerecord;
        for held in self.sources.values_mut() {
            held.retain_mut(|entry| {
                if entry.state == State::Stored && !stored(&entry.id) {
                    entry.state = State::Gone;
                }
                entry.state == State::Stored || now.saturating_duration_since(entry.at) < rerecord
            });
        }
        self.sources.retain(|_, held| !held.is_empty());
    }

    /// The number of entries remembered, across every source.
    pub fn len(&self) -> usize {
        self.sources.values().map(VecDeque::len).sum()
    }

    /// Whether nothing is remembered.
    pub fn is_empty(&self) -> bool {
        self.sources.is_empty()
    }

    /// Forgets `id` from every source, as when the host accepts or removes it.
    pub fn forget(&mut self, id: &PeerId) {
        for held in self.sources.values_mut() {
            held.retain(|entry| entry.id != *id);
        }
        self.sources.retain(|_, held| !held.is_empty());
    }
}
