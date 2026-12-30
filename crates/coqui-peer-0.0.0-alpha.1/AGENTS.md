# `coqui-peer` — API header

Header-file-style reference for the `coqui-peer` crate: every public item with its signature,
contract and gotchas, so the crate can be used without reading its source. It ships inside the
package and is self-contained. Development documentation lives with the source at
<https://github.com/Boriken-Dev/coqui-peer>.

| Feature | Adds | Needed for | Default |
| --- | --- | --- | --- |
| `serde` | `serde`: `Serialize`/`Deserialize` for `PeerId` and `Digest` as their text | text formats the consumer picks | off |
| `tokio` | `tokio` (`io-util`, `time`): module `asynch` | async drivers and frame functions | off |
| `pin` | `spake2`, `hkdf`, `hmac`, `rand_core` (`getrandom`) | PIN pairing (`Pairing::pin`), `Random::os` | off |
| `coqui-transport` | `coqui-transport`: module `transport` | `PeerFrame`, and a `coqui_transport::Channel` as a `MessageTransport` | off |
| `folder` | `storage::Folder`; `rustix` on Android alone | records in files; without it the crate does not touch the file system | off |
| `storage-rules` | no dependency: module `storage::rules` | testing a `Storage` of your own | off |

MSRV Rust 1.89. A default build depends on `coqui-builder` (`derive`), `data-encoding`, `sha1`, `sha2`,
`subtle` and `zeroize`. The settings types below derive `coqui_builder::Describe` in every build: every
key is optional (an absent one is its default), an unknown key is refused, and a `coqui_builder::Partial` of one
is filled from text (toml, json, yaml through coqui-builder's `serde` feature, or its `Env`) and built; a duration
reads as `60`, `30s` or `250ms`, never `[secs, nanos]`, and nothing writes a settings value out. The builders'
setters for the top-level keys are methods of the builder; `coqui_peer::prelude` holds the setters traits
(`TrustStoreSettingsSetters`, ...) for a builder in another crate. Version `0.0.0-alpha.1` is a pre-release; the
API may change in any release before 1.0.

Imports: the crate root holds the ids, the store and its queue, `KeyMaterial`, `Clock`,
`Random`, the `Handshake`/`Method` traits, the blocking drivers and frame functions,
and `Error`. Public modules: `storage`, `pair` (pairing), `asynch` (feature `tokio`), `transport` (feature
`coqui-transport`), `pem` and `prelude`.
A non-default setting is `coqui_builder::NonDefault { setting, value, default }`, from
`coqui_builder::non_defaults(&settings)`; `value` and `default` print as `usize(4)`, `Duration(5s)`,
`Duration(never)`, `unset`.

No `unsafe` code (`#![forbid(unsafe_code)]`). Process-wide state: one counter that keeps
temporary file names unique (feature `folder`). Invitation secrets, records read from a storage, PINs and the PIN exchange's keys are zeroed
when dropped (`zeroize`); a `Channel`'s `Debug` hides its binding. No TLS, no crypto transport;
nothing reads an environment variable, or a file unless the caller gives a `storage::Folder`.
Everything is built in code; `serde` is the only way text formats come in, and the consumer
picks the format.

## Ids (`coqui_peer::{PeerId, Digest}`)

```rust
#[non_exhaustive] pub enum Digest { Sha256, Sha384, Sha512, Sha1, Md5 }
impl Digest { pub const DEFAULT_ALLOWED: [Digest; 4];       // Sha256, Sha384, Sha512, Sha1: what PeerId's FromStr reads
              pub const fn name(self) -> &'static str; pub const fn size(self) -> usize;
              pub fn of(self, data: &[u8]) -> PeerId; }     // FromStr: "sha256", ..., "md5" (a name, not an allowance)
pub struct PeerId;      // Copy, Eq (constant time), Ord, Hash, Display = canonical, FromStr
impl PeerId {
    pub fn of(data: &[u8]) -> PeerId;                // SHA-256 of a public key or certificate encoding
    pub fn parse_allowing(text: &str, allowed: &[Digest]) -> Result<PeerId, Error>;  // FromStr with `allowed` as the digests
    pub fn from_bytes(bytes: [u8; 32]) -> PeerId;    // SHA-256
    pub fn digest(&self) -> Digest;  pub fn as_bytes(&self) -> &[u8];
    pub fn hex(&self) -> String;                     // 64 lowercase hex for sha256
    pub fn canonical(&self) -> String;               // "<alg>:<hex>", also Display
    pub fn to_base32_grouped(&self) -> String;       // sha256 only: 13 groups of 4, '-' separated
}
```

Canonical text is `<alg>:<hash>`: `sha256:<64 lowercase hex>`. `FromStr` accepts `sha256:<hex>`
(also `sha384:`, `sha512:`, `sha1:`), bare hex of 64, 96, 128 or 40 characters, colon-separated
hex pairs (`AA:BB:...`, with or without the prefix), and 52 base32 characters for SHA-256
(groups optional). `FromStr` reads the digests of `Digest::DEFAULT_ALLOWED`; an id made with another, MD5
(name `md5` or 32 hex characters) included, is `Error::DigestNotAllowed(digest)`. `PeerId::parse_allowing(text, allowed)`
reads the digests a caller lists, so `&[Digest::Md5]` reads an MD5 fingerprint another tool printed. Which digests a
method accepts is its own allow-list of `Digest` values. Compare ids through
`==`, not through strings.

## Key material (`coqui_peer::KeyMaterial`)

```rust
pub struct KeyMaterial { pub method: String, pub label: String, pub bytes: Vec<u8> }
impl KeyMaterial {
    pub fn new(method: impl Into<String>, label: impl Into<String>, bytes: impl Into<Vec<u8>>)
        -> Result<KeyMaterial, Error>;     // checks the fields
    pub fn id(&self) -> PeerId;            // SHA-256 of bytes
}
pub const MAX_KEY_BYTES: usize = 65536;
```

`method`: `[a-z0-9-]`, 1 to 32 characters, the `<method>` of `coqui-peer-<method>`. `label`: PEM label,
`[A-Z0-9 ]`, 1 to 64 characters (`CERTIFICATE` for `tls`). `bytes`: 1 to `MAX_KEY_BYTES`.

## Storage (`coqui_peer::storage`)

The application says where identities and trust are kept; this crate keeps the rules.

```rust
pub trait Storage: Send + Sync {
    fn read(&self, name: &str) -> io::Result<Option<Zeroizing<Vec<u8>>>>;                  // None: there is none
    fn create(&self, name: &str, contents: &[u8], access: Access) -> io::Result<bool>;   // false, changing nothing, when one is there
    fn replace(&self, name: &str, contents: &[u8], access: Access) -> io::Result<()>;    // new or over; readers see old or new, whole
    fn take(&self, name: &str) -> io::Result<Option<Zeroizing<Vec<u8>>>>;                  // removes and returns
    fn list(&self, section: &str) -> io::Result<Vec<String>>;                            // names under `section/`, without it, any order
    fn lock(&self, name: &str) -> io::Result<Option<Box<dyn Send>>> { Ok(None) }         // until dropped; None where it cannot
}
impl<S: Storage + ?Sized> Storage for Arc<S>, Box<S>, &S;   impl Debug for dyn Storage;   // shows no contents
#[non_exhaustive] pub enum Access { Default, OwnerOnly }      // Default: Default; OwnerOnly: a secret, which a storage may also encrypt
pub fn check_name(name: &str) -> io::Result<()>;             // InvalidInput
pub struct Memory;     // Default, Clone (shares the records), Debug (their number); zeroes what it drops
pub fn read_or_create<S: Storage + ?Sized, E: From<io::Error>>(storage: &S, name: &str, access: Access,
    make: impl FnOnce() -> Result<Zeroizing<Vec<u8>>, E>) -> Result<Zeroizing<Vec<u8>>, E>;
// feature folder
pub struct Folder;     // Clone, Debug, Eq
impl Folder { pub fn at(directory: impl Into<PathBuf>) -> Folder;                        // creates nothing until a write or a lock
              pub fn of_file(path: impl AsRef<Path>) -> io::Result<(Folder, String)>;    // a key file a user names: its folder and name
              pub fn owner_only(self) -> Folder; }   // secrets alone: writes all OwnerOnly; on Unix refuses to read a file group or others have any access to
// feature storage-rules
pub fn rules::check<S: Storage>(make: impl Fn() -> S);       // panics naming the guarantee that does not hold; `make`: new, empty
```

Your own storage first; then memory; then files:

```rust
struct Records(Pool);                                        // a table (name PRIMARY KEY, contents)
impl Storage for Records { /* SELECT; INSERT .. ON CONFLICT DO NOTHING; upsert; DELETE .. RETURNING; names LIKE 'section/%' */ }
#[test] fn it_keeps_the_rules() { coqui_peer::storage::rules::check(|| Records(empty_database())); }
let store = TrustStore::open(Records(pool));

let store = TrustStore::open(Memory::default());
let store = TrustStore::open(Folder::at(state_dir.join("peers")));
```

- **Names** are `section/name` or `name`; a part is not empty, `.` or `..` and holds no `/`, `\`, `:` or control character.
  A storage refuses any other with `InvalidInput`, by calling `check_name`. Never use two names that differ only in case or in
  a trailing dot or space: a file system may take them for one.
- **Races.** Of concurrent `create`s of a name exactly one returns `true`; of concurrent `take`s exactly one gets the record.
- **Processes.** A storage several processes share holds `create`, `replace` and `take` between processes, not only threads,
  and shows another process's write to the next read: the crate keeps no record in memory, so a cache that shows an old record
  keeps a removed peer accepted. `Memory` is one process's. `rules::check` runs in one process; sharing is yours to test.
- **Errors.** A failure is an error, never `Ok(None)`. After one, a write may have happened and a record being taken may be
  gone, but nobody else got it. The `io::Error` reaches the caller unchanged (kind, text, source), inside `Error::Io` or as
  `read_or_create`'s `E`; `Error`'s own `Display` is one general clause, so show the error inside it.
- `lock` holds back only whoever locks the same name, no read or write; the name is not a record's, and a thread that holds it
  does not ask again. Implement it where processes share the storage: `TrustStore::remove` needs it to hold between them.
- **Synchronous**, because `is_accepted` runs inside a TLS verifier. A host whose database is asynchronous keeps a copy in
  memory and writes changes through, or implements `pair::PairingStore` and answers its verifier itself.
- **`read_or_create`** is how a method crate's `open_or_create` keeps an identity: the record, or what `make` gives once
  written; a caller that loses the race gets the winner's. `make` runs at most once and returns the crate's own error. To read
  without making one, `Storage::read` answers `None`: a method crate keeps such a `read` beside its `open_or_create`.
- **`Folder`**: `section/name` is the file `name` in the directory `section`. A write goes to a temporary file beside it, is
  synced, then takes the name (a hard link for `create`, a rename for `replace`); `take` renames the file away, reads and
  removes it, and the removal decides who got it. `OwnerOnly` is mode `0600` on Unix; on Windows a file inherits its
  directory's ACL. On Unix, where hard links are refused (an Android app's own files, a FAT volume), `create` renames under a lock
  on the directory instead: that holds back other `create`s, not a `replace` of the same name at that instant nor a program that
  makes the file its own way. `lock` locks an empty file of that name, which stays, opening it for reading if writing is denied.
  On a file system without locks, two programs that change the same file at once may lose one change. The names of its temporary files
  (`<name>.<number>.<number>.<number>.tmp`; a crash can leave one) are refused and not listed.

## Trust store (`coqui_peer::TrustStore`)

```rust
pub struct TrustStore;                     // Clone
// Builds the store: storage(impl Storage + 'static) (required; or shared_storage(Arc<dyn Storage>)), clock(Clock), waiting(WaitingSettings),
// rotation(RotationOptions), limits(WaitingLimits), ipv6_prefix(u8), when_full(WhenFull),
// when_total_full(WhenTotalFull), record_interval(Duration) (the last five set `waiting.*`), fill(Partial<TrustStoreSettings>), fill_from(&mut impl Source), build()
// -> Result<TrustStore, Missing> (names `storage`). The last write of a key wins.
// non_defaults() lists the settings, not the storage.
pub struct TrustStoreBuilder;
pub struct TrustStoreParts;                 // Debug; what the builder collects
#[non_exhaustive] pub struct TrustStoreSettings { pub waiting: WaitingSettings, pub rotation: RotationOptions }
#[non_exhaustive] pub struct WaitingLimits { pub per_source: usize, pub total: usize, pub rerecord: Duration }   // Default: 16, 1000, 60 s
#[non_exhaustive] pub struct WaitingEntry { pub id: PeerId, pub source: Option<SocketAddr> }
pub const FORMAT_VERSION: u32 = 1;
impl TrustStore {
    pub fn open(storage: impl Storage + 'static) -> TrustStore;       // reads and writes nothing until it is used
    pub fn builder() -> TrustStoreBuilder;                           // the same, with settings and the clock
    pub fn settings(&self) -> TrustStoreSettings;  pub fn non_defaults(&self) -> Vec<coqui_builder::NonDefault>;
    pub fn rotation(&self) -> RotationOptions;   pub fn clock(&self) -> &Clock;
    pub fn waiting_queue(self, WaitingSettings) -> TrustStore;        // a new, empty waiting queue; rotation and the clock stay
    pub fn waiting(&self) -> Result<Vec<WaitingEntry>, Error>;
    pub fn accepted(&self) -> Result<Vec<PeerId>, Error>;             // retired keys not listed
    pub fn accepted_key(&self, id: &PeerId) -> Option<KeyMaterial>;   // None once retired
    pub fn waiting_key(&self, id: &PeerId) -> Option<KeyMaterial>;
    pub fn accept(&self, id: &PeerId) -> Result<(), Error>;             // waiting -> accepted
    pub fn accept_key(&self, key: &KeyMaterial) -> Result<PeerId, Error>;   // a retired key: current again
    pub fn remove(&self, id: &PeerId) -> Result<Vec<PeerId>, Error>;  // the peer: also the keys an open rotation links to it
    pub fn is_accepted(&self, id: &PeerId) -> bool;                   // false from Retires on
    pub fn record_waiting(&self, key: &KeyMaterial, source: Option<SocketAddr>);
    // invitations
    pub fn invite(&self, random: &Random, options: InvitationOptions, label: &str) -> Result<Invitation, Error>;
    pub fn redeem(&self, secret: &[u8; 32]) -> Result<Invitation, Error>;   // uses one; atomic
    pub fn invitations(&self) -> Result<Vec<InvitationEntry>, Error>;
    pub fn revoke_invitation(&self, id: &InvitationId) -> Result<bool, Error>;
    // rotation
    pub fn announce_successor(&self, old: &PeerId, new: &KeyMaterial) -> Result<(), Error>;
    pub fn successor_key(&self, new: &PeerId) -> Option<KeyMaterial>;
    pub fn prove_successor(&self, new: &PeerId) -> Result<(), Error>;        // records Proven:
    pub fn promote_successor(&self, new: &PeerId) -> Result<PeerId, Error>; // returns old; needs a proof
    pub fn retire_now(&self, old: &PeerId) -> Result<(), Error>;      // a retiring key off at once, its successor stays
    pub fn successors(&self) -> Result<Vec<Successor>, Error>;
    pub fn retiring(&self) -> Result<Vec<Retiring>, Error>;
    pub fn take_rotation_events(&self) -> Vec<RotationEvent>;
}
pub struct InvitationOptions { pub valid_for: Duration, pub uses: u32 }        // Default: 24 h, 1
pub struct Invitation { pub secret: [u8; 32], pub expires: SystemTime, pub uses: u32, pub label: String }
impl Invitation { pub fn id(&self) -> InvitationId; pub fn redeemed(secret: [u8; 32], expires: SystemTime, uses_left: u32, label: &str) -> Result<Invitation, Error>; }   // Debug hides the secret; redeemed is how a PairingStore of another crate builds its redeem answer, label checked as invite does (InvalidOptions)
pub struct InvitationId;   // Copy, Ord, Display/FromStr = 64 hex; InvitationId::of(&secret) = SHA-256
pub struct InvitationEntry { pub id: InvitationId, pub expires: SystemTime, pub uses: u32, pub label: String }
pub const MAX_LABEL: usize = 128;
pub struct RotationOptions { pub retire_after: Duration, pub require_approval: bool, pub allow_unproven: bool }  // 24 h, false, false
pub struct Successor { pub old: PeerId, pub new: PeerId, pub proven: Option<SystemTime> }
pub struct Retiring { pub id: PeerId, pub successor: Option<PeerId>, pub retires: SystemTime }
#[non_exhaustive] pub enum RotationEvent { Announced { old, new }, Promoted { old, new, retires } }
pub struct Clock;    // Clone; Clock::system(), Clock::from_fn(|| SystemTime), now()
pub struct Random;   // Clone; Random::from_fn(|&mut [u8]| -> Result<(), Error>), fill(); feature pin: Random::os()
```

**What it asks of the storage.** Every answer reads the storage, so what another process accepted or removed holds from the
next question on. A record that does not parse, or whose key does not hash to its name, is not trusted. A storage that fails
accepts nobody: `is_accepted` is `false`, the `*_key` readers `None`, `record_waiting` records nothing, and every method that
returns a `Result` gives `Error::Io` (a list skips a record it cannot read).

**Who changes who is accepted, one at a time.** `accept`, `accept_key`, `remove`, `retire_now`, `announce_successor`,
`prove_successor` and `promote_successor` read and write under one lock: a mutex the clones of a store share, then the
storage's lock on `accepted.lock`, never together with `waiting.lock`. `is_accepted`, the `*_key` readers and the lists take
no lock. Where the storage cannot lock (`None`) the mutex still orders the clones of a store, and nothing orders processes, or
stores opened apart. When taking the lock fails, `remove` goes on without it and the others return the error.

**Removing a peer.** Once `remove(id)` has returned, nothing the peer began before leaves it accepted, under this key or a
successor's. It takes `id`, accepted, waiting or pending, and every key linked to it by a rotation that is still open,
following the links until there are none left: the pending successor; the promoted successor of a key that is retiring, not
yet past its time; and the predecessor of a promoted successor while it is still retiring, which would let the peer back in
until its time. It returns the ids it took, `id` first when it was there and none when there was nothing: end the live
sessions of each. Removing a pending successor leaves the key that announced it. A key past its retirement time is only a
record: removing it takes that record alone and never the successor, a peer of its own since. An `accept_key` that comes after
the `remove` accepts the key: that is a new pairing. On `Error::Io` the other records are removed all the same: call it again
with the same `id` to finish, and end every session whose peer `is_accepted` no longer names, since an error does not say
which ids went. Only between processes whose storage cannot lock, or fails to, can a change another process is
making at that moment still write the peer back: remove it again if `accepted()` still lists it. To cut a retiring key off
early and keep the new one, call `retire_now(old)`: `NotAccepted` unless `old` is retiring.

**Key-proof contract (every method must meet it).** `record_waiting` is called only after the
peer proved, inside the handshake, that it holds the private key of the key it presented. A
presented key proves nothing: public keys and certificates are copied freely, and recording
them unproven lets a stranger queue somebody else's identity. A failed proof records nothing.

Pairing: a server turns away an untrusted, key-proven peer and records it; the operator lists
`waiting`, then `accept`s or `remove`s by id; the next handshake finds `is_accepted`.
`record_waiting` is bounded: invalid keys ignored, at most `per_source` entries per source (a
newcomer is refused, unless `WhenFull::ReplaceOldest`, which lets peers sharing a source flush each
other), one new peer per source every `record_interval`, the same peer from the same source at
most every `rerecord`, `total` in all (a newcomer is then refused, unless
`WhenTotalFull::ReplaceLargestSource`). With the defaults a flood can fill a source, so nobody new
is recorded from it until an operator clears it, but cannot remove anyone. A source is an IPv4 address (an IPv4-mapped IPv6 address counts as
its IPv4 address) or an IPv6 prefix of `ipv6_prefix` bits, /64 by default, since one
holder controls every address of a /64; 128 counts each IPv6 address alone. The full address
is still stored with the entry. `None` sources share one bucket. `is_accepted` and the `*_key`
readers check that the stored bytes hash to the id.

**At the total** (`WaitingSettings::when_total_full`). `Refuse`, the default, keeps those waiting:
strangers from enough sources (`total / per_source` of them at least) fill the queue and shut every
newcomer out until an operator clears it. `ReplaceLargestSource` records the newcomer and removes
the oldest entry of the source with the most, the newcomer counted in its own source; among sources
with as many, the entry waiting longest goes. A source that floods so pushes out its own, and a
peer alone at its source is kept while another source holds more. It protects nobody from a holder
of very many networks, who can push out those who wait: once every source holds one, the oldest
goes first. The host chooses which of the two it can live with. Every other refusal comes first
and evicts nobody.

When replacing, `record_waiting` counts entries other processes or earlier runs wrote, reading each record's `Source:` line
and its age from the `Since:` line (one without it counts as new); a `.pem` record that is not a sound entry counts and is
never removed. It holds the storage's lock on `waiting.lock` from the count to the write, so processes sharing the storage do
not pass `total` (where the storage can lock), and does not record the newcomer when a record to be pushed out cannot be
removed.

**The queue without the store.** `WaitingQueue` is `record_waiting`'s bounding with no
storage, for a host that keeps waiting entries elsewhere (a table, a database):

```rust
pub struct WaitingQueue;   // Clone, Debug
// Builds the queue: limits(WaitingLimits), ipv6_prefix(u8; above 128 is 128), when_full(WhenFull),
// when_total_full(WhenTotalFull), record_interval(Duration; zero is no limit), fill(Partial<WaitingSettings>), fill_from(&mut impl Source),
// build() -> Result<WaitingQueue, Missing> (nothing is required, so it is always Ok).
pub struct WaitingQueueBuilder;
pub struct WaitingQueueParts;               // Debug; what the builder collects
#[non_exhaustive] pub struct WaitingSettings { pub limits: WaitingLimits, pub ipv6_prefix: u8, pub when_full: WhenFull,
                                               pub when_total_full: WhenTotalFull,
                                               pub record_interval: Duration }   // Default: limits default, 64, Refuse, Refuse, 1 s
impl WaitingQueue {
    pub fn builder() -> WaitingQueueBuilder;                    // WaitingSettings::default(): 16 per source, /64, Refuse, 1 s
    pub fn new(limits: WaitingLimits) -> WaitingQueue;          // builder().limits(limits).build()
    pub fn settings(&self) -> WaitingSettings;
    pub fn when_full(&self) -> WhenFull;  pub fn when_total_full(&self) -> WhenTotalFull;
    pub fn record_interval(&self) -> Duration;
    pub fn limits(&self) -> WaitingLimits;  pub fn ipv6_prefix(&self) -> u8;
    pub fn admit(&mut self, id: PeerId, source: Option<SocketAddr>, stored: usize, now: Instant) -> Admission;
    pub fn remember(&mut self, id: PeerId, source: Option<SocketAddr>, at: Instant) -> Vec<PeerId>;
    pub fn forget(&mut self, id: &PeerId);
    pub fn prune(&mut self, now: Instant, stored: impl Fn(&PeerId) -> bool);
    pub fn len(&self) -> usize;  pub fn is_empty(&self) -> bool;
}
#[non_exhaustive] pub struct Admission { pub record: bool, pub evict: Vec<PeerId> }
#[non_exhaustive] pub enum WhenFull { Refuse, ReplaceOldest }  // Copy, Default = Refuse; text "refuse", "replace-oldest"
#[non_exhaustive] pub enum WhenTotalFull { Refuse, ReplaceLargestSource }  // Copy, Default = Refuse; text "refuse",
                                                                           // "replace-largest-source"
pub const DEFAULT_RECORD_INTERVAL: Duration;                   // 1 s
```

`admit` decides one peer, `stored` being the host's count of waiting entries; the host skips it
for an id it already stores. Refused, with nothing evicted: the same id from the same source within
`rerecord`; a source that recorded anyone within `record_interval`; a source at `per_source`, unless
`WhenFull::ReplaceOldest`; `stored` at `total` or above under `WhenTotalFull::Refuse`, even for a
source that would replace its own; a `per_source` or `total` of 0. Otherwise `record` is true and
`evict` lists what to remove first: the source's oldest past its share, then, at the total under
`ReplaceLargestSource`, enough of the largest sources' oldest to leave one below `total`.

Only entries the queue knows the host stores are counted toward "the most" and evicted. So before
`admit` a host `forget`s what it accepted or removed, or `prune`s against what it holds, and
`remember`s what it stores that the queue did not admit (after a restart, or written by another
process); when the queue knows too few to make room, the newcomer is refused. A host whose removal
of an `evict` entry fails, or that skipped `forget` and `prune`, may free no place: it records the
newcomer only when, with them gone, it stores fewer than `total`.

`remember` seeds the queue (placed by time; returns the ids past `per_source` for that source,
which are then neither counted nor evicted unless the host removes them), `forget` drops an id the
host accepted or removed. `prune` notes what `stored` says the host no longer holds and forgets it
once its `rerecord` time has passed (within it, the entry still throttles that peer from that
source and holds its place there): for a host whose entries another process may accept or remove,
whose queue otherwise grows with every source it has seen. A peer pushed out for the total is
remembered for `rerecord` too, holding no place. `len` counts the entries remembered. Sources are
bucketed as in the store. The queue keeps what it admitted in memory only;
`TrustStore::record_waiting` prunes it against the `waiting/` records before each decision.

**Invitations.** `invite` draws a 32-byte secret from `random` and writes only its SHA-256
(the `InvitationId`), its expiry, uses and label: the caller hands the secret to the joiner
with the inviter's id, and the store cannot leak it. `redeem` takes the record and reads what it took,
so of concurrent redemptions of a single-use invitation exactly one wins; it writes the uses
left back, when there are any, and returns them. Errors: `NotInvited` (unknown, used up, revoked),
`Expired` (the record is removed), `Io` (the storage failed; the invitation may be gone). `InvalidOptions` only for meaningless values: zero uses or
validity, a label that is not one line of at most `MAX_LABEL` bytes without surrounding
spaces. `valid_for` is counted in whole seconds; longer ones and more uses are the caller's
choice and only widen who may redeem it.

**Rotation.** `announce_successor(old, new)` is for a key the holder of `old` sent over a
session `old` authenticated; `old` must be accepted and not retiring (`NotAccepted`), `new`
not accepted (`AlreadyAccepted`), not `old` (`Material`), and not the pending successor of
another key that is still accepted (`SuccessorTaken`: otherwise a peer that learned someone
else's successor could claim it, and promoting it would retire the wrong key); a later
announcement replaces the pending one. A method calls `prove_successor(new)` once the peer
proves `new` in a handshake (a `Proven:` line; the first proof's time is kept), then
`promote_successor(new)` unless `RotationOptions::require_approval` (then the caller calls it
to approve). `promote_successor` refuses a successor nobody proved (`NotProven`) unless
`allow_unproven`, which lets the old key's holder alone vouch for a key that may not be its
own. Promotion accepts `new` and gives `old` `Retires: now + retire_after`; from then on
`is_accepted(old)`, `accepted_key(old)` and `accepted()` drop it. `retire_after` zero cuts the
old key off at once (connections still on it fail their next handshake); a longer one keeps a
possibly stolen old key usable that much longer. `successor_key(new)` is `Some` only while `old`
is accepted, not retiring and names `new`. `remove` of either key takes both until `old`'s time (above). Events
are returned, not reported: `take_rotation_events` drains this process's queue (at most 1024,
oldest dropped); `successors()` and `retiring()` read the stored state.

## PEM (`coqui_peer::pem`)

The block format of the store's records, for method crates that keep records of their own (an identity).

```rust
#[non_exhaustive] pub struct pem::Block<'a> { pub headers: Vec<&'a str>, pub label: String, pub bytes: Vec<u8> }
pub fn pem::encode(label: &str, bytes: &[u8]) -> String;      // 64-character lines, LF, ends in "\n"
pub fn pem::decode(text: &str) -> Option<pem::Block<'_>>;     // the first block and the lines before it
```

`pem::decode` returns `None` when no block is complete or its body is not base64; header lines are trimmed.

## Handshakes and drivers (`coqui_peer`, `coqui_peer::asynch`)

```rust
pub enum Framing { Stream, Message }               // Copy, Eq, Hash
pub struct Established<S> { pub peer: PeerId, pub key: Option<KeyMaterial>, pub session: S }
pub trait Handshake {
    type Output; type Error: std::error::Error + Send + Sync + 'static;
    fn framing(&self) -> Framing;
    fn receive(&mut self, input: &[u8]) -> Result<(), Self::Error>;   // bytes (Stream) or one message (Message)
    fn transmit(&mut self) -> Result<Option<Vec<u8>>, Self::Error>;   // next thing to send; call until None
    fn is_complete(&self) -> bool;
    fn finish(self) -> Result<Established<Self::Output>, Self::Error>;
}
pub trait Method {
    type Handshake: Handshake;
    fn name(&self) -> &'static str;
    fn initiate(&self) -> Result<Self::Handshake, <Self::Handshake as Handshake>::Error>;
    fn respond(&self, source: Option<SocketAddr>) -> Result<Self::Handshake, <Self::Handshake as Handshake>::Error>;
}
pub trait MessageTransport { fn send(&mut self, &[u8]) -> io::Result<()>; fn recv(&mut self) -> io::Result<Vec<u8>>; }
pub fn drive_stream<H: Handshake, T: Read + Write>(H, &mut T) -> Result<Established<H::Output>, DriveError<H::Error>>;
pub fn drive_messages<H: Handshake, T: MessageTransport>(H, &mut T) -> Result<Established<H::Output>, DriveError<H::Error>>;
pub fn complete_stream<H: Handshake, T: Read + Write>(H, &mut T) -> Result<H, DriveError<H::Error>>;
pub fn complete_messages<H: Handshake, T: MessageTransport>(H, &mut T) -> Result<H, DriveError<H::Error>>;
pub trait ReadTimeout { fn set_read_timeout(&self, Option<Duration>) -> io::Result<()>; }     // TcpStream, &TcpStream
pub trait WriteTimeout { fn set_write_timeout(&self, Option<Duration>) -> io::Result<()>; }   // TcpStream, &TcpStream
pub fn drive_stream_until<H: Handshake, T: Read + Write + ReadTimeout + WriteTimeout>(H, &mut T, deadline: Instant) -> Result<Established<H::Output>, DriveError<H::Error>>;
pub fn complete_stream_until<H: Handshake, T: Read + Write + ReadTimeout + WriteTimeout>(H, &mut T, deadline: Instant) -> Result<H, DriveError<H::Error>>;
pub fn drive_messages_until<H: Handshake, T: MessageTransport + ReadTimeout + WriteTimeout>(H, &mut T, deadline: Instant) -> Result<Established<H::Output>, DriveError<H::Error>>;
pub fn complete_messages_until<H: Handshake, T: MessageTransport + ReadTimeout + WriteTimeout>(H, &mut T, deadline: Instant) -> Result<H, DriveError<H::Error>>;
#[non_exhaustive] pub enum DriveError<E> { Io(io::Error), Handshake(E), TooLong, TimedOut }
pub const MAX_MESSAGE: usize = 1 << 20;
pub fn write_frame<W: Write + ?Sized>(io: &mut W, message: &[u8]) -> io::Result<()>;   // length, message, flush
pub fn read_frame<R: Read + ?Sized>(io: &mut R) -> io::Result<Vec<u8>>;
// feature tokio, module asynch: MessageTransport (async fns), drive_stream, drive_messages,
// complete_stream, complete_messages, their _until forms (no timeout bounds: tokio's timer),
// write_frame, read_frame (AsyncWrite / AsyncRead + Unpin)
```

**Deadlines.** The `_until` forms run the same loops and end at `deadline` (a
`std::time::Instant`) with `DriveError::TimedOut`. The blocking ones set the transport's read
timeout before every read and its write timeout before every write and flush to what is left
(`ReadTimeout`, `WriteTimeout`, both implemented for `TcpStream` and `&TcpStream`, so a socket
shared with a thread that may shut it down is driven through a reference), map a transport
error after the deadline, or a `TimedOut` / `WouldBlock` one, to `TimedOut`, and clear both
timeouts (`None`) before returning. A transport that cannot time out implements the traits as
no-ops and is then bounded only between reads and writes. The async ones wrap the loop in
`tokio::time::timeout_at`, so the runtime needs its timer enabled (tokio panics otherwise).

**Frames.** One format for every length-prefixed message: four big-endian length bytes, then
the message, at most `MAX_MESSAGE`. `write_frame` refuses a longer message with
`InvalidInput` and writes nothing; `read_frame` refuses a longer declared length with
`InvalidData` before reading it, and a stream that ends inside a frame with `UnexpectedEof`.
The reader's buffer grows as bytes arrive, so a declared length costs nothing until it is
sent. The drivers use them for `Framing::Message` over a stream and report a frame above the
limit as `DriveError::TooLong`.

**Over `coqui-transport` (feature `coqui-transport`, module `coqui_peer::transport`).**

```rust
pub struct PeerFrame;   // Clone, Copy, Debug, Default, Eq, Hash; Codec of coqui_transport::frame, Decoder = LengthDecoder
impl PeerFrame { pub const fn prefix() -> LengthPrefix; }   // LengthPrefix::u32_be(): empty messages allowed
pub struct ChannelTransport<C: Channel>;    // Debug
impl<C: Channel> ChannelTransport<C> { pub const fn new(C) -> Self; pub const fn channel(&self) -> &C; pub fn into_inner(self) -> C; }
impl<C: Channel> MessageTransport for ChannelTransport<C>;   // also for C = Box<dyn Channel>
impl<C> ReadTimeout for ChannelTransport<C>;  impl<C> WriteTimeout for ChannelTransport<C>;
```

`PeerFrame` writes and reads the bytes of `write_frame` and `read_frame` (the vectors in
`tests/vectors/peer_frame.json` hold all three to the same cases), so a `StreamChannel` on it and
`drive_stream` over a socket talk to each other. The message bound is the channel's, not
`MAX_MESSAGE`. `ChannelTransport` drives a handshake over any channel: `send` is `send_timeout`
and `recv` is `receive`, each bounded by the timeout the `_until` drivers set (none otherwise); a
message over `MAX_MESSAGE` either way, or a `Failure::Protocol`, is `InvalidInput` going out and
`InvalidData` coming in (`DriveError::Io`, as for any message transport); an orderly end is `UnexpectedEof`; `Timeout` and `NoProgress` are `TimedOut`, `PathLost`
`ConnectionReset`, the certificate, proof and permission failures `PermissionDenied`, and the
`Failure` is the error's source. The channel is not an authenticated peer: the handshake proves
it. `coqui-transport` never depends on `coqui-peer`.

The handshake does no I/O; the caller owns the transport. `Stream` handshakes treat input as
bytes (chunks may split or join); `Message` handshakes get exactly one message per `receive`.
`drive_stream` length-prefixes `Message` handshakes with four big-endian bytes (at most
`MAX_MESSAGE`). `drive_messages` hands transport messages over whole for either framing, so
use it only with a reliable, ordered transport. `finish` before `is_complete` is an error;
bytes received past the end of the handshake stay in `Output`. `Output` is `()` for a method
that only authenticates, session keys, or an encrypted channel.

`complete_stream` / `complete_messages` run the same loop and return the handshake once
`is_complete`, everything it queued sent, without calling `finish`: for a method with a finish
of its own, such as a TLS server that does not authenticate its client at that layer and so
has no `PeerId` to put in `Established` (`coqui-peer-tls`'s `TlsHandshake::finish_unauthenticated`).
A host's own identity is the method crate's to make and the application's to store: a method crate opens it over
`storage::read_or_create(.., Access::OwnerOnly, ..)`, which reads the key, or generates and writes it once (of concurrent
creators one wins and the others read its key), so a restart keeps the same `PeerId`. Call that rather than `generate()`,
which makes a new identity every time.

`drive_*` is `complete_*` followed by `finish`. `is_complete` says the exchange is over;
`finish` succeeds when the method verified a peer.

## Pairing (`coqui_peer::pair`)

How a joiner and a responder come to accept each other's keys, over any reliable, ordered
channel: TLS (`coqui-peer-tls` runs it), or one that proves nothing. Sans-IO and message-framed:
each side's `transmit` gives whole messages (call until `None`), `receive` takes one. Every
message starts with the version byte 1 and a tag. The crate shows nothing and asks nobody:
what a person sees or decides is returned as data, and the caller acts.

```rust
pub struct Channel { pub local: KeyMaterial, pub remote: Option<KeyMaterial>, pub verified: bool,
                     pub binding: Option<Vec<u8>> }
pub struct Pairing;            // Clone; Debug hides secrets
impl Pairing {
    pub fn invitation(inviter: PeerId, secret: [u8; 32]) -> Pairing;
    pub fn pin(pin: Pin, role: PinRole) -> Pairing;                 // feature pin
    pub fn device(label: &str) -> Pairing;
    pub fn allow_unverified(self, bool) -> Pairing;  pub fn allows_unverified(&self) -> bool;
    pub fn random(self, Random) -> Pairing;                         // feature pin; default Random::os()
    pub fn mode(&self) -> Mode;  pub fn inviter(&self) -> Option<PeerId>;
    pub fn join(self, Channel) -> Result<PairingJoiner, PairingError>;
}
pub enum PinRole { Typed, Shown }
pub struct PairingJoiner;      // transmit() -> Option<Vec<u8>>, receive(&[u8]) -> Result<(), PairingError>,
                               // shown() -> Option<&Shown>, is_complete(), finish() -> Result<Paired, PairingError>
pub trait PairingStore: Send + Sync {          // what the responder needs of the storage it admits into; impl for TrustStore and Arc<S>
    fn accept_key(&self, &KeyMaterial) -> Result<PeerId, Error>;   // Err(AlreadyAccepted) is taken as success
    fn redeem(&self, &[u8; 32]) -> Result<Invitation, Error>;      // atomic: of concurrent redemptions of a single-use one, one wins
    fn accepted_key(&self, &PeerId) -> Option<KeyMaterial>;        // asked after accept_key: a store that does not hold it fails the pairing (Local(NotAccepted))
}
pub struct PairingResponder;   // new<S: PairingStore + Clone + 'static>(Channel, &S, &PairingDesk, source: Option<SocketAddr>) (a TrustStore, or a host's own);
                               // with_store(Channel, Arc<dyn PairingStore>, &PairingDesk, source) for a shared or non-Clone store;
                               // transmit, receive, awaiting() -> Option<Ticket>, resume(Decision),
                               // joiner() -> Option<&KeyMaterial>, deadline() -> Option<SystemTime>,
                               // time_left() -> Option<Duration>, check_deadline(), is_complete(), finish()
#[non_exhaustive] pub enum Shown { Pin(PairingCode), UserCode { code: UserCode, expires: SystemTime } }
#[non_exhaustive] pub struct Paired { pub peer: KeyMaterial, pub mode: Mode }
#[non_exhaustive] pub enum Mode { Invitation, Pin, Device }
#[non_exhaustive] pub enum PairRefusal { WrongCode, Expired, Exhausted, Throttled, Denied, Disabled }
#[non_exhaustive] pub enum PairingError { Refused(PairRefusal), Protocol, Unverified, Local(Error) }

#[non_exhaustive] pub struct CodeAlphabet { pub chars: String, pub len: usize }   // pin(): "0123456789" x 6; user_code(): "BCDFGHJKLMNPQRSTVWXZ" x 8
impl CodeAlphabet { pub fn new(chars: impl Into<String>, len: usize) -> Self; pub fn combinations(&self) -> u128; pub fn check(&self) -> Result<(), Error>; }
pub struct Pin;       // generate(&CodeAlphabet, &Random), parse(&CodeAlphabet, &str), as_str(); Debug hides it
pub struct UserCode;  // the same
pub struct PairingCode { pub slot: Option<u8>, pub pin: Pin }  // plain data

pub struct PairingDesk;        // Clone, shared by every connection and the app
impl PairingDesk {
    pub fn builder() -> PairingDeskBuilder;                 // random(Random) (required), clock(Clock), options(PairingOptions),
                                                            // limits(DeskLimits), fill(Partial<PairingDeskSettings>), fill_from(..),
                                                            // build() -> Result<_, BuildError<Error>> (Failed(InvalidOptions))
    pub fn new(random: Random) -> PairingDesk;               // builder().random(random).build() with the defaults
    pub fn settings(&self) -> PairingDeskSettings;  pub fn non_defaults(&self) -> Vec<coqui_builder::NonDefault>;
    pub fn options(&self) -> PairingOptions;  pub fn limits(&self) -> DeskLimits;
    pub fn show_pin(&self) -> Result<ShownPin, Error>;    // replaces the shown one
    pub fn shown_pin(&self) -> Option<ShownPin>;  pub fn clear_pin(&self);
    pub fn slots(&self) -> Vec<PendingSlot>;
    pub fn submit_code(&self, &PairingCode) -> Result<(), PairingError>;
    pub fn find_device(&self, approver: &str, code: &str) -> Result<PendingDevice, PairingError>;
    pub fn approve(&self, &PendingDevice) -> Result<(), PairingError>;
    pub fn deny(&self, &PendingDevice) -> Result<(), PairingError>;
    pub fn sweep(&self);
    pub fn wait(&self, Ticket) -> Decision;      // blocking
    pub fn decided(&self, Ticket) -> Decided;    // Future<Output = Decision>
}
#[non_exhaustive] pub struct PairingOptions { pub invitation: bool, pub pin: bool, pub pin_shown: bool, pub device: bool,
    pub pin_alphabet: CodeAlphabet, pub pin_ttl: Option<Duration>, pub pin_attempts: u32,
    pub user_code_alphabet: CodeAlphabet, pub device_ttl: Option<Duration> }   // Default: all on, Some(10 min), 1, Some(10 min);
                                                                              // None is the text `never`
#[non_exhaustive] pub struct DeskLimits { pub pending: usize, pub pending_per_source: usize, pub pin_runs_per_source: usize,
    pub wrong_codes_per_approver: usize, pub approver_window: Duration, pub wrong_codes_total: usize,
    pub ipv6_prefix: u8 }                       // Default: 32, 4, 8, 5, 60 s, 60, 64
#[non_exhaustive] pub struct PairingDeskSettings { pub options: PairingOptions, pub limits: DeskLimits }
pub struct PairingDeskParts;                // Debug; what the builder collects
impl PairingOptions { pub fn check(&self) -> Result<(), Error>; pub fn non_defaults(&self) -> Vec<coqui_builder::NonDefault>; }
impl DeskLimits { pub fn non_defaults(&self) -> Vec<coqui_builder::NonDefault>; }
#[non_exhaustive] pub struct ShownPin { pub pin: Pin, pub expires: SystemTime }
#[non_exhaustive] pub struct PendingSlot { pub slot: u8, pub peer: PeerId, pub source: Option<SocketAddr>, pub expires: SystemTime }
#[non_exhaustive] pub struct PendingDevice { pub peer: PeerId, pub source: Option<SocketAddr>, pub label: String, pub expires: SystemTime }
#[non_exhaustive] pub enum Decision { Code(Pin), Approved, Denied, Expired }

pub struct Rotation;  // announce(&KeyMaterial) -> Vec<u8>; parse(&[u8]) -> Result<KeyMaterial, PairingError>
```

**Modes.** A responder turns each off in `PairingOptions`; a joiner of a disabled mode gets
`Disabled`.

- *Invitation.* The joiner holds `secret` and the inviter's id (from a link or QR code the
  caller formats). `join` refuses (`Unverified`) unless `channel.remote` is the inviter's key,
  because the secret is sent as is: the channel must be confidential and authenticate the
  inviter (TLS pinning it). The responder `redeem`s it; unknown or used up is `WrongCode`,
  expired `Expired`.
- *PIN* (feature `pin`). `Typed`: the responder `show_pin`s, a person types it at the joiner.
  `Shown`: the joiner shows its own PIN with the slot (0 to 99) the responder assigns (from
  `shown()`); the operator's app passes both to `submit_code`. Both sides run SPAKE2 (Ed25519,
  identities = both `PeerId`s' canonical text), derive one HMAC-SHA256 key per direction by
  HKDF-SHA256, and confirm a transcript of both keys (method, label, bytes), the slot, both
  PAKE messages and the binding; the responder confirms first, tags are compared in constant
  time. A run that reached the first PAKE message uses one of `pin_attempts` (default 1:
  burned whatever the outcome; then `Exhausted`). Retrying needs a fresh PIN.
- *Device flow.* The joiner sends a `label`; the responder issues a `UserCode`, which the
  joiner returns in `shown()` and keeps the connection open. The operator enters it; the app
  calls `find_device(approver, code)`, gets the joiner's `PeerId`, source and label (the app may
  show them before deciding; the label proves nothing), then `approve` or `deny`. A label or
  code with a control or bidirectional formatting character is refused when sent and when
  received (`Protocol`), so what an app shows reads as what was sent. The joiner
  learns `Paired`, `Denied` or `Expired`. `join` refuses (`Unverified`) unless
  `channel.verified` (and `remote` is set), or `allow_unverified(true)`. `verified` means the
  channel checked that `remote` is the peer the joiner meant (a pin, or roots for the name
  dialled); a proven key alone, as `Trust::AnyWithKeyProof` gives, is not that. coqui-peer-tls
  sets it from the joiner's trust. **Allowing an unverified responder lets a relaying attacker
  pair in place of both sides**: the operator approves the attacker's code and the joiner trusts
  the attacker. Use PIN mode when the responder cannot be verified.

On success the responder has `accept_key`ed the joiner; the joiner's caller stores
`Paired::peer`.

**Security model** (what an attacker on the network can and cannot do, with default options):

| Mode | Cannot | Can |
| --- | --- | --- |
| Invitation | learn the secret (sent only over a channel that proved the inviter) | pair, if it holds the secret before it expires or runs out of uses |
| PIN | learn the PIN by watching or relaying; swap a key or relay between two bound channels without failing the confirmation | guess once per run: success `pin_attempts / combinations` per shown PIN (1 in 10^6), and the PIN is burned |
| Device flow (verified responder) | see the user code; approve itself | guess codes at the approver's entry, up to the wrong-entry throttles per window |
| Device flow (`allow_unverified`) | — | relay between joiner and responder and pair in place of both |
| All | exceed `pending` exchanges or `pin_runs_per_source` per window | hold up to `pending` exchanges open until their TTL |

A channel without `remote` proves no key: the PIN confirmation still binds both keys, but
neither side proved it holds its private key. Without a binding, a relay between two channels
is caught only through the keys it cannot replace.

**Channels.** `verified` is the caller's statement that `remote` is the peer it meant (see the
device flow); only the device flow reads it. `remote: Some` means the channel proved the other
side holds that key (a TLS handshake does); every key the exchange carries must then equal it
(`Protocol` otherwise).
`None` takes the key from the exchange: the PIN confirmation still covers both keys, so a
man in the middle cannot swap them without the PIN, but nothing proves either side holds its
private key. `binding: Some` (coqui-peer-tls passes the RFC 8446 / RFC 5705 exporter, label
`EXPORTER-coqui-pair`, 32 bytes, empty context) ties a PIN run to this channel: a relay between
two channels fails with `WrongCode` on both sides. Without a binding, a relay that forwards
messages unchanged between two proven channels still fails when the keys differ. A TLS 1.3
exporter is unique to the connection; a TLS 1.2 one only with the extended master secret (RFC
7627), which rustls negotiates when the peer offers it and insists on only with `require_ems`.

**Matching and codes.** Codes are matched exactly over their alphabet: no case folding, no
dashes or spaces; anything else is `Error::InvalidCode`. Normalising typed input and grouping
for display are the caller's. `find_device` compares against every pending code in constant
time.

**Options cost what they change.** Nothing is refused for being non-default; `non_defaults()` lists every
option that differs from its default, and these are the costs of the looser ones:

- fewer `combinations()` of `pin_alphabet`: an attacker's one guess per run succeeds with
  probability `pin_attempts / combinations` per shown PIN; 10^4 codes is 1 in 10 000;
- `pin_attempts` above 1: that many guesses per shown PIN;
- longer `pin_ttl` / `device_ttl`: a code stays guessable or approvable longer; `pin_ttl` is
  also the window of `pin_runs_per_source`;
- fewer `combinations()` of `user_code_alphabet`: guessing a pending code by its entry, up to
  the wrong-entry throttles below per window;
- larger `pending`, `pin_runs_per_source`, `wrong_codes_*`, shorter `approver_window`: more
  attempts, or more held connections, per window; `ipv6_prefix` above 64 lets one subnet's
  holder count as many sources.

Only meaningless values are errors (`InvalidOptions`): an empty alphabet, a repeated or
control character, length 0, zero TTL or attempts. A TTL of `None` (the text `never`) means never; times
saturate instead of overflowing.

**Throttles** (`DeskLimits`). At most `pending` exchanges at once, and `pending_per_source`
from one source, in every mode (`Throttled`); at most
`pin_runs_per_source` PIN runs per source (IPv4 address, or IPv6 prefix of `ipv6_prefix` bits)
per `pin_ttl`; at most `wrong_codes_per_approver` wrong user codes per `approver` (any text the
app uses: an account, a session) per `approver_window`, and `wrong_codes_total` from all per
`device_ttl`. A throttled `find_device` is refused before matching. A code not of the alphabet
is not counted. A desk with fewer free codes than pending device joiners refuses
(`Throttled`).

**Deadlines.** From the joiner's first message a responder has a `deadline()` on the desk's
clock: `pin_ttl` for a PIN, `device_ttl` for the device flow (an invitation ends with that
message). `receive` and `resume` refuse past it, and `check_deadline()` ends a stalled exchange
(`Expired` to the joiner, its slot or code released). A transport reads with a timeout up to the
deadline and calls `check_deadline` when it fires (`time_left()` is that timeout); before the
first message the transport's own timeout applies (coqui-peer-tls: `PairConfig::timeout`).

**Waiting.** A responder that waits for the operator returns its `Ticket` from `awaiting()`;
drive it with `desk.wait(ticket)` (rechecks expiry every second on the system clock) or
`desk.decided(ticket).await` (woken by a decision or by `sweep`; an async driver sweeps now and
then), then `resume(decision)`. Expiry follows the desk's `Clock`; under an injected clock
call `sweep` after moving it. Dropping a responder releases its pending slot or code. A slot or
code that was decided (or expired) is listed and decided no more, also after its responder took
the decision.

**Rotation message.** `Rotation::announce(&successor)` is the message a peer sends over a
session its current key authenticated; the receiver `parse`s it and calls
`TrustStore::announce_successor(sender, &key)`.

**Vectors.** `tests/vectors/pair/{invitation,device,pin-typed,pin-shown-plain}.txt`: every
message of one exchange (`joiner <hex>` / `responder <hex>` lines), from keys of 32 repeated
bytes (1 for the joiner, 2 for the responder, method `example`, label `PUBLIC KEY`), the clock at
unix 1800000000, and counter random sources; checked by `tests/pair.rs`.

## Record format (version 1)

For other languages, and for whoever looks into the storage. UTF-8, LF. The names are the storage's; in a
`Folder` they are files. `accepted/`, `waiting/` and `successors/` hold `<64 lowercase hex>.pem`, the name being the SHA-256 id of the key bytes
(no `sha256:` prefix: `:` is not valid in Windows file names); `invitations/` holds
`<64 lowercase hex>.inv`, named by the SHA-256 of the secret. A revoked invitation leaves
`<64 lowercase hex>.revoked` (empty), which refuses redemptions still in flight.
A lock on the name `accepted.lock` (in a `Folder` an empty file) covers reading and changing `accepted/` and `successors/`, and
accepting out of `waiting/`; where the queue replaces at its total, one on `waiting.lock` covers counting, removing and
writing `waiting/`. A key record
is header lines, then one PEM block:

```text
Source: 192.0.2.7:4000        waiting/ only, optional; IPv6 as [addr]:port
Since: 1800000000             waiting/ only, optional: unix seconds it was recorded at; without it, it counts as new
Predecessor: <64 hex>         successors/ only: the accepted key that announced it
Proven: 1800000000            successors/ only, optional: unix seconds of the first proof
Method: tls                   the method name
Successor: <64 hex>           accepted only, optional: announced (pending) or promoted successor
Retires: 1800086400           accepted only, optional: unix seconds; refused from then on. 0: a removal that did not finish
-----BEGIN CERTIFICATE-----   the label the method chose
...base64 of the key bytes, 64-character lines...
-----END CERTIFICATE-----
```

A successor is pending while `successors/<new>.pem` names the accepted key and that key's
`Successor:` names it back without a `Retires:` line. An invitation is header lines only,
never the secret:

```text
Expires: 1800086400           unix seconds
Uses: 2                       redemptions left, at least 1
Label: kitchen tablet         optional, one line
```

`Method:` is required, and a record named other than by 64 lowercase hex is not read.
Accepting rewrites a waiting record without `Source:` and `Since:`. Vectors: `tests/vectors/store`,
`*.fingerprint` (canonical, bare hex, grouped base32), `example-key.id`, checked by
`tests/vectors.rs`; the store tree is written at unix time 1800000000 with the invitation
secret `0xa0..=0xbf`.

## Errors

`Error` (non-exhaustive): `InvalidId`, `DigestNotAllowed(Digest)`, `UnknownDigest(String)`, `Material`,
`NotWaiting`, `AlreadyAccepted`, `NotAccepted`, `NoSuccessor`, `SuccessorTaken`, `NotProven`,
`NotInvited`, `Expired`, `InvalidOptions`, `InvalidCode`, `Random`, `Io(io::Error)` (the storage's error;
`From<io::Error>`).
`Display` is one lowercase clause and never includes key material, secrets, paths or the input
it refused: `UnknownDigest` carries the name, and its `Display` does not quote it.

`DriveError<E>` (non-exhaustive): `Io(io::Error)` (the transport failed or closed),
`Handshake(E)` (the method refused or failed), `TooLong` (a frame above `MAX_MESSAGE`),
`TimedOut` (an `_until` loop passed its deadline). `read_frame` / `write_frame` return
`io::Error`: `InvalidInput` (writing more than `MAX_MESSAGE`), `InvalidData` (a declared length
above it), `UnexpectedEof` (the stream ended inside a frame).

`pair::PairingError` (non-exhaustive): `Refused(PairRefusal)`, `Protocol`, `Unverified`,
`Local(Error)`; see Pairing.

## Gotchas

- Compare ids with `==` (constant time), never their text: one id has several spellings.
- `record_waiting` is only for a peer that proved its key in the handshake (the key-proof
  contract); calling it for a presented key queues identities anyone can copy.
- The `_until` drivers need `ReadTimeout` and `WriteTimeout` to bound a read or a write; a no-op
  implementation is bounded only between them. The async ones need a tokio runtime with its timer enabled.
- `pair::Decision`, `Error`, `DriveError`, `pair::Mode`, `pair::Shown`, `pair::PairRefusal`,
  `pair::PairingError`, `Digest`, `WhenFull`, `WhenTotalFull` and `RotationEvent` are `#[non_exhaustive]`: a `match` needs a
  `_` arm.
- On Windows a rename, link, removal or opening that another handle blocks is retried for about a second
  before `Folder` reports it.
