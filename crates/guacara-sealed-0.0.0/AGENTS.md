# `guacara-sealed` — API header

Header-file-style reference for the `guacara-sealed` crate: every public item with its signature, contract and
gotchas, so the crate can be used without reading its source. It ships inside the package and is self-contained.
Development documentation lives with the source at <https://github.com/Boriken-Dev/guacara>.

No Cargo features. MSRV 1.89 (it locks files with `std::fs::File::lock`), edition 2024. A default build depends on
`argon2`, `chacha20poly1305`, `hkdf`, `hmac`, `sha2` (RustCrypto), `getrandom` and `zeroize`, and on nothing of
Guácara: it can move to another workspace unchanged. The crate forbids `unsafe`. The crate root exports everything
below; there are no public modules.

A sealed file is LUKS-like: one random 32-byte master key encrypts the payload, and each key slot wraps that master
key under a password or a 32-byte key. Every call blocks and does its own file I/O.

## Making and opening

```rust
pub fn create(place: impl Into<Place>, first: NewSlot<'_>) -> Result<Sealed, Error>
pub fn create_within(place: impl Into<Place>, first: NewSlot<'_>, limit: Duration) -> Result<Sealed, Error>
pub fn open(place: impl Into<Place>) -> Result<Locked, Error>
pub enum Place { Disk(PathBuf), Kept(Arc<dyn Kept>) }   // Debug, Clone; From<any AsRef<Path>>
pub trait Kept: Debug + Send + Sync {                    // the bytes somewhere other than a disk: one writer, no lock
    fn read(&self) -> io::Result<Option<Vec<u8>>>;       // none: not made yet
    fn replace(&self, bytes: &[u8]) -> io::Result<()>;   // whole, or not at all
}

pub struct NewSlot<'a> { /* private */ }        // Clone, Copy; Debug shows label and kind only
NewSlot::password(label: &'a str, password: &'a [u8]) -> NewSlot<'a>
NewSlot::key(label: &'a str, key: &'a [u8; 32]) -> NewSlot<'a>
```

- `create` makes the file with `first` as slot 1 and an empty payload, under the file's lock, and answers it open
  (counter 0). `Error::Exists` when anything is at `path`; `Error::Argument` for a label over `MAX_LABEL` bytes or
  an empty password; `Error::Busy` when another writer holds the file's lock past `DEFAULT_LOCK_TIMEOUT`;
  `Error::Io` when the directory is missing or not writable. Nothing is made on an error. `create_within` is `create`
  with the lock waited for up to `limit`; the `Sealed` it answers keeps that limit for its changes.
- `open` reads the file (refused past the largest file before it is read whole) and checks its header's shape: magic
  (`Error::NotSealed`), version and cipher (`Error::Unsupported`), every length and count (`Error::Malformed`), and
  every password slot's cost against `FLOOR` and `CEILING` (`Error::Cost`), and the sum of the password slots' memory
  times passes against `MAX_UNLOCK_WORK` (`Error::Malformed`). Nothing is verified: that needs a slot.

## Locked (`guacara_sealed::Locked`)

```rust
Locked::slots(&self) -> Vec<SlotInfo>
Locked::counter(&self) -> u64                    // as read, not yet verified
Locked::place(&self) -> &Place
Locked::unlock_password(&self, password: &[u8]) -> Result<Sealed, Error>
Locked::unlock_password_slot(&self, id: u16, password: &[u8]) -> Result<Sealed, Error>
Locked::unlock_key(&self, key: &[u8; 32]) -> Result<Sealed, Error>
Locked::set_lock_timeout(&mut self, limit: Duration)   // how long what it opens waits for the lock
```

Unlocking tries every slot of that kind in order until one opens. None opening is `Error::Refused`, the same for a
wrong secret and for a damaged slot. After a slot opens, the header code is checked and the payload is opened once:
either failing is `Error::Damaged`. A refusal leaves the `Locked` usable for another try. `Debug` shows the path,
counter and slot count. `unlock_password_slot` derives for the one password slot `id` only (`Error::NoSlot` when `id`
is not a password slot), for a caller that knows which slot its password opens; `unlock_password` may derive once
per password slot, at most `MAX_UNLOCK_WORK` in all.

## Sealed (`guacara_sealed::Sealed`)

```rust
Sealed::slots(&self) -> Vec<SlotInfo>
Sealed::counter(&self) -> u64                    // verified; one more on every write
Sealed::place(&self) -> &Place
Sealed::set_lock_timeout(&mut self, limit: Duration)   // default DEFAULT_LOCK_TIMEOUT
Sealed::opened_by(&self) -> Option<u16>          // the slot that opened it; None once removed or re-keyed
Sealed::read(&mut self) -> Result<Plaintext, Error>
Sealed::write(&mut self, plain: &[u8]) -> Result<(), Error>
Sealed::add_password(&mut self, label: &str, password: &[u8]) -> Result<u16, Error>   // the new slot's id
Sealed::add_key(&mut self, label: &str, key: &[u8; 32]) -> Result<u16, Error>
Sealed::remove_slot(&mut self, id: u16) -> Result<(), Error>
Sealed::change_password(&mut self, id: u16, password: &[u8]) -> Result<(), Error>
Sealed::rekey(&mut self, slots: &[NewSlot<'_>]) -> Result<(), Error>

pub struct Plaintext { /* private */ }           // Deref<Target = [u8]>, AsRef<[u8]>; Debug shows the length
Plaintext::as_slice(&self) -> &[u8]
```

- The master key is held in zeroizing memory and wiped when the `Sealed` is dropped; so is a `Plaintext`. `Debug`
  shows the path, counter and slot count.
- `read` reads the file again, checks it is the same file (`Error::Replaced` when its id changed: re-keyed or
  replaced), verifies the header code and opens the payload (`Error::Damaged` otherwise), and remembers that state.
  A valid file with a counter under the one verified here is `Error::RolledBack` (an older copy was put back) and
  nothing held changes. The first read after an unlock or `create` takes the payload that call already opened, when
  the file is still exactly that one; every later read decrypts.
- Every change (`write`, the slot calls, `rekey`) takes the lock file `<path>.lock` (waiting up to the lock timeout,
  then `Error::Busy`), reads the file, answers `Error::Replaced` for another id, `Error::RolledBack` for a valid file
  with a lower counter, and `Error::Changed` when its counter or its header code is not the one held (another
  writer wrote since this one last read or wrote: `read`, then change again), applies the change, adds one to the counter,
  computes the header code and replaces the file: a temporary file `<path>.<random>.tmp` in the same directory,
  flushed to disk and renamed over it. What the `Sealed` holds changes only when the file did. A symbolic link at the
  path is followed first, by name: the file it leads to is replaced, or made when it is not there yet, the link stays,
  and the lock file sits beside that file; a path with nothing at it is written as given.
- On Windows a file that another program has open, or is replacing, is tried again for up to a second before it is
  `Error::Io`; so one this user may not touch takes that long to be refused.
- `write` encrypts under a fresh payload key and nonce; `Error::TooLarge` past `MAX_PAYLOAD`.
- `add_password`, `add_key`, `remove_slot` and `change_password` rewrite the header only: the payload's bytes on disk
  stay as they were. A new slot's id is one more than the highest (an id freed by removing the highest slot may be
  given again). `Error::TooManySlots` past `MAX_SLOTS`; `Error::NoSlot` for an id that is not there (or, for
  `change_password`, not a password slot); `Error::LastSlot` for removing the only slot. `change_password` keeps the
  slot's id and label and derives at `DEFAULT_COST` with a fresh salt.
- `rekey` draws a new master key and file id, encrypts the payload again, and makes `slots` the only slots (ids 1,
  2, ...); `Error::Argument` for an empty list. Every other `Sealed` of that file answers `Error::Replaced` from then
  on.

## Slots (`guacara_sealed::{SlotInfo, SlotKind}`)

```rust
#[non_exhaustive] pub struct SlotInfo { pub id: u16, pub label: String, pub kind: SlotKind, pub cost: Option<Cost> }
#[non_exhaustive] pub enum SlotKind { Password, Key, Other(u8) }   // Copy, Eq, Hash
```

Nothing in a `SlotInfo` is secret. `cost` is a password slot's. `Other` is a kind this build does not know: it is
kept on every rewrite and never opens here.

## Costs and limits

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Cost { pub memory_kib: u32, pub iterations: u32, pub lanes: u32 }    // Argon2id's
pub const DEFAULT_COST: Cost;   // 64 MiB, 3 passes, 1 lane: every password slot made
pub const FLOOR: Cost;          // 19 MiB, 2 passes, 1 lane: a slot under it is refused on open
pub const CEILING: Cost;        // 1 GiB, 32 passes, 16 lanes: a slot over it is refused on open
pub const MAX_UNLOCK_WORK: u64 = 32 * 1024 * 1024;   // KiB x passes, summed over a file's password slots
pub const DEFAULT_LOCK_TIMEOUT: Duration;            // 5 seconds
pub const MAX_SLOTS: usize = 32;
pub const MAX_LABEL: usize = 64;            // bytes of UTF-8
pub const MAX_PAYLOAD: usize = 64 * 1024 * 1024;
```

Opening also refuses a slot with less than 8 KiB of memory per lane. The header is at most 8192 bytes.

## The file

Little-endian throughout; the format is this crate's own, versioned by its second field.

| Offset | Size | Field |
| --- | --- | --- |
| 0 | 8 | magic `SEALFILE` |
| 8 | 2 | format version, 1 |
| 10 | 2 | cipher id, 1 = XChaCha20-Poly1305 |
| 12 | 16 | file id, random, new on every re-key |
| 28 | 4 | header length `H`, from offset 0 through the header code (at most 8192) |
| 32 | 8 | write counter, one more on every write |
| 40 | 2 | slot count (1 to 32) |
| 42 | ... | slots, each a 2-byte length then that many bytes |
| `H - 32` | 32 | header code: HMAC-SHA256 over bytes 0 to `H - 32` and the payload's first 60 bytes |
| `H` | 32 | payload salt, new on every write |
| `H + 32` | 24 | payload nonce, new on every write |
| `H + 56` | 4 | cipher text length `N`, tag included (16 to `MAX_PAYLOAD` + 16) |
| `H + 60` | `N` | cipher text, then its 16-byte tag; the file ends here |

A slot after its length: id (2), kind (1: 1 password, 2 key, another kept as it is), label length (1, at most 64),
label (UTF-8), salt (16), for a password the Argon2id memory in KiB, passes and lanes (4 each), nonce (24), the master
key wrapped (48: cipher text and tag).

Keys, all 32 bytes, all in zeroizing memory:

- a password slot's wrapping key: Argon2id, version 0x13, of the password under the slot's salt and cost; a key
  slot's: HKDF-SHA256 of the key, salt the slot's salt, info `sealed-file v1 key slot`;
- the wrapping's associated data: bytes 0 to 28 (magic, version, cipher, file id), then the slot from its id through
  its cost, so a slot's kind, label, salt or cost cannot change, nor the slot move to another file, and still open;
- the header code's key: HKDF-SHA256 of the master key, no salt, info `sealed-file v1 header mac` then the file id;
- the payload key: HKDF-SHA256 of the master key, salt the payload salt, info `sealed-file v1 payload` then the file
  id; the payload's associated data is bytes 0 to 28.

The header code covers the slot table and the payload's salt, so a slot added, removed, reordered, altered or
spliced in, or an older payload put under a newer header, is `Error::Damaged` once a slot opens.

## What it does not protect

- Removing or changing a slot does not lock out an old copy of the file: its old secret still opens that copy and
  gives the master key, which the file keeps using. Only `rekey` ends that, for what is written after it.
- A whole older file put back before a file is opened is not detected by the file alone: the first open cannot know.
  Once open, a lower counter is `Error::RolledBack`; a caller that keeps `Sealed::counter` elsewhere can also compare
  across opens.
- On Unix the file, its temporary files and its lock are made 0600. On Windows they take the default access list of
  their directory (in a user's own profile, that user's). The Unix checks (`the_file_and_its_lock_are_readable_by_their_owner_only`
  and `a_write_through_a_symbolic_link_replaces_its_target_and_the_link_stays`) passed on Linux (aarch64 and x86-64)
  and macOS 15 (x86-64).

## Errors

`#[non_exhaustive] pub enum Error`, `Debug`, `Display`, `core::error::Error` (`source` for `Io`), `From<io::Error>`.
No variant holds a key, a password or any payload.

| Variant | When |
| --- | --- |
| `Io(io::Error)` | the file, its lock or a temporary file could not be read or written |
| `NotSealed` | no magic |
| `Unsupported` | another version or cipher |
| `Malformed { what }` | a length, count or label is wrong; `what` names it |
| `Cost` | a password slot's cost is under `FLOOR` or over `CEILING` |
| `Refused` | no slot of the kind tried opens with the secret given |
| `Damaged` | a slot opened, the header code or the payload does not verify |
| `Changed` | the file on disk is not the one last read or written here: another counter or another header code |
| `Replaced` | the file at the path has another id now |
| `RolledBack` | the file at the path is valid and its counter is under the one verified here: an older copy was put back |
| `Busy` | another writer held the lock for the whole time limit |
| `Exists` | `create` found something at the path |
| `NoSlot`, `LastSlot`, `TooManySlots` | as the slot calls say |
| `TooLarge` | a payload past `MAX_PAYLOAD` |
| `Argument { what }` | an argument the call does not take |
| `Random` | the system's random source failed |

## Gotchas

- The lock file `<path>.lock` stays beside the file; deleting it while a writer holds it lets a second writer in.
- A `Sealed` does not notice another writer until it reads or writes; `read` before deciding what to write.
- Opening runs Argon2id once per password slot tried: at `DEFAULT_COST` that is 64 MiB of memory each time, and
  `unlock_password_slot` tries one slot only.
- A change that finds the lock held waits `DEFAULT_LOCK_TIMEOUT` (5 seconds) unless `set_lock_timeout` says otherwise,
  then answers `Error::Busy` and leaves the file as it was.
