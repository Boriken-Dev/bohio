# coqui-peer

[![Version](https://img.shields.io/crates/v/coqui-peer.svg)](https://crates.io/crates/coqui-peer)
[![Rust version](https://img.shields.io/crates/msrv/coqui-peer.svg)](https://crates.io/crates/coqui-peer)
[![License: MPL-2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/Boriken-Dev/coqui-peer/blob/main/LICENSE)
[![Docs](https://img.shields.io/docsrs/coqui-peer)](https://docs.rs/coqui-peer)
[![CI](https://img.shields.io/github/actions/workflow/status/Boriken-Dev/coqui-peer/test.yml)](https://github.com/Boriken-Dev/coqui-peer/actions/workflows/test.yml)

**Who a peer is, and whether we trust it**, with no TLS and no cryptographic transport. This is
the core every authentication method shares: the peer id, a trust store with pairing and key
rotation, and a sans-IO handshake trait. A method lives in a crate of its own;
[`coqui-peer-tls`](https://crates.io/crates/coqui-peer-tls) is the TLS one, and
[`coqui-peer-webcrypto`](https://github.com/Boriken-Dev/coqui-peer-webcrypto) the one for browsers. See the
[documentation](https://boriken-dev.github.io/coqui-peer/).

> **Status: alpha.** `0.0.0-alpha.1` is a pre-release: the API may change in any release
> before 1.0.

## Features

- **`PeerId`**: a peer's id as `<alg>:<hash>` text (`sha256:3f15...`), parsed from the forms
  people paste (bare hex, colon-separated hex, grouped base32), compared in constant time.
- **`TrustStore`**: accepted and waiting peers, in the application's own storage. A peer is recorded as waiting only
  after it proved its key, bounded per source (IPv6 grouped by /64) and in total; an operator
  accepts or removes it by id. A full list refuses newcomers or, told to
  (`WhenTotalFull::ReplaceLargestSource`), pushes out the oldest of the source holding the most.
  `WaitingQueue` is the same bounding for a host that stores waiting entries elsewhere.
- **Invitations and key rotation**: one-time pairing secrets the store keeps only as a hash,
  redeemed atomically; a successor key announced under the current one, promoted once proven,
  the old key retiring after a window you choose.
- **Pairing** (module `pair`): a joiner and a responder accept each other's keys by an
  invitation, a short PIN checked by SPAKE2 (feature `pin`), or an RFC 8628-style device flow.
  Sans-IO; codes, pending joiners and decisions are data your app shows and acts on, and every
  limit is an option with a default.
- **A sans-IO `Handshake`**: feed received bytes or messages in, get bytes or messages out, over
  a byte stream, WebSocket messages or datagrams. Blocking drivers, with deadlines; async ones
  with the `tokio` feature. One length-prefixed frame format for every message.
- **`Storage`**: the trait an application implements to keep identities and trust where it wants them; in memory and
  in files (feature `folder`) come with the crate, and so do its rules as a test (feature `storage-rules`).
- Removing a peer removes the keys it rotates between too, whatever it is doing at that moment.
- Plain data and no process-wide state; nothing reads an environment variable, or a file unless
  you give the store a `Folder`.

## Installation

```bash
cargo add coqui-peer@0.0.0-alpha.1
```

| Feature | Adds | Needed for | Default |
| --- | --- | --- | --- |
| `serde` | `serde` | reading and writing `PeerId` and `Digest` as text, in the format you choose | off |
| `tokio` | `tokio` (`io-util`, `time`) | the `asynch` drivers and frame functions | off |
| `pin` | `spake2`, `hkdf`, `hmac`, `rand_core` | PIN pairing (`Pairing::pin`), `Random::os` | off |
| `coqui-transport` | `coqui-transport` | module `transport`: `PeerFrame`, and a `coqui-transport` channel as a `MessageTransport` | off |
| `folder` | `rustix`, on Android alone | `storage::Folder`: records in files | off |
| `storage-rules` | nothing | module `storage::rules`: the guarantees of `Storage` as a test | off |

Rust 1.89 or later. A default build depends on `coqui-builder` (`derive`), `data-encoding`, `sha1`, `sha2`, `subtle` and
`zeroize`.

## Quick start

The application says where identities and trust are kept, by implementing `storage::Storage`: a database, a phone's
key store, whatever it has. This crate keeps the rules.

```rust,no_run
use std::io;
use coqui_peer::storage::{Access, Storage, check_name};
use zeroize::Zeroizing;

/// The application's own table of records, keyed by name.
struct Records { /* a connection pool, a key store, ... */ }

impl Storage for Records {
    fn read(&self, name: &str) -> io::Result<Option<Zeroizing<Vec<u8>>>> {
        check_name(name)?;
        todo!("SELECT contents .. WHERE name = ?")
    }
    fn create(&self, name: &str, contents: &[u8], access: Access) -> io::Result<bool> {
        check_name(name)?;
        todo!("INSERT .. ON CONFLICT DO NOTHING: whether a row was added")
    }
    fn replace(&self, name: &str, contents: &[u8], access: Access) -> io::Result<()> {
        check_name(name)?;
        todo!("INSERT .. ON CONFLICT DO UPDATE")
    }
    fn take(&self, name: &str) -> io::Result<Option<Zeroizing<Vec<u8>>>> {
        check_name(name)?;
        todo!("DELETE .. WHERE name = ? RETURNING contents")
    }
    fn list(&self, section: &str) -> io::Result<Vec<String>> {
        check_name(section)?;
        todo!("the names that start with `section/`, without it")
    }
}

let store = coqui_peer::TrustStore::open(Records {});
```

`storage::rules::check` (feature `storage-rules`) runs every guarantee of the trait, races included, against it from a
test. One that processes share implements `lock` too. Two storages come with the crate: `storage::Memory`, and `storage::Folder` (feature `folder`), which keeps files.

Over any of them, record a peer that has proved its key, and let the operator accept it:

```rust
use coqui_peer::storage::Memory;
use coqui_peer::{KeyMaterial, PeerId, TrustStore};

let store = TrustStore::open(Memory::default());

// A method hands the store the peer's public key; the id is its SHA-256.
let key = KeyMaterial::new("example", "PUBLIC KEY", vec![0u8; 32])?;
store.record_waiting(&key, Some("192.0.2.7:4000".parse()?)); // only after the key proof
store.accept(&key.id())?;
assert!(store.is_accepted(&key.id()));

// An id from text, in any accepted spelling.
let pinned: PeerId =
    "sha256:66687aadf862bd776c8fc18b8e9f8e20089714856ee233b3902a591d0d5f2925".parse()?;
assert_eq!(pinned, key.id());
# Ok::<(), Box<dyn std::error::Error>>(())
```

In files, with the `folder` feature:

```rust,ignore (needs the folder feature)
let store = TrustStore::open(Folder::at("/var/lib/app/peers"));
```

Settings go in a builder, by name, and a `Partial` of a settings type fills them whole from a file:

```rust,no_run
use std::time::Duration;
use coqui_peer::storage::Memory;
use coqui_peer::{TrustStore, TrustStoreSettings, WaitingLimits, WhenFull};

let mut limits = WaitingLimits::default();
limits.per_source = 4;
let store = TrustStore::builder()
    .storage(Memory::default())
    .limits(limits)
    .when_full(WhenFull::ReplaceOldest)
    .record_interval(Duration::from_millis(500))
    .build()?;
// What differs from the defaults, named by key path, for the application to show.
for setting in store.non_defaults() {
    println!("{} = {} (default {})", setting.setting, setting.value, setting.default);
}
# let _ = TrustStoreSettings::default();
# Ok::<(), Box<dyn std::error::Error>>(())
```

`TrustStoreSettings`, `WaitingSettings`, `pair::PairingDeskSettings` and the option types they hold
derive `coqui_builder::Describe`: a `Partial` of one reads from TOML, JSON or the environment (`coqui-builder`'s
`serde` feature and `Env`), an absent key is its default and an unknown key is refused. `builder().fill(partial)`
takes one whole; the storage is not a key, it is the builder's `storage`.

Running a method's handshake over a stream, with a deadline:

```rust,ignore (needs a method crate, such as coqui-peer-tls)
let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
let established = coqui_peer::drive_stream_until(method.initiate()?, &mut socket, deadline)?;
let peer: PeerId = established.peer;        // verified
let channel = established.session;          // what the method produced
```

## API overview

| Module | Purpose |
| --- | --- |
| `coqui_peer` | `PeerId`, `Digest`; `TrustStore`, `WaitingQueue`, invitations and rotation; `KeyMaterial`; `Clock`, `Random`; the `Handshake` and `Method` traits, the drivers and the frame functions; `Error`. |
| `coqui_peer::pair` | Pairing by invitation, PIN or device flow: `Pairing`, `PairingJoiner`, `PairingResponder`, `PairingDesk` and their options. |
| `coqui_peer::asynch` | The drivers and frame functions over tokio streams and async message transports (`tokio`). |
| `coqui_peer::storage` | Where records are kept: the `Storage` trait, `Memory`, `Folder` (`folder`), `read_or_create` for a method crate's identity, and `rules` (`storage-rules`). |
| `coqui_peer::pem` | The PEM block format the store writes, with its header lines. |

## The key-proof contract

A peer is recorded as waiting only after it proved, inside the handshake, that it holds the
private key of the key it presented. A presented key proves nothing: public keys and
certificates are copied freely, and recording them unproven would let a stranger queue
somebody else's identity. Every method crate meets this contract; it is documented on
`TrustStore`.

## Development

```bash
cargo fmt --all --check
cargo clippy --all-targets --all-features -- -D warnings
cargo +1.89 clippy --all-targets --all-features -- -D warnings
cargo test --all-features
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features
cargo +nightly-2026-09-21 public-api --all-features -sss --color never | diff -u tools/public-api.txt -
```

### Releasing

This project follows [Semantic Versioning](https://semver.org/) and keeps a
[`CHANGELOG.md`](https://github.com/Boriken-Dev/coqui-peer/blob/main/CHANGELOG.md).
Pushing a tag matching `v*` runs the release workflow: the tests and a strict documentation
build gate a GitHub release, marked as a pre-release when the version has a `-` suffix. The
crate is published to crates.io with `cargo publish` by a maintainer.

## License

MPL-2.0; see [LICENSE](https://github.com/Boriken-Dev/coqui-peer/blob/main/LICENSE).
