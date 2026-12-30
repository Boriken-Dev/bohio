# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added

- **The application owns the storage.** `storage::Storage` is the trait it implements to keep identities and trust where it wants them (`read`, `create`, `replace`, `take`, `list`, `lock`), `storage::Memory` keeps records in the process, and `storage::Folder` (feature `folder`, off by default) keeps them in files. `storage::check_name` is the rule for names, and `Arc<S>`, `Box<S>` and `&S` of a storage are storages.
- `storage::read_or_create(storage, name, access, make)` opens a record or makes it once, concurrent callers all getting the same: what a method crate's `open_or_create` is written on. Its error is the caller's own, which `io::Error` converts into.
- `storage::rules::check(make)` (feature `storage-rules`, off by default) runs every guarantee of `Storage`, races between threads included, against any storage.
- `From<std::io::Error> for Error`.
- `storage::Folder::owner_only()` is a folder of secrets alone: every record is written `Access::OwnerOnly`, and on Unix a read refuses a file that group or others have any access to.
- `TrustStore::retire_now(old)` cuts a retiring key off at once, before its retirement time, and keeps its promoted successor; `Error::NotAccepted` for a key that is not retiring.
- `WaitingSettings::when_total_full` (`WhenTotalFull`: `refuse`, the default, or `replace-largest-source`), set by the `when_total_full` setter of the `TrustStore` and `WaitingQueue` builders and read by `WaitingQueue::when_total_full`: at `WaitingLimits::total`, `replace-largest-source` records the newcomer and pushes out the oldest entry of the source with the most, so that strangers from many networks cannot shut the list for everyone. They can push out those who wait instead. `TrustStore::record_waiting` then counts the entries other processes and earlier runs wrote, and takes a lock on `peers/waiting.lock`.
- `Admission::evict` may list entries of other sources. `WaitingQueue` counts and evicts only entries it knows the host stores (`remember`, `forget`, `prune`).
- `Invitation::redeemed(secret, expires, uses_left, label)`: a `PairingStore` of another crate builds the `Invitation` its `redeem` answers, with the label checked as `TrustStore::invite` checks it.
- `pair::PairingStore` (`accept_key`, `redeem`, `accepted_key`), implemented by `TrustStore` and `Arc<S>`: a host commits an enrollment into its own durable storage. `PairingResponder::new` takes `&S` for any `S: PairingStore + Clone + 'static` (a `&TrustStore` still works) and `PairingResponder::with_store` takes an `Arc<dyn PairingStore>`. After `accept_key` the responder asks `accepted_key`, and a store that does not hold the key fails the pairing with `PairingError::Local(Error::NotAccepted)` instead of reporting it paired.
- **Builders and settings.** `TrustStore::builder()` (`storage`, `clock`, `waiting`, `rotation`, `limits`, `ipv6_prefix`, `when_full`, `record_interval`, `fill`, `fill_from`, then `build()`), `WaitingQueue::builder()` (`limits`, `ipv6_prefix`, `when_full`, `record_interval`, `fill`, `fill_from`) and `PairingDesk::builder()` (`random`, `clock`, `options`, `limits`, `fill`, `fill_from`) set a thing up by the setting's name; `TrustStore::open`, `WaitingQueue::new` and `PairingDesk::new` stay as the defaults. `TrustStoreSettings`, `WaitingSettings` and `pair::PairingDeskSettings` hold what a builder takes whole, and `settings()` on the built thing returns them. The setters of the top-level keys are methods of the builder, and the setters traits are in `coqui_peer::prelude`. The builders' parts are `TrustStoreParts`, `WaitingQueueParts` and `pair::PairingDeskParts`. `Pairing::random` sets the PAKE's random source.
- coqui-builder is a dependency in every build: `Digest` (its lowercase name) and `WhenFull` (`refuse`, `replace-oldest`) derive `Leaf`; `WaitingLimits`, `WaitingSettings`, `RotationOptions`, `TrustStoreSettings`, `pair::{CodeAlphabet, PairingOptions, DeskLimits, PairingDeskSettings}` derive `Describe`. Unknown keys are refused and an absent key is its default; a `Partial` of one is filled from text (coqui-builder's `serde` feature and `Env`) and built. A duration reads as `60`, `30s` or `250ms`.
- `TrustStore` and `WaitingQueue` report `non_defaults()` with `coqui_builder::NonDefault`; a built `WaitingQueue` derives `Configured`.
- Feature `coqui-transport` (off by default; it changes nothing else): module `transport` with `PeerFrame`, `write_frame`'s and `read_frame`'s wire as a `coqui_transport::frame` codec (`LengthPrefix::u32_be()`, empty messages allowed), held to the same vectors as the frame functions, and `ChannelTransport`, which drives a handshake over any `coqui_transport::Channel` as a `MessageTransport`, with the read and write timeouts the `_until` drivers set.
- `PairingOptions::pin_shown` refuses a joiner who asks to show its own PIN, for a responder with no operator to answer one; such a run would otherwise wait for `pin_ttl`.

### Changed

- **Breaking: `TrustStore` is over a storage, not a directory.** `TrustStore::open(dir)?` is `TrustStore::open(Folder::at(dir.join("peers")))` with the feature `folder`, which reads what an earlier build wrote there, or `TrustStore::open(storage)` with your own; it returns the store, not a `Result`, since nothing is read or written until the store is used. The builder's `state_dir(dir)` is `storage(storage)`, or `shared_storage(arc)` for an `Arc<dyn Storage>`; `build()` returns `Result<TrustStore, Missing>`, and `TrustStoreParts` converts with `From`.
- **Breaking: the module `file` is gone.** `file::Access` is `storage::Access`; `file::write_new(&dir.join(name), ..)` is `Folder::at(dir).create(name, ..)`, which returns `false` where it failed with `AlreadyExists`; `file::replace` is `Folder::replace`. `Folder::of_file(path)` gives the folder and the name of a file a user names.
- A waiting record states when it was written in a `Since: <unix seconds>` line, from the store's clock, and `WhenTotalFull::ReplaceLargestSource` reads its age there, not from the file's time. A record without the line counts as new.
- `TrustStore::{announce_successor, prove_successor, promote_successor, accept_key}` return `Error::Io` when the storage cannot be read, where they took the record for absent. `TrustStore::remove` removes what it can when one record cannot be read or removed, and then returns the error; calling it again finishes.
- **Breaking: `TrustStore::remove(id)` removes the peer and returns `Vec<PeerId>`,** the ids it took, empty when there was nothing (it was a `bool`), so that a host can end the sessions of each. It takes `id` and every key linked to it by a rotation that is still open: its pending successor, as before; its promoted successor while `id` is retiring; and the predecessor that is still retiring in favour of `id`. A key past its retirement time goes alone. To drop a retiring key and keep the new one, call `retire_now`.
- **Breaking: `Error::WeakDigest` is `Error::DigestNotAllowed(Digest)`**, which names the digest an id was made with when it is outside the allowed set. `Digest::Md5` (16 bytes, name `md5`, computed with `md-5`) and `Digest::DEFAULT_ALLOWED` (every digest but MD5) are new, and `PeerId::parse_allowing(text, allowed)` reads the digests a caller lists. `PeerId`'s `FromStr` and `Deserialize` still read the default set, so an MD5 id is refused there as before; `"md5".parse::<Digest>()` now names `Digest::Md5` instead of failing, and `coqui-transport` and `coqui-builder` are at revisions c8b3829 and c51fa94.
- **Breaking: the builders are derived by coqui-builder.** `TrustStore::builder(dir)` is `TrustStore::builder().storage(storage)` (the storage is a required input, not a settings key, so a settings file cannot name it); `PairingDesk::builder(random)` is `PairingDesk::builder().random(random)`; `WaitingQueue::builder(limits)` is `WaitingQueue::builder().limits(limits)`. `settings(s)` is `fill(Partial::from(s))`. `PairingDeskBuilder::build` returns `Result<_, BuildError<Error>>` (`Missing` names an input not given, `Failed` is the old `Error`), and `WaitingQueueBuilder::build` returns `Result<WaitingQueue, Missing>`. The builders are no longer `Clone`.
- **Breaking: `pair::PairingOptions::pin_ttl` and `device_ttl` are `Option<Duration>`.** `None` (the text `never`) replaces `Duration::MAX` as "for good"; a document that left either key out reads the default.
- **Breaking: a duration is read as `60`, `30s` or `250ms`;** `[secs, nanos]` and `{secs, nanos}` are not read.
- **Breaking: a non-default setting is `coqui_builder::NonDefault`.** Its `value` and `default` are not `String` but print as `usize(4)`, `Duration(5s)`, `Duration(never)` or `unset`.
- **Breaking:** the `with_` setters are named for their setting and live on builders; the old names are gone, as nothing keeps an alias before a release without a pre-release tag. `TrustStore::with_limits` and `with_ipv6_prefix` are `TrustStore::builder(dir).limits(..)` / `.ipv6_prefix(..)`, or `TrustStore::waiting_queue(settings)` on a store that exists; `with_clock` and `with_rotation` are the builder's `clock` and `rotation`; `WaitingQueue::with_ipv6_prefix`, `PairingDesk::with_options`, `with_limits` and `with_clock` are the builders' setters; `Pairing::with_random` is `random`. `with_when_full` and `with_record_interval` are the builders' `when_full` and `record_interval`.
- **Breaking:** `WaitingLimits`, `RotationOptions`, `InvitationOptions`, `pair::{PairingOptions, DeskLimits, CodeAlphabet}`, `Paired`, `ShownPin`, `PendingSlot`, `PendingDevice`, `WaitingEntry`, `InvitationEntry`, `Invitation`, `Successor` and `Retiring` are `#[non_exhaustive]`: start from `Default` and assign the fields (`CodeAlphabet::new(chars, len)`).
- **Breaking:** `PairingOptions::non_defaults` and `DeskLimits::non_defaults` list every option that differs from its default, not only the looser ones, and name it by key path (`pin_alphabet.len`, was `pin_alphabet`, whose value was the number of combinations).
- **Breaking: a weakened setting is a non-default setting.** `Weakening { setting, value, strict }` is now
  `NonDefault { setting, value, default }`, and `PairingOptions::weakened` and `DeskLimits::weakened` are
  `non_defaults`; the old names are gone. A library lists
  settings and logs them at `debug` at most; the application that knows the use case decides what they mean.
- `Admission::evict` lists only entries the queue takes to be stored: one `prune` found gone is not listed. A `per_source` of 0 records nobody under `WhenFull::ReplaceOldest` too, where it listed the newcomer itself. `TrustStore::record_waiting` counts the waiting files while it holds its queue, so that concurrent records do not pass `total`.
- A source at `WaitingLimits::per_source` now refuses a newcomer instead of replacing its oldest
  entry, in `TrustStore::record_waiting` and `WaitingQueue::admit`: strangers sharing a source, as
  everyone behind one reverse proxy does, could flush a peer waiting for an operator.
  `Admission::evict` is empty unless the new `WhenFull::ReplaceOldest` is asked for through
  `WhenFull::ReplaceOldest` through the builder's `when_full`, which is the old behaviour.
- One source records a new peer at most once per second, each record being a synced write. Set it with
  `record_interval` on the `TrustStore` and `WaitingQueue` builders; zero is the old behaviour.

### Removed

- `coqui_peer::NonDefault` and its `new`, `from_difference`, `of_settings` and `of_settings_against`: use `coqui_builder::NonDefault`, `coqui_builder::non_defaults(&settings)` and `coqui_builder::differences`.
- The guatiao and guatiao-serde dependencies, and the `ToValue`, `FromValue` and `Schema` impls of the settings types and `Digest`, `WhenFull`. Nothing writes a settings value out any more.
- `settings(..)` on the three builders.

### Fixed

- `Folder::lock` can lock an existing read-only lock file and returns `Ok(None)` when locking reports `Unsupported` or `ENOLCK`.
- A removed peer cannot put itself back. `TrustStore::remove` during an `announce_successor`, `prove_successor`, `promote_successor` or `accept` of the same peer could be written over, so a peer whose session was still open could stay accepted by announcing successors in a loop. These, `accept_key` and `retire_now` now read and write under one lock, a mutex of the store and then the storage's lock on `accepted.lock`; between processes that needs a storage that can lock.
- A new file is made where hard links are refused, as they are to an app on Android (`storage::Folder`'s `create`, `file::write_new` before): the finished file is renamed into place under a lock on its directory, so an identity can be made and kept there.
- On Android a lock on `waiting.lock` is taken whatever the Rust release: `rustix` is a dependency there, and only there, with the feature `folder`.

## [0.0.0-alpha.1] - 2026-10-29

### Changed

- The `_until` drivers bound writes as well as reads: they take a transport that implements the
  new `WriteTimeout` trait beside `ReadTimeout` (`drive_stream_until`, `complete_stream_until`,
  `drive_messages_until`, `complete_messages_until`), set its write timeout to what is left
  before every write, send and flush, and clear it before returning. A peer that stops reading
  ends the loop at its deadline with `DriveError::TimedOut` instead of holding it. A transport
  of your own implements `WriteTimeout` (a no-op where it cannot time out). A `TimedOut` or
  `WouldBlock` transport error inside such a loop is reported as `DriveError::TimedOut`.

### Added

- `ReadTimeout` and `WriteTimeout` for `&TcpStream`, so a socket another thread may shut down
  is driven through a shared reference.
- `WaitingQueue::prune`, which forgets the entries a host no longer stores once their rerecord
  time has passed, and `WaitingQueue::len` / `is_empty`.

### Fixed

- `TrustStore::record_waiting` prunes its in-memory waiting queue against the `waiting/`
  directory before deciding. Entries another process accepted or removed were remembered for
  the life of the process, so the queue grew with every source it had seen.

## [0.0.0-alpha.0] - 2026-10-27

The first pre-release, published to crates.io. The API may change in any release before 1.0.

### Added

- `PeerId` and `Digest`: canonical text `<alg>:<hash>`, parsing of bare hex, colon hex and
  grouped base32, a digest allow-list type and constant-time equality.
- `TrustStore`, `WaitingEntry { id, source }`, `WaitingLimits`: accepted and waiting peers on
  disk (format version 1), each file recording the method name beside the key bytes
  (`Method:` line), with per-source caps (IPv4 per address, an IPv4-mapped IPv6 address as its
  IPv4 address, IPv6 by a prefix of `with_ipv6_prefix` bits, /64 by default) and the rerecord
  interval. A peer is recorded only after it proved its key.
- `WaitingQueue` and `Admission`: the waiting queue's bounds without the storage, for a host
  that keeps waiting entries elsewhere (`admit`, `remember`, `forget`); the store uses it.
- `KeyMaterial`: the bytes, PEM label and method name a method gives the store.
- A sans-IO `Handshake` / `Method` pair that works over streams and message transports, with
  blocking drivers (`drive_stream`, `drive_messages`, and `complete_stream` /
  `complete_messages`, which return the completed handshake for a method-specific finish), their
  `_until` forms that end at a deadline with `DriveError::TimedOut` (reads bounded through
  `ReadTimeout`, implemented for `TcpStream`), and, behind `tokio`, the async forms of all of
  them.
- `read_frame` and `write_frame` (and their `asynch` forms): the length-prefixed frame format
  of the drivers, at most `MAX_MESSAGE`; the reader grows its buffer as bytes arrive.
- `file::{write_new, replace, Access}` and `pem::{encode, decode, Block}`: the store's atomic
  writes (no-replace and replacing, parent directories created, owner-only on request) and its
  PEM block format, for method crates. On Windows a rename, link or removal that another handle
  blocks is retried for about a second.
- Invitations in the `TrustStore`: `invite` (a 32-byte secret from a caller-supplied
  `Random`, `InvitationOptions` for validity and uses), `redeem` (atomic, one use at a time),
  `invitations` and `revoke_invitation`, which wins over redemptions in flight. The store keeps
  only the SHA-256 of the secret.
- Key rotation in the `TrustStore`: `announce_successor`, `successor_key`, `prove_successor`,
  `promote_successor`, `successors`, `retiring` and `take_rotation_events`, with
  `RotationOptions` (retire window, default 24 hours; `require_approval`; `allow_unproven`). A
  promoted key's predecessor is refused from its retirement time on; accepting a retired key
  makes it current again.
- Pairing, module `pair`: a sans-IO exchange over any channel by invitation, by PIN (SPAKE2
  with HKDF and HMAC key confirmation over both keys and an optional channel binding; feature
  `pin`) or by an RFC 8628-style device flow; `PairingDesk` for the responder's shown PIN,
  slots, user codes, approvals and throttles; `PairingOptions` and `DeskLimits` with defaults
  and `weakened()`; `CodeAlphabet`, `Pin`, `UserCode`; the `Rotation` announcement message;
  responder deadlines (`deadline`, `time_left`, `check_deadline`). Message vectors in
  `tests/vectors/pair/`.
- `Weakening { setting, value, strict }`: a setting looser than its strict default, the one type
  every crate of the family reports weakenings with.
- `Clock` (an injectable wall clock, `TrustStore::with_clock`) and `Random` (a caller-supplied
  secure random source; `Random::os` with the `pin` feature).
- Invitation secrets, PINs and the PIN exchange's keys are zeroed when dropped, and a
  `pair::Channel`'s `Debug` hides its binding. Error messages never quote input, key material
  or paths.

[Unreleased]: https://github.com/Boriken-Dev/coqui-peer/compare/v0.0.0-alpha.1...HEAD
[0.0.0-alpha.1]: https://github.com/Boriken-Dev/coqui-peer/compare/v0.0.0-alpha.0...v0.0.0-alpha.1
[0.0.0-alpha.0]: https://github.com/Boriken-Dev/coqui-peer/releases/tag/v0.0.0-alpha.0
