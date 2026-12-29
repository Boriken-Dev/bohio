use alloc::boxed::Box;
use alloc::collections::VecDeque;
use alloc::sync::Arc;
use core::fmt;
use core::net::{IpAddr, Ipv6Addr, SocketAddr};
use core::str::FromStr;
use core::time::Duration;
use std::io;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Instant, SystemTime};

use data_encoding::{HEXLOWER, HEXLOWER_PERMISSIVE};
use sha2::{Digest as _, Sha256};

use crate::clock::{Clock, from_unix_seconds, unix_seconds};
use crate::error::Error;
use crate::id::PeerId;
use crate::key::KeyMaterial;
use crate::pem;
use crate::random::Random;
use crate::storage::{Access, Storage};
use crate::waiting::{WaitingQueue, WaitingSettings, WhenFull, WhenTotalFull};
use coqui_builder::builder::Holds;

/// The version of the record format [`TrustStore`] writes and reads.
pub const FORMAT_VERSION: u32 = 1;

/// The longest invitation label, in bytes.
pub const MAX_LABEL: usize = 128;

/// Rotation events kept for [`TrustStore::take_rotation_events`]; older ones are dropped.
const MAX_EVENTS: usize = 1024;

/// The IPv6 prefix length a waiting source is grouped by, unless the store is given another:
/// one /64 is the usual end-site subnet, and its holder can use any address in it.
pub(crate) const DEFAULT_IPV6_PREFIX: u8 = 64;

/// How far ahead of [`Instant::now`] the store's queue counts its time, about a thousand years:
/// on Windows an `Instant` cannot go back past the boot, and a waiting record can be older.
const QUEUE_AHEAD: Duration = Duration::from_secs(1 << 35);

/// The sections records are kept in.
const ACCEPTED: &str = "accepted";
const WAITING: &str = "waiting";
const SUCCESSORS: &str = "successors";
const INVITATIONS: &str = "invitations";

/// The name whoever replaces waiting records locks.
const WAITING_LOCK: &str = "waiting.lock";

/// The name whoever changes who is accepted, or announced as a successor, locks.
const ACCEPTED_LOCK: &str = "accepted.lock";

/// The `Retires:` of a key whose removal could not finish: refused, since 1970 is past, and still
/// naming the successor that is to go with it.
const REMOVED: u64 = 0;

/// Bounds on the waiting queue.
///
/// Every key is optional (an absent one is its default) and an unknown key is refused.
/// `rerecord` is a duration: `60`, `30s`, `250ms`. The struct is `#[non_exhaustive]`: start from
/// [`Default`] and assign the fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq, coqui_builder::Describe)]
#[map(deny_unknown_fields)]
#[non_exhaustive]
pub struct WaitingLimits {
    /// Entries one source may hold; past it, a newcomer is refused unless the store says otherwise
    /// ([`WhenFull`]). A source is an IPv4 address, or an IPv6 prefix
    /// (/64 by default).
    #[map(default = WaitingLimits::default().per_source)]
    pub per_source: usize,
    /// Entries the whole store may hold; at it nothing is recorded, unless the queue
    /// replaces ([`WhenTotalFull`]).
    #[map(default = WaitingLimits::default().total)]
    pub total: usize,
    /// How long the same peer from the same source is not recorded again.
    #[map(default = WaitingLimits::default().rerecord)]
    pub rerecord: Duration,
}

impl Default for WaitingLimits {
    fn default() -> Self {
        Self {
            per_source: 16,
            total: 1_000,
            rerecord: Duration::from_secs(60),
        }
    }
}

/// How an accepted peer's key is replaced by its successor.
///
/// Read like [`WaitingLimits`]; `retire_after` is a duration. `#[non_exhaustive]`:
/// start from [`Default`] and assign the fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq, coqui_builder::Describe)]
#[map(deny_unknown_fields)]
#[non_exhaustive]
pub struct RotationOptions {
    /// How long the old key stays accepted once its successor is promoted. Default 24 hours.
    #[map(default = RotationOptions::default().retire_after)]
    pub retire_after: Duration,
    /// Whether a successor waits for [`TrustStore::promote_successor`] instead of being
    /// promoted by the method the first time the peer proves it. Default `false`.
    #[map(default = RotationOptions::default().require_approval)]
    pub require_approval: bool,
    /// Whether [`TrustStore::promote_successor`] promotes a successor nobody proved
    /// ([`TrustStore::prove_successor`]): the old key's holder then vouches alone for a key
    /// that may not be its own. Default `false`.
    #[map(default = RotationOptions::default().allow_unproven)]
    pub allow_unproven: bool,
}

impl Default for RotationOptions {
    fn default() -> Self {
        Self {
            retire_after: Duration::from_secs(24 * 3600),
            require_approval: false,
            allow_unproven: false,
        }
    }
}

/// How [`TrustStore::invite`] makes an invitation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct InvitationOptions {
    /// How long the invitation can be redeemed, in whole seconds. Default 24 hours; zero is an
    /// error.
    pub valid_for: Duration,
    /// How many times it can be redeemed. Default 1; zero is an error.
    pub uses: u32,
}

impl Default for InvitationOptions {
    fn default() -> Self {
        Self {
            valid_for: Duration::from_secs(24 * 3600),
            uses: 1,
        }
    }
}

/// A peer waiting for acceptance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct WaitingEntry {
    /// The peer's id.
    pub id: PeerId,
    /// The address the handshake came from; `None` when the caller did not know it.
    pub source: Option<SocketAddr>,
}

/// The id of an invitation: the SHA-256 of its secret, and the name of its record. Knowing it
/// does not let anyone redeem the invitation.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct InvitationId([u8; 32]);

impl InvitationId {
    /// The id of the invitation whose secret is `secret`.
    pub fn of(secret: &[u8; 32]) -> Self {
        Self(Sha256::digest(secret).into())
    }

    /// 64 lowercase hexadecimal characters.
    pub fn hex(&self) -> String {
        HEXLOWER.encode(&self.0)
    }
}

impl fmt::Display for InvitationId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.hex())
    }
}

impl fmt::Debug for InvitationId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "InvitationId({})", self.hex())
    }
}

impl FromStr for InvitationId {
    type Err = Error;

    /// 64 hexadecimal characters.
    fn from_str(text: &str) -> Result<Self, Error> {
        let text = text.trim();
        let mut bytes = [0u8; 32];
        if text.len() != 64 {
            return Err(Error::InvalidId);
        }
        HEXLOWER_PERMISSIVE
            .decode_mut(text.as_bytes(), &mut bytes)
            .map_err(|_| Error::InvalidId)?;
        Ok(Self(bytes))
    }
}

/// A one-time pairing secret: whoever presents it may pair, until it expires or its uses run
/// out.
///
/// The store keeps only the [`id`](Invitation::id), never the secret: the caller hands the
/// secret to the joiner (a link or QR code, with the inviter's id). `Debug` does not show it.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Invitation {
    /// The secret, 32 random bytes.
    pub secret: [u8; 32],
    /// When it stops being redeemable.
    pub expires: SystemTime,
    /// Redemptions left: as made by [`TrustStore::invite`], or after this one by
    /// [`TrustStore::redeem`].
    pub uses: u32,
    /// The inviter's note on whom it is for, one line of at most [`MAX_LABEL`] bytes.
    pub label: String,
}

impl Invitation {
    /// An invitation as a [`PairingStore`](crate::pair::PairingStore) of another crate answers
    /// [`redeem`](crate::pair::PairingStore::redeem): the `secret` that was presented, when it
    /// `expires`, the `uses_left` after this redemption (zero for the last) and its `label`.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidOptions`] when `label` is not one line of at most [`MAX_LABEL`] bytes
    /// without surrounding spaces, as [`TrustStore::invite`] requires.
    pub fn redeemed(
        secret: [u8; 32],
        expires: SystemTime,
        uses_left: u32,
        label: &str,
    ) -> Result<Self, Error> {
        if !valid_label(label) {
            return Err(Error::InvalidOptions);
        }
        Ok(Self {
            secret,
            expires,
            uses: uses_left,
            label: label.to_owned(),
        })
    }

    /// The invitation's id.
    pub fn id(&self) -> InvitationId {
        InvitationId::of(&self.secret)
    }
}

impl Drop for Invitation {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.secret);
    }
}

impl fmt::Debug for Invitation {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Invitation")
            .field("id", &self.id())
            .field("expires", &self.expires)
            .field("uses", &self.uses)
            .field("label", &self.label)
            .finish_non_exhaustive()
    }
}

fn valid_label(label: &str) -> bool {
    label.len() <= MAX_LABEL && label.trim() == label && !label.chars().any(char::is_control)
}

/// An open invitation, as listed: everything but the secret.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct InvitationEntry {
    /// Its id.
    pub id: InvitationId,
    /// When it stops being redeemable.
    pub expires: SystemTime,
    /// Redemptions left.
    pub uses: u32,
    /// The inviter's note.
    pub label: String,
}

/// A pending successor: `new` was announced by the peer accepted as `old`, and is accepted once
/// the peer proves it (or the caller promotes it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Successor {
    /// The accepted key that announced it.
    pub old: PeerId,
    /// The announced key.
    pub new: PeerId,
    /// When its holder proved it in a handshake ([`TrustStore::prove_successor`]), if yet.
    pub proven: Option<SystemTime>,
}

/// An accepted key with a retirement time: it is refused from `retires` on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Retiring {
    /// The retiring key.
    pub id: PeerId,
    /// The key that replaced it, when it was replaced by rotation.
    pub successor: Option<PeerId>,
    /// When it stops being accepted.
    pub retires: SystemTime,
}

/// A change of a peer's key, for the caller to report as it chooses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum RotationEvent {
    /// The peer accepted as `old` announced `new` as its successor.
    Announced {
        /// The announcing key.
        old: PeerId,
        /// The announced key.
        new: PeerId,
    },
    /// `new` was promoted: it is accepted, and `old` retires at `retires`.
    Promoted {
        /// The replaced key.
        old: PeerId,
        /// The key now accepted.
        new: PeerId,
        /// When `old` stops being accepted.
        retires: SystemTime,
    },
}

/// Trust kept in a [`Storage`] of the application's: peers an operator accepted, peers that were
/// turned away and wait to be accepted (pairing), open invitations, and announced successor keys.
///
/// The store keeps the rules and the storage keeps the records. Every answer reads the storage, so
/// a peer another process sharing it accepted or removed is accepted or refused from then on. A
/// record that does not parse, or whose key does not hash to its name, is not trusted, whatever
/// storage it came from, and a storage that fails accepts nobody.
///
/// ```
/// use coqui_peer::TrustStore;
/// use coqui_peer::storage::Memory;
///
/// let store = TrustStore::open(Memory::default());
/// assert!(store.accepted()?.is_empty());
/// # Ok::<(), coqui_peer::Error>(())
/// ```
///
/// # Pairing
///
/// 1. A server turns away a peer it does not trust, **after the peer proved it holds the
///    key it presented**, and records its key with [`record_waiting`](TrustStore::record_waiting).
/// 2. The operator lists [`waiting`](TrustStore::waiting) and either
///    [`accept`](TrustStore::accept)s an entry by id or [`remove`](TrustStore::remove)s it.
/// 3. The next handshake finds the peer [`is_accepted`](TrustStore::is_accepted).
///
/// **Every method must meet this contract:** nothing is recorded as waiting until the peer
/// has shown, inside the handshake, that it holds the private key of the public key it
/// presents (a signature over the handshake transcript, a key exchange that only the key's
/// holder can complete, ...). Presenting a key proves nothing: anyone can copy a public
/// certificate, and a store that records unproven keys lets a stranger fill the queue with
/// somebody else's identity, or put a real peer's id in front of the operator under a source
/// address that is not theirs. A handshake that fails to prove the key records nothing.
///
/// An [`invitation`](TrustStore::invite) lets a joiner pair without waiting: it presents the
/// secret over a channel that proves its key, and the inviter [`redeem`](TrustStore::redeem)s
/// it and accepts the key.
///
/// # Rotation
///
/// A peer accepted as key A announces its successor B over a session A authenticated
/// ([`announce_successor`](TrustStore::announce_successor)). The first time the peer proves B
/// in a handshake, the method [`promote_successor`](TrustStore::promote_successor)s it, unless
/// [`RotationOptions::require_approval`] leaves that to the caller; A is then accepted until
/// [`RotationOptions::retire_after`] has passed, and refused from then on. Each step is queued as a
/// [`RotationEvent`].
///
/// Until that time A and B are one peer: [`remove`](TrustStore::remove) of either takes both, so
/// that a peer cannot stay by rotating. [`retire_now`](TrustStore::retire_now) cuts A off early
/// and keeps B.
///
/// # Key material and methods
///
/// The store keeps the bytes a method hands it as a [`KeyMaterial`] and never interprets
/// them: a PEM certificate for `tls`, another method's own key for it. Each record states the
/// method name, so a store can hold the keys of several methods side by side, and a method
/// reads only the entries that name it. The id of an entry is the SHA-256 of its bytes; the
/// store checks that when it reads a record.
///
/// # Record format (version 1)
///
/// The records, by name; in a `storage::Folder` each is a file:
///
/// ```text
/// accepted/<64 lowercase hex>.pem     one PEM block; the name is the peer's id
/// waiting/<64 lowercase hex>.pem      the same, for a peer that proved its key and was refused
/// successors/<64 lowercase hex>.pem   an announced successor key, named by its id
/// invitations/<64 lowercase hex>.inv  an open invitation, named by the SHA-256 of its secret
/// invitations/<64 lowercase hex>.revoked  empty: the invitation was revoked
/// ```
///
/// Before the PEM block a record may hold header lines (PEM allows explanatory text there):
/// `Method: <name>`; in a waiting record `Source: <ip>:<port>` (IPv6 as `[addr]:port`), the
/// address the handshake came from, and `Since: <unix seconds>`, when it was recorded; in an
/// accepted record `Successor: <64 hex>` (the announced or promoting successor) and
/// `Retires: <unix seconds>`; in a successor record `Predecessor: <64 hex>` and
/// `Proven: <unix seconds>`. An invitation is header lines only: `Expires: <unix
/// seconds>`, `Uses: <count>` and, when not empty, `Label: <text>`; it never holds the
/// secret. A key record without a `Method:` line, or named otherwise, is not read. Accepting moves
/// a record from `waiting/` to `accepted/`, rewritten without the `Source:` and `Since:` lines.
/// `Retires: 0` is a key whose removal could not finish: it is refused, and removing it again
/// follows its `Successor:`. `accepted.lock` is the name whoever changes `accepted/` or
/// `successors/` [locks](Storage::lock), and `waiting.lock` whoever replaces waiting records.
#[derive(Debug, Clone)]
pub struct TrustStore {
    storage: Arc<dyn Storage>,
    waiting: Arc<Mutex<WaitingQueue>>,
    events: Arc<Mutex<VecDeque<RotationEvent>>>,
    /// Held by whoever changes who is accepted or announced, from the first read that decides to
    /// the last write.
    changes: Arc<Mutex<()>>,
    clock: Clock,
    rotation: RotationOptions,
}

/// The right to change who is accepted or announced, until dropped.
struct Changing<'a> {
    // In this order: the storage's lock is given back before the process's.
    _storage: Option<Box<dyn Send>>,
    _process: MutexGuard<'a, ()>,
}

/// A key [`TrustStore::remove`] takes.
struct Going {
    id: PeerId,
    /// Which of the keys found before it led to it.
    found_from: Option<usize>,
    /// The accepted record, when it names a successor that goes too.
    links: Option<Entry>,
    /// The accepted record cannot be read, so nobody knows whom it names: it stays.
    unread: bool,
    /// Every key that is found from this one is known and gone.
    finished: bool,
}

/// What a key record holds.
struct Entry {
    key: KeyMaterial,
    source: Option<SocketAddr>,
    since: Option<u64>,
    successor: Option<PeerId>,
    retires: Option<u64>,
    predecessor: Option<PeerId>,
    proven: Option<u64>,
}

/// What a [`TrustStore`] is built from, besides the storage and the clock, in the form a
/// file, a form or a peer fills.
///
/// Every key is optional (an absent one is its default) and an unknown key is refused. The
/// storage is not a setting: [`TrustStoreBuilder::storage`] takes it. The type is
/// `Describe`, so a `Partial<TrustStoreSettings>` is filled from text and built, and it is
/// `#[non_exhaustive]`: start from [`Default`] and assign the fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, coqui_builder::Describe)]
#[builder(setters_on = TrustStoreBuilder)]
#[map(deny_unknown_fields)]
#[non_exhaustive]
pub struct TrustStoreSettings {
    /// The waiting queue: its limits, how sources are grouped, and what a full source and a
    /// full queue do.
    #[map(default = TrustStoreSettings::default().waiting)]
    pub waiting: WaitingSettings,
    /// How an accepted peer's key is replaced by its successor.
    #[map(default = TrustStoreSettings::default().rotation)]
    pub rotation: RotationOptions,
}

impl TrustStoreSettings {
    /// Every setting that differs from its default, named by key path (`waiting.limits.total`).
    pub fn non_defaults(&self) -> Vec<coqui_builder::NonDefault> {
        coqui_builder::non_defaults(self)
    }
}

/// What a [`TrustStoreBuilder`] collects: the settings, the storage and the clock.
///
/// The storage is required, the clock is the system clock unless given. Build the store with
/// [`TrustStore::builder`].
#[derive(coqui_builder::Builder, Debug)]
#[builder(build = TrustStore)]
pub struct TrustStoreParts {
    settings: TrustStoreSettings,
    #[builder(input, setter = "shared_storage")]
    storage: Arc<dyn Storage>,
    #[builder(input)]
    clock: Option<Clock>,
}

impl From<TrustStoreParts> for TrustStore {
    /// The store over the storage, which is not read or written until the store is used.
    fn from(parts: TrustStoreParts) -> Self {
        Self {
            storage: parts.storage,
            waiting: Arc::new(Mutex::new(WaitingQueue::from_settings(
                parts.settings.waiting,
            ))),
            events: Arc::default(),
            changes: Arc::default(),
            clock: parts.clock.unwrap_or_default(),
            rotation: parts.settings.rotation,
        }
    }
}

impl TrustStoreBuilder {
    /// The storage the store keeps its records in; required. One that is shared already is given
    /// with `shared_storage`, or as an `Arc`, which is a storage itself.
    pub fn storage(self, storage: impl Storage + 'static) -> Self {
        self.shared_storage(Arc::new(storage) as Arc<dyn Storage>)
    }

    /// The bounds on the waiting queue. Default 16 per source, 1000 in all, 60 seconds.
    pub fn limits(mut self, limits: WaitingLimits) -> Self {
        self.partial_mut()
            .put("waiting.limits", limits)
            .expect("waiting.limits is a key of the settings");
        self
    }

    /// Group IPv6 sources by their first `bits` bits for the per-source limits. Default 64. 128
    /// counts each address alone, which lets the holder of a subnet fill the queue; values above
    /// 128 are 128. IPv4 sources, IPv4-mapped IPv6 ones included, always count per address.
    pub fn ipv6_prefix(mut self, bits: u8) -> Self {
        self.partial_mut()
            .put("waiting.ipv6_prefix", bits)
            .expect("waiting.ipv6_prefix is a key of the settings");
        self
    }

    /// What a newcomer to a full source gets. Default [`WhenFull::Refuse`], so that strangers
    /// sharing a source cannot flush those already waiting.
    pub fn when_full(mut self, when_full: WhenFull) -> Self {
        self.partial_mut()
            .put("waiting.when_full", when_full)
            .expect("waiting.when_full is a key of the settings");
        self
    }

    /// What a newcomer gets once [`total`](WaitingLimits::total) peers are waiting. Default
    /// [`WhenTotalFull::Refuse`].
    pub fn when_total_full(mut self, when_total_full: WhenTotalFull) -> Self {
        self.partial_mut()
            .put("waiting.when_total_full", when_total_full)
            .expect("waiting.when_total_full is a key of the settings");
        self
    }

    /// Record a new peer from one source at most once per `interval`, each record being a synced
    /// write a stranger can cause. Default one second; zero is no limit.
    pub fn record_interval(mut self, interval: Duration) -> Self {
        self.partial_mut()
            .put("waiting.record_interval", interval)
            .expect("waiting.record_interval is a key of the settings");
        self
    }
}

impl TrustStore {
    /// The store over `storage` with every setting at its default:
    /// `TrustStore::builder().storage(storage).build()`. Nothing is read or written until the store
    /// is used, so a storage that cannot be reached is an error of the calls that need it.
    pub fn open(storage: impl Storage + 'static) -> Self {
        Self::from(TrustStoreParts {
            settings: TrustStoreSettings::default(),
            storage: Arc::new(storage),
            clock: None,
        })
    }

    /// This store with a new, empty waiting queue under `settings`, the replacement for the queue it
    /// was built with. Rotation and the clock stay.
    #[must_use]
    pub fn waiting_queue(self, settings: WaitingSettings) -> Self {
        self.reconfigured(|current| current.waiting = settings)
    }

    /// Waits until nobody else, here or in a process sharing the storage, changes who is accepted.
    /// Never held together with the lock on `waiting.lock`.
    fn changing(&self) -> Result<Changing<'_>, Error> {
        let process = self.changing_here();
        Ok(Changing {
            _storage: self.storage.lock(ACCEPTED_LOCK)?,
            _process: process,
        })
    }

    /// [`changing`](Self::changing) between the threads of this process alone.
    fn changing_here(&self) -> MutexGuard<'_, ()> {
        self.changes.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The waiting queue's bounds and what this process recorded.
    fn queue(&self) -> MutexGuard<'_, WaitingQueue> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// This store under its settings changed by `change`, with a new empty waiting queue.
    fn reconfigured(mut self, change: impl FnOnce(&mut TrustStoreSettings)) -> Self {
        let mut settings = self.settings();
        change(&mut settings);
        self.waiting = Arc::new(Mutex::new(WaitingQueue::from_settings(settings.waiting)));
        self.rotation = settings.rotation;
        self
    }

    /// The settings it was built with.
    pub fn settings(&self) -> TrustStoreSettings {
        TrustStoreSettings {
            waiting: self.queue().settings(),
            rotation: self.rotation,
        }
    }

    /// Every setting that differs from its default, named by key path.
    pub fn non_defaults(&self) -> Vec<coqui_builder::NonDefault> {
        self.settings().non_defaults()
    }

    /// The rotation options in force.
    pub fn rotation(&self) -> RotationOptions {
        self.rotation
    }

    /// The clock in force.
    pub fn clock(&self) -> &Clock {
        &self.clock
    }

    /// Peers awaiting operator acceptance, sorted by id, each with the address it connected
    /// from. Every entry proved it holds its key.
    ///
    /// # Errors
    ///
    /// [`Error::Io`] when the storage cannot list them.
    pub fn waiting(&self) -> Result<Vec<WaitingEntry>, Error> {
        Ok(self
            .list(WAITING)?
            .into_iter()
            .map(|id| WaitingEntry {
                id,
                source: self.read(WAITING, &id).and_then(|entry| entry.source),
            })
            .collect())
    }

    /// Accepted ids, sorted; a key past its retirement time is not listed.
    ///
    /// # Errors
    ///
    /// [`Error::Io`] when the storage cannot list them.
    pub fn accepted(&self) -> Result<Vec<PeerId>, Error> {
        Ok(self
            .list(ACCEPTED)?
            .into_iter()
            .filter(|id| self.current(id).is_some())
            .collect())
    }

    /// The key material of an accepted peer, when it is accepted, not retired, and its record is
    /// sound. `None` too when the storage fails.
    pub fn accepted_key(&self, id: &PeerId) -> Option<KeyMaterial> {
        self.current(id).map(|entry| entry.key)
    }

    /// The key material of a waiting peer, when it is waiting and its record is sound.
    pub fn waiting_key(&self, id: &PeerId) -> Option<KeyMaterial> {
        self.read(WAITING, id).map(|entry| entry.key)
    }

    /// Accepts a waiting peer by its id.
    ///
    /// # Errors
    ///
    /// [`Error::NotWaiting`], [`Error::AlreadyAccepted`], [`Error::Material`] when the stored key
    /// does not hash to the name, or [`Error::Io`] when the storage fails.
    pub fn accept(&self, id: &PeerId) -> Result<(), Error> {
        let _changing = self.changing()?;
        if self.is_accepted(id) {
            return Err(Error::AlreadyAccepted);
        }
        let record = self
            .storage
            .read(&key_name(WAITING, id))?
            .ok_or(Error::NotWaiting)?;
        let key = sound(&record, id).ok_or(Error::Material)?.key;
        // Accepted first, so that a failure between the two leaves the peer waiting.
        self.write_current(&key)?;
        let _ = self.storage.take(&key_name(WAITING, id));
        Ok(())
    }

    /// Accepts a key directly, without it having waited.
    ///
    /// # Errors
    ///
    /// [`Error::Material`] when the key is not valid, [`Error::AlreadyAccepted`] when it is
    /// accepted and current, [`Error::Io`] when the storage fails. A key past its retirement time
    /// is accepted again, its record rewritten without `Successor:` and `Retires:`.
    pub fn accept_key(&self, key: &KeyMaterial) -> Result<PeerId, Error> {
        key.check()?;
        let id = key.id();
        let _changing = self.changing()?;
        self.write_current(key)?;
        let _ = self.storage.take(&key_name(WAITING, &id));
        Ok(id)
    }

    /// Removes a peer: `id`, accepted, waiting or a pending successor, and every key linked to it by
    /// a rotation that is still open. Returns the ids that were taken, `id` first when it was there,
    /// and none when there was nothing, so that a host can end the sessions of each.
    ///
    /// The links are followed until there are none left:
    ///
    /// - the pending successor a key announced;
    /// - the promoted successor of a key that is retiring, not yet past its time;
    /// - the predecessor of a promoted successor, while it is still retiring: it would let the peer
    ///   back in until its time.
    ///
    /// Removing a pending successor leaves the key that announced it. A key past its retirement
    /// time is only a record: removing it takes that record alone and never the successor, which
    /// has been a peer of its own since. To cut a retiring key off early and keep the new one, call
    /// [`retire_now`](Self::retire_now).
    ///
    /// **Once it has returned, nothing the peer began before leaves the peer accepted**, under this
    /// key or a successor's: an [`announce_successor`](Self::announce_successor),
    /// [`prove_successor`](Self::prove_successor), [`promote_successor`](Self::promote_successor)
    /// or [`accept`](Self::accept) at the same moment comes before it, and what it wrote is removed,
    /// or after it, and finds nobody. An [`accept_key`](Self::accept_key) that comes after it
    /// accepts the key: that is a new pairing. This always holds within the process, for the clones
    /// of a store, and between processes, or stores opened apart, where the storage can
    /// [lock](Storage::lock). Where it cannot, or its lock fails (the removal then goes on without
    /// it), a change another process is making at that moment can still write the peer back: look
    /// at [`accepted`](Self::accepted), and remove it again.
    ///
    /// # Errors
    ///
    /// [`Error::Io`] when a record cannot be read or removed; the others are removed all the same.
    /// Call it again with the same `id` to finish: what is left is still found from it.
    /// The error does not say which ids went, and the next call returns only what it takes itself: a
    /// host then ends every session whose peer [`is_accepted`](Self::is_accepted) no longer names.
    pub fn remove(&self, id: &PeerId) -> Result<Vec<PeerId>, Error> {
        // Whoever was accepted when the call began is to go, though a rotation may have retired the
        // key by the time the lock is held.
        let began = unix_seconds(self.clock.now());
        let began = self.is_accepted(id).then_some(began);
        let _here = self.changing_here();
        // Removing does not depend on the storage's lock.
        let _shared = self.storage.lock(ACCEPTED_LOCK);

        let mut failed = None;
        let mut going = self.linked(id, began, &mut failed);
        let mut taken = vec![false; going.len()];
        // The farthest first: a key goes after those it leads to, so that whatever stops this, the
        // rest is still found from `id`.
        for at in (0..going.len()).rev() {
            let Going {
                id,
                found_from,
                ref links,
                unread,
                mut finished,
            } = going[at];
            for section in [WAITING, SUCCESSORS, ACCEPTED] {
                let name = key_name(section, &id);
                let gone = match links {
                    _ if section == ACCEPTED && unread => {
                        finished = false;
                        continue;
                    }
                    // Refused from now on, and still naming the key that could not go.
                    Some(entry) if section == ACCEPTED && !finished => {
                        let text =
                            accepted_text(&entry.key, entry.successor.as_ref(), Some(REMOVED));
                        self.replace(&name, &text).map(|()| true)
                    }
                    _ => match self.storage.take(&name) {
                        Ok(record) => Ok(record.is_some()),
                        Err(error) => Err(Error::Io(error)),
                    },
                };
                match gone {
                    Ok(gone) => taken[at] |= gone,
                    Err(error) => {
                        finished = false;
                        failed = failed.or(Some(error));
                    }
                }
            }
            if let Some(from) = found_from {
                going[from].finished &= finished;
            }
        }
        match failed {
            Some(error) => Err(error),
            None => Ok(going
                .iter()
                .zip(taken)
                .filter_map(|(key, taken)| taken.then_some(key.id))
                .collect()),
        }
    }

    /// `id` and every key an open rotation links to it, each after the one it was found from.
    /// `began` is when the removal began, if `id` was accepted then. The first failure is put in
    /// `failed`.
    fn linked(&self, id: &PeerId, began: Option<u64>, failed: &mut Option<Error>) -> Vec<Going> {
        let mut fail = |error: Error| {
            failed.get_or_insert(error);
        };
        let now = unix_seconds(self.clock.now());
        let is_open = |entry: &Entry| {
            entry
                .retires
                .is_none_or(|retires| retires == REMOVED || now < retires)
        };
        // A key that was retired at once while the removal waited still leads to its successor.
        let was_open = |entry: &Entry| {
            began.is_some_and(|began| entry.retires.is_some_and(|retires| began <= retires))
        };
        // The keys that are retiring, by the successor each names.
        let mut retiring = Vec::new();
        // A record that cannot be read may be one of them.
        let mut all_read = true;
        match self.list(ACCEPTED) {
            Ok(ids) => {
                for old in ids {
                    match self.load(ACCEPTED, &old) {
                        Ok(Some(entry)) if entry.retires.is_some() && is_open(&entry) => {
                            retiring.extend(entry.successor.map(|successor| (successor, old)));
                        }
                        Ok(_) => {}
                        Err(error) => {
                            all_read = false;
                            fail(error);
                        }
                    }
                }
            }
            Err(error) => {
                all_read = false;
                fail(error);
            }
        }

        let mut found: Vec<Going> = Vec::new();
        let mut next = vec![(*id, None)];
        while let Some((id, found_from)) = next.pop() {
            // Records may name each other in a loop.
            if found.iter().any(|key| key.id == id) {
                continue;
            }
            let at = Some(found.len());
            let mut key = Going {
                id,
                found_from,
                links: None,
                unread: false,
                finished: all_read,
            };
            match self.load(ACCEPTED, &id) {
                // Past its time it is only a record, linked to nobody.
                Ok(Some(entry)) if !is_open(&entry) && !was_open(&entry) => {
                    found.push(key);
                    continue;
                }
                Ok(Some(entry)) => {
                    if let Some(successor) = entry.successor {
                        // A key that is not retiring names a pending successor, which names it back
                        // unless it was removed since.
                        let named_back = if entry.retires.is_some() {
                            Ok(true)
                        } else {
                            self.load(SUCCESSORS, &successor).map(|pending| {
                                pending.is_some_and(|pending| pending.predecessor == Some(id))
                            })
                        };
                        match named_back {
                            Ok(true) => {
                                next.push((successor, at));
                                key.links = Some(entry);
                            }
                            Ok(false) => {}
                            Err(error) => {
                                key.links = Some(entry);
                                key.finished = false;
                                fail(error);
                            }
                        }
                    }
                }
                Ok(None) => {}
                Err(error) => {
                    key.unread = true;
                    fail(error);
                }
            }
            next.extend(
                retiring
                    .iter()
                    .filter(|(successor, _)| *successor == id)
                    .map(|(_, old)| (*old, at)),
            );
            found.push(key);
        }
        found
    }

    /// Cuts the retiring key `old` off at once, before its retirement time, and keeps the successor
    /// that was promoted in its place. A key that is itself retiring in favour of `old` names that
    /// successor from then on, so that removing the peer still takes it.
    ///
    /// # Errors
    ///
    /// [`Error::NotAccepted`] when `old` is not a key that is retiring: it is not accepted, has no
    /// promoted successor, or is past its time; [`Error::Io`] when the storage fails.
    pub fn retire_now(&self, old: &PeerId) -> Result<(), Error> {
        let _changing = self.changing()?;
        let entry = self
            .load_current(old)?
            .filter(|entry| entry.retires.is_some())
            .ok_or(Error::NotAccepted)?;
        for id in self.list(ACCEPTED)? {
            if let Some(older) = self.load_current(&id)?
                && older.retires.is_some()
                && older.successor == Some(*old)
            {
                self.replace(
                    &key_name(ACCEPTED, &id),
                    &accepted_text(&older.key, entry.successor.as_ref(), older.retires),
                )?;
            }
        }
        self.storage
            .take(&key_name(ACCEPTED, old))?
            .map(drop)
            .ok_or(Error::NotAccepted)
    }

    /// Whether `id` is accepted, not past its retirement time, and its stored key really hashes
    /// to it. `false` when the storage fails.
    pub fn is_accepted(&self, id: &PeerId) -> bool {
        self.current(id).is_some()
    }

    /// Records a turned-away peer's key as waiting. Failures are not reported to the peer.
    ///
    /// **Call this only after the peer proved it holds the key** (see the
    /// [pairing contract](TrustStore#pairing)).
    ///
    /// Bounded: invalid keys are ignored; one source holds at most
    /// [`per_source`](WaitingLimits::per_source) entries, a newcomer being refused
    /// ([`WhenFull`]); it records a new peer at most once per
    /// [`record_interval`](TrustStoreBuilder::record_interval); the same
    /// peer from the same source is recorded at most once per
    /// [`rerecord`](WaitingLimits::rerecord); the store holds at most
    /// [`total`](WaitingLimits::total), a newcomer then being refused or, under
    /// [`WhenTotalFull::ReplaceLargestSource`], taking the place of the oldest entry of the
    /// source with the most. A source is an IPv4 address (IPv4-mapped IPv6 included)
    /// or an IPv6 prefix of [`ipv6_prefix`](TrustStoreBuilder::ipv6_prefix) bits, /64 by
    /// default. The full `source` address is stored with the entry. `None` is the source of
    /// callers that do not know it, which share one bucket.
    ///
    /// Refusing lets strangers from enough sources shut every newcomer out until an operator
    /// clears the list; replacing lets them push out those who wait. Neither is safe from a
    /// holder of very many networks.
    ///
    /// When replacing, entries another process or an earlier run wrote are read from the storage
    /// (the `Source:` line, and the `Since:` line for the age, one without it being new) and count
    /// like this one's; a record that is not a sound entry counts and is never removed. If a record
    /// to be pushed out cannot be removed, the newcomer is not recorded. The count, the removals and
    /// the write are made under the storage's [lock](Storage::lock) on `waiting.lock`, so processes
    /// sharing the storage do not pass the total, where the storage can lock.
    pub fn record_waiting(&self, key: &KeyMaterial, source: Option<SocketAddr>) {
        if key.check().is_err() {
            return;
        }
        let id = key.id();
        if !matches!(self.storage.read(&key_name(WAITING, &id)), Ok(None)) {
            return;
        }
        // Held from the count to the write, so that two records never take one place.
        let mut queue = self.queue();
        let settings = queue.settings();
        let replaces = settings.when_total_full == WhenTotalFull::ReplaceLargestSource;
        let _lock = replaces.then(|| self.storage.lock(WAITING_LOCK));
        let Ok(stored) = self.list(WAITING) else {
            return;
        };
        if stored.binary_search(&id).is_ok() {
            return;
        }
        let clock = Instant::now();
        let now = clock.checked_add(QUEUE_AHEAD).unwrap_or(clock);
        // Another process (an operator's command) may have accepted or removed entries.
        queue.prune(now, |had| stored.binary_search(had).is_ok());
        if replaces && stored.len() >= settings.limits.total {
            self.seed(&mut queue, &stored, now);
        }
        let admission = queue.admit(id, source, stored.len(), now);
        if !admission.record {
            return;
        }
        let mut left = stored.len();
        for old in &admission.evict {
            if self.storage.take(&key_name(WAITING, old)).is_ok() {
                left = left.saturating_sub(1);
            }
        }
        // A record that stayed keeps its place, which the newcomer then does not take.
        if left >= settings.limits.total {
            return;
        }
        let mut text = source.map_or_else(String::new, |s| format!("Source: {s}\n"));
        text.push_str(&format!(
            "Since: {}\nMethod: {}\n",
            unix_seconds(self.clock.now()),
            key.method
        ));
        text.push_str(&pem::encode(&key.label, &key.bytes));
        let _ = self.create(&key_name(WAITING, &id), &text);
    }

    /// Tells `queue` of the waiting records among `stored` it does not know.
    fn seed(&self, queue: &mut WaitingQueue, stored: &[PeerId], now: Instant) {
        let known = queue.stored_ids();
        let clock = unix_seconds(self.clock.now());
        for id in stored.iter().filter(|id| !known.contains(id)) {
            let Some(entry) = self.read(WAITING, id) else {
                continue;
            };
            let age = entry.since.map_or(0, |since| clock.saturating_sub(since));
            let at = now.checked_sub(Duration::from_secs(age)).unwrap_or(now);
            queue.seed(*id, entry.source, at);
        }
    }

    /// Makes an invitation with a secret from `random` and records it (without the secret).
    ///
    /// # Errors
    ///
    /// [`Error::InvalidOptions`] when `label` is not one line of at most [`MAX_LABEL`]
    /// bytes without surrounding spaces, `uses` is 0 or `valid_for` is zero;
    /// [`Error::Random`] when `random` fails; [`Error::Io`] when the storage cannot write it, or
    /// holds one with this secret.
    pub fn invite(
        &self,
        random: &Random,
        options: InvitationOptions,
        label: &str,
    ) -> Result<Invitation, Error> {
        if !valid_label(label) || options.uses == 0 || options.valid_for.is_zero() {
            return Err(Error::InvalidOptions);
        }
        let mut secret = [0u8; 32];
        random.fill(&mut secret)?;
        let expires = from_unix_seconds(
            unix_seconds(self.clock.now()).saturating_add(options.valid_for.as_secs()),
        );
        let invitation = Invitation {
            secret,
            expires,
            uses: options.uses,
            label: label.to_owned(),
        };
        let written = self.create(
            &invitation_name(&invitation.id()),
            &invitation_text(expires, options.uses, label),
        )?;
        if !written {
            return Err(Error::Io(io::ErrorKind::AlreadyExists.into()));
        }
        Ok(invitation)
    }

    /// Redeems an invitation by its secret, using one of its uses: the invitation with the uses
    /// left after this one. The last use removes it.
    ///
    /// Atomic: of concurrent redemptions of a single-use invitation exactly one succeeds. An
    /// expired invitation is removed.
    ///
    /// # Errors
    ///
    /// [`Error::NotInvited`] when no open invitation has this secret, [`Error::Expired`] when
    /// it expired, [`Error::Io`] when the storage fails; the invitation may be gone then.
    pub fn redeem(&self, secret: &[u8; 32]) -> Result<Invitation, Error> {
        let id = InvitationId::of(secret);
        let name = invitation_name(&id);
        // Taking the record is the claim: what is read is what was taken, and only one redeemer
        // gets it.
        let record = self.storage.take(&name)?.ok_or(Error::NotInvited)?;
        let (expires, uses, label) = parse_invitation(&record).ok_or(Error::NotInvited)?;
        if self.is_revoked(&id)? {
            return Err(Error::NotInvited);
        }
        if self.clock.now() >= from_unix_seconds(expires) {
            return Err(Error::Expired);
        }
        let left = uses - 1;
        if left > 0 {
            // Losing the remaining uses on a write failure fails closed.
            let _ = self.create(
                &name,
                &invitation_text(from_unix_seconds(expires), left, &label),
            );
            // A revocation that came while the record was claimed wins: either it sees this
            // record and removes it, or this sees its mark and does. Not knowing is as revoked.
            let revoked = self.is_revoked(&id);
            if !matches!(revoked, Ok(false)) {
                let _ = self.storage.take(&name);
                return Err(revoked.err().unwrap_or(Error::NotInvited));
            }
        }
        Ok(Invitation {
            secret: *secret,
            expires: from_unix_seconds(expires),
            uses: left,
            label,
        })
    }

    /// The open invitations, sorted by id, expired ones included until redeemed or revoked.
    ///
    /// # Errors
    ///
    /// [`Error::Io`] when the storage cannot list them.
    pub fn invitations(&self) -> Result<Vec<InvitationEntry>, Error> {
        let mut found = Vec::new();
        for name in self.storage.list(INVITATIONS)? {
            let Some(id) = name
                .strip_suffix(".inv")
                .filter(|stem| is_hex_name(stem))
                .and_then(|stem| stem.parse::<InvitationId>().ok())
            else {
                continue;
            };
            if let Some((expires, uses, label)) = self
                .storage
                .read(&invitation_name(&id))
                .ok()
                .flatten()
                .as_deref()
                .and_then(|record| parse_invitation(record))
            {
                found.push(InvitationEntry {
                    id,
                    expires: from_unix_seconds(expires),
                    uses,
                    label,
                });
            }
        }
        found.sort_by_key(|entry| entry.id);
        Ok(found)
    }

    /// Revokes an invitation; `true` when it was open. A redemption in flight when it is
    /// revoked fails, and its remaining uses are not restored: a `<64 hex>.revoked` record
    /// marks the revocation before the invitation goes.
    ///
    /// # Errors
    ///
    /// [`Error::Io`] when the revocation cannot be recorded or the invitation removed.
    pub fn revoke_invitation(&self, id: &InvitationId) -> Result<bool, Error> {
        self.create(&revoked_name(id), "")?;
        Ok(self.storage.take(&invitation_name(id))?.is_some())
    }

    fn is_revoked(&self, id: &InvitationId) -> Result<bool, Error> {
        Ok(self.storage.read(&revoked_name(id))?.is_some())
    }

    /// Records `new` as the pending successor of the accepted key `old`, replacing a successor
    /// `old` announced before. Call it only with a key the holder of `old` sent over a session
    /// `old` authenticated.
    ///
    /// # Errors
    ///
    /// [`Error::NotAccepted`] when `old` is not accepted or is already retiring;
    /// [`Error::AlreadyAccepted`] when `new` is accepted; [`Error::SuccessorTaken`] when `new` is
    /// the pending successor of another key that is still accepted; [`Error::Material`] when `new` is not
    /// valid or is `old`; [`Error::Io`] when the storage fails.
    pub fn announce_successor(&self, old: &PeerId, new: &KeyMaterial) -> Result<(), Error> {
        new.check()?;
        let new_id = new.id();
        if new_id == *old {
            return Err(Error::Material);
        }
        let _changing = self.changing()?;
        let entry = self
            .load_current(old)?
            .filter(|entry| entry.retires.is_none())
            .ok_or(Error::NotAccepted)?;
        if self.exists(ACCEPTED, &new_id)? {
            return Err(Error::AlreadyAccepted);
        }
        // Another accepted key that announced `new` keeps it: overwriting would let a peer that
        // learned someone else's successor claim it, and promoting it would retire the wrong key.
        if self
            .load_pending(&new_id)?
            .is_some_and(|(predecessor, _)| predecessor != *old)
        {
            return Err(Error::SuccessorTaken);
        }
        if let Some(previous) = entry.successor
            && previous != new_id
            && self
                .read(SUCCESSORS, &previous)
                .is_some_and(|pending| pending.predecessor == Some(*old))
        {
            let _ = self.storage.take(&key_name(SUCCESSORS, &previous));
        }
        self.replace(
            &key_name(SUCCESSORS, &new_id),
            &successor_text(old, None, new),
        )?;
        self.replace_accepted(old, &accepted_text(&entry.key, Some(&new_id), None))?
            .ok_or(Error::NotAccepted)?;
        self.push_event(RotationEvent::Announced {
            old: *old,
            new: new_id,
        });
        Ok(())
    }

    /// The key of `new` when it is the pending successor of a key that is still accepted, not
    /// retiring, and names it.
    pub fn successor_key(&self, new: &PeerId) -> Option<KeyMaterial> {
        let (_, pending) = self.load_pending(new).ok()??;
        Some(pending.key)
    }

    /// The pending successor `new` and the key that announced it, which is still accepted, is not
    /// retiring and names it.
    fn load_pending(&self, new: &PeerId) -> Result<Option<(PeerId, Entry)>, Error> {
        let Some(pending) = self.load(SUCCESSORS, new)? else {
            return Ok(None);
        };
        let Some(old) = pending.predecessor else {
            return Ok(None);
        };
        Ok(self
            .load_current(&old)?
            .filter(|entry| entry.retires.is_none() && entry.successor == Some(*new))
            .map(|_| (old, pending)))
    }

    /// Records that the holder of the pending successor `new` proved it in a handshake (a
    /// `Proven:` line with the time). A method calls it after the handshake signature verifies,
    /// whether or not it then promotes. The first proof's time is kept.
    ///
    /// # Errors
    ///
    /// [`Error::NoSuccessor`] when `new` is not the pending successor of an accepted key;
    /// [`Error::Io`] when the storage fails.
    pub fn prove_successor(&self, new: &PeerId) -> Result<(), Error> {
        let _changing = self.changing()?;
        let (old, pending) = self.load_pending(new)?.ok_or(Error::NoSuccessor)?;
        if pending.proven.is_some() {
            return Ok(());
        }
        let proven = unix_seconds(self.clock.now());
        self.replace(
            &key_name(SUCCESSORS, new),
            &successor_text(&old, Some(proven), &pending.key),
        )
    }

    /// Accepts the pending successor `new` and gives its predecessor a retirement time
    /// ([`RotationOptions::retire_after`] from now). Returns the predecessor's id. A method calls
    /// it once the peer proved `new`, unless [`RotationOptions::require_approval`] is set; the
    /// caller calls it to approve.
    ///
    /// # Errors
    ///
    /// [`Error::NoSuccessor`] when `new` is not the pending successor of an accepted key;
    /// [`Error::NotProven`] when nobody proved it and [`RotationOptions::allow_unproven`] is not
    /// set; [`Error::Io`] when the storage fails.
    pub fn promote_successor(&self, new: &PeerId) -> Result<PeerId, Error> {
        let _changing = self.changing()?;
        let (old, pending) = self.load_pending(new)?.ok_or(Error::NoSuccessor)?;
        if !self.rotation.allow_unproven && pending.proven.is_none() {
            return Err(Error::NotProven);
        }
        let old_entry = self.load_current(&old)?.ok_or(Error::NoSuccessor)?;
        match self.write_accepted(&pending.key) {
            Ok(()) | Err(Error::AlreadyAccepted) => {}
            Err(error) => return Err(error),
        }
        let retires =
            unix_seconds(self.clock.now()).saturating_add(self.rotation.retire_after.as_secs());
        self.replace_accepted(
            &old,
            &accepted_text(&old_entry.key, Some(new), Some(retires)),
        )?
        .ok_or(Error::NoSuccessor)?;
        let _ = self.storage.take(&key_name(SUCCESSORS, new));
        self.push_event(RotationEvent::Promoted {
            old,
            new: *new,
            retires: from_unix_seconds(retires),
        });
        Ok(old)
    }

    /// The pending successors, sorted by the new key's id.
    ///
    /// # Errors
    ///
    /// [`Error::Io`] when the storage cannot list them.
    pub fn successors(&self) -> Result<Vec<Successor>, Error> {
        Ok(self
            .list(SUCCESSORS)?
            .into_iter()
            .filter_map(|new| {
                let (old, pending) = self.load_pending(&new).ok()??;
                Some(Successor {
                    old,
                    new,
                    proven: pending.proven.map(from_unix_seconds),
                })
            })
            .collect())
    }

    /// Accepted keys with a retirement time, sorted by id, those already retired included.
    ///
    /// # Errors
    ///
    /// [`Error::Io`] when the storage cannot list them.
    pub fn retiring(&self) -> Result<Vec<Retiring>, Error> {
        Ok(self
            .list(ACCEPTED)?
            .into_iter()
            .filter_map(|id| {
                let entry = self.read(ACCEPTED, &id)?;
                Some(Retiring {
                    id,
                    successor: entry.successor,
                    retires: from_unix_seconds(entry.retires?),
                })
            })
            .collect())
    }

    /// The rotation events since the last call, oldest first. Only events of this process are
    /// kept, at most 1024; the stored state is in [`successors`](TrustStore::successors) and
    /// [`retiring`](TrustStore::retiring).
    pub fn take_rotation_events(&self) -> Vec<RotationEvent> {
        self.events
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .drain(..)
            .collect()
    }

    fn push_event(&self, event: RotationEvent) {
        let mut events = self.events.lock().unwrap_or_else(PoisonError::into_inner);
        if events.len() >= MAX_EVENTS {
            events.pop_front();
        }
        events.push_back(event);
    }

    /// Writes `key` as accepted and current: new, or over a retired record or one that is not sound.
    fn write_current(&self, key: &KeyMaterial) -> Result<(), Error> {
        let name = key_name(ACCEPTED, &key.id());
        // One read decides: of two acceptances at once, the one that creates the record wins, and
        // the other never writes over it.
        let Some(record) = self.storage.read(&name)? else {
            return self.write_accepted(key);
        };
        if sound(&record, &key.id()).is_some_and(|entry| self.is_current(&entry)) {
            return Err(Error::AlreadyAccepted);
        }
        self.replace(&name, &accepted_text(key, None, None))
    }

    fn write_accepted(&self, key: &KeyMaterial) -> Result<(), Error> {
        if self.create(
            &key_name(ACCEPTED, &key.id()),
            &accepted_text(key, None, None),
        )? {
            Ok(())
        } else {
            Err(Error::AlreadyAccepted)
        }
    }

    /// Writes `text` over the accepted record of `id`; `None`, writing nothing, when there is none.
    fn replace_accepted(&self, id: &PeerId, text: &str) -> Result<Option<()>, Error> {
        if !self.exists(ACCEPTED, id)? {
            return Ok(None);
        }
        self.replace(&key_name(ACCEPTED, id), text).map(Some)
    }

    /// The accepted entry for `id` when it is sound and not past its retirement time.
    fn load_current(&self, id: &PeerId) -> Result<Option<Entry>, Error> {
        Ok(self
            .load(ACCEPTED, id)?
            .filter(|entry| self.is_current(entry)))
    }

    /// Whether an accepted entry is not past its retirement time.
    fn is_current(&self, entry: &Entry) -> bool {
        entry
            .retires
            .is_none_or(|retires| self.clock.now() < from_unix_seconds(retires))
    }

    /// [`load_current`](Self::load_current), a storage that fails having none.
    fn current(&self, id: &PeerId) -> Option<Entry> {
        self.load_current(id).ok().flatten()
    }

    /// The [`sound`] entry for `id` in `section`.
    fn load(&self, section: &str, id: &PeerId) -> Result<Option<Entry>, Error> {
        Ok(self
            .storage
            .read(&key_name(section, id))?
            .and_then(|record| sound(&record, id)))
    }

    /// [`load`](Self::load), a storage that fails having none.
    fn read(&self, section: &str, id: &PeerId) -> Option<Entry> {
        self.load(section, id).ok().flatten()
    }

    /// Whether there is a record for `id` in `section`, sound or not.
    fn exists(&self, section: &str, id: &PeerId) -> Result<bool, Error> {
        Ok(self.storage.read(&key_name(section, id))?.is_some())
    }

    fn list(&self, section: &str) -> Result<Vec<PeerId>, Error> {
        let mut ids: Vec<PeerId> = self
            .storage
            .list(section)?
            .iter()
            .filter_map(|name| name.strip_suffix(".pem"))
            .filter(|stem| is_hex_name(stem))
            .filter_map(|stem| stem.parse().ok())
            .collect();
        ids.sort();
        ids.dedup();
        Ok(ids)
    }

    /// Writes a new record; `false` when one is there.
    fn create(&self, name: &str, text: &str) -> Result<bool, Error> {
        Ok(self
            .storage
            .create(name, text.as_bytes(), Access::Default)?)
    }

    fn replace(&self, name: &str, text: &str) -> Result<(), Error> {
        Ok(self
            .storage
            .replace(name, text.as_bytes(), Access::Default)?)
    }
}

/// The entry a record for `id` holds, when it parses and its key hashes to `id`.
fn sound(record: &[u8], id: &PeerId) -> Option<Entry> {
    parse(record).filter(|entry| entry.key.id() == *id)
}

/// The name of the record of the key `id` in `section`.
fn key_name(section: &str, id: &PeerId) -> String {
    format!("{section}/{}.pem", id.hex())
}

fn invitation_name(id: &InvitationId) -> String {
    format!("{INVITATIONS}/{}.inv", id.hex())
}

/// The record that marks an invitation as revoked.
fn revoked_name(id: &InvitationId) -> String {
    format!("{INVITATIONS}/{}.revoked", id.hex())
}

/// Whether `stem` is a record name this store writes: 64 lowercase hexadecimal characters.
fn is_hex_name(stem: &str) -> bool {
    stem.len() == 64 && HEXLOWER.decode_mut(stem.as_bytes(), &mut [0u8; 32]).is_ok()
}

/// The source an address counts against: IPv4 as it is, IPv4-mapped IPv6 as the IPv4 address,
/// other IPv6 cut to its first `prefix` bits.
pub(crate) fn source_key(address: IpAddr, prefix: u8) -> IpAddr {
    match address {
        IpAddr::V4(_) => address,
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => {
                let mask = u128::MAX
                    .checked_shl(128 - u32::from(prefix.min(128)))
                    .unwrap_or(0);
                IpAddr::V6(Ipv6Addr::from(u128::from(v6) & mask))
            }
        },
    }
}

/// An accepted record: `Method:`, then `Successor:` and `Retires:` when set, then the PEM block.
fn accepted_text(key: &KeyMaterial, successor: Option<&PeerId>, retires: Option<u64>) -> String {
    let mut text = format!("Method: {}\n", key.method);
    if let Some(successor) = successor {
        text.push_str(&format!("Successor: {}\n", successor.hex()));
    }
    if let Some(retires) = retires {
        text.push_str(&format!("Retires: {retires}\n"));
    }
    text.push_str(&pem::encode(&key.label, &key.bytes));
    text
}

/// A successor record: `Predecessor:`, `Method:` and, once proven, `Proven:`, then the PEM block.
fn successor_text(old: &PeerId, proven: Option<u64>, key: &KeyMaterial) -> String {
    let mut text = format!("Predecessor: {}\nMethod: {}\n", old.hex(), key.method);
    if let Some(proven) = proven {
        text.push_str(&format!("Proven: {proven}\n"));
    }
    text.push_str(&pem::encode(&key.label, &key.bytes));
    text
}

fn invitation_text(expires: SystemTime, uses: u32, label: &str) -> String {
    let mut text = format!("Expires: {}\nUses: {uses}\n", unix_seconds(expires));
    if !label.is_empty() {
        text.push_str(&format!("Label: {label}\n"));
    }
    text
}

/// `(expires, uses, label)` of an invitation record; `None` unless `Expires:` and a positive
/// `Uses:` are present.
fn parse_invitation(record: &[u8]) -> Option<(u64, u32, String)> {
    let text = core::str::from_utf8(record).ok()?;
    let (mut expires, mut uses, mut label) = (None, None, String::new());
    for line in text.lines() {
        if let Some(value) = line.strip_prefix("Expires: ") {
            expires = value.trim().parse().ok();
        } else if let Some(value) = line.strip_prefix("Uses: ") {
            uses = value.trim().parse::<u32>().ok().filter(|uses| *uses > 0);
        } else if let Some(value) = line.strip_prefix("Label: ") {
            value.trim().clone_into(&mut label);
        }
    }
    Some((expires?, uses?, label))
}

/// Reads a key record: header lines, then one PEM block.
fn parse(record: &[u8]) -> Option<Entry> {
    let text = core::str::from_utf8(record).ok()?;
    let pem::Block {
        headers,
        label,
        bytes,
        ..
    } = pem::decode(text)?;
    let mut method = None;
    let (mut source, mut since) = (None, None);
    let (mut successor, mut retires) = (None, None);
    let (mut predecessor, mut proven) = (None, None);
    for line in headers {
        if let Some(value) = line.strip_prefix("Method: ") {
            method = Some(value.trim());
        } else if let Some(value) = line.strip_prefix("Source: ") {
            source = value.trim().parse().ok();
        } else if let Some(value) = line.strip_prefix("Since: ") {
            since = value.trim().parse().ok();
        } else if let Some(value) = line.strip_prefix("Successor: ") {
            successor = Some(value.trim().parse().ok()?);
        } else if let Some(value) = line.strip_prefix("Retires: ") {
            retires = Some(value.trim().parse().ok()?);
        } else if let Some(value) = line.strip_prefix("Predecessor: ") {
            predecessor = Some(value.trim().parse().ok()?);
        } else if let Some(value) = line.strip_prefix("Proven: ") {
            proven = Some(value.trim().parse().ok()?);
        }
    }
    Some(Entry {
        key: KeyMaterial::new(method?, label, bytes).ok()?,
        source,
        since,
        successor,
        retires,
        predecessor,
        proven,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::TryLockError;

    use zeroize::Zeroizing;

    use super::*;
    use crate::storage::Memory;

    /// A `Memory` that cannot lock, and notes who asks about a key while nobody holds the store's
    /// own lock.
    #[derive(Default)]
    struct Unlocked {
        memory: Memory,
        changes: Mutex<Option<Arc<Mutex<()>>>>,
        loose: Mutex<Vec<String>>,
    }

    impl Unlocked {
        fn note(&self, operation: &str, name: &str) {
            let free = self
                .changes
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|changes| {
                    !matches!(changes.try_lock(), Err(TryLockError::WouldBlock))
                });
            if free && !name.starts_with(INVITATIONS) {
                self.loose.lock().unwrap().push(operation.to_owned());
            }
        }
    }

    impl Storage for Unlocked {
        fn read(&self, name: &str) -> io::Result<Option<Zeroizing<Vec<u8>>>> {
            self.note("read", name);
            self.memory.read(name)
        }
        fn create(&self, name: &str, contents: &[u8], access: Access) -> io::Result<bool> {
            self.note("create", name);
            self.memory.create(name, contents, access)
        }
        fn replace(&self, name: &str, contents: &[u8], access: Access) -> io::Result<()> {
            self.note("replace", name);
            self.memory.replace(name, contents, access)
        }
        fn take(&self, name: &str) -> io::Result<Option<Zeroizing<Vec<u8>>>> {
            self.note("take", name);
            self.memory.take(name)
        }
        fn list(&self, section: &str) -> io::Result<Vec<String>> {
            self.note("list", section);
            self.memory.list(section)
        }
    }

    #[test]
    fn every_change_reads_and_writes_under_the_stores_own_lock() {
        let key = |seed: u8| KeyMaterial::new("example", "PUBLIC KEY", vec![seed; 40]).unwrap();
        let storage = Arc::new(Unlocked::default());
        let store = TrustStore::open(Arc::clone(&storage));
        store.record_waiting(&key(1), None);
        *storage.changes.lock().unwrap() = Some(Arc::clone(&store.changes));
        // Clones, and a store given another waiting queue, share the lock.
        let store = store.clone().waiting_queue(WaitingSettings::default());
        let loose = || core::mem::take(&mut *storage.loose.lock().unwrap());

        store.accept(&key(1).id()).unwrap();
        store.accept_key(&key(9)).unwrap();
        store.announce_successor(&key(1).id(), &key(2)).unwrap();
        store.prove_successor(&key(2).id()).unwrap();
        store.promote_successor(&key(2).id()).unwrap();
        store.retire_now(&key(1).id()).unwrap();
        assert!(loose().is_empty());
        // Whether the peer was accepted when the call began.
        store.remove(&key(2).id()).unwrap();
        assert_eq!(loose(), ["read"]);
        assert_eq!(store.accepted().unwrap(), [key(9).id()]);
    }
}
