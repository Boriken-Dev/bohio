# coqui-peer-tls

[![Version](https://img.shields.io/crates/v/coqui-peer-tls.svg)](https://crates.io/crates/coqui-peer-tls)
[![Rust version](https://img.shields.io/crates/msrv/coqui-peer-tls.svg)](https://crates.io/crates/coqui-peer-tls)
[![License: MPL-2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/Boriken-Dev/coqui-peer-tls/blob/main/LICENSE)
[![Docs](https://img.shields.io/docsrs/coqui-peer-tls)](https://docs.rs/coqui-peer-tls)
[![CI](https://img.shields.io/github/actions/workflow/status/Boriken-Dev/coqui-peer-tls/test.yml)](https://github.com/Boriken-Dev/coqui-peer-tls/actions/workflows/test.yml)

**Mutual-TLS identity between peers, with no RPC layer.** Each side has a self-issued
certificate and tells the other only its fingerprint; you get back an authenticated, encrypted
byte stream and the verified peer. This is the TLS method of
[`coqui-peer`](https://crates.io/crates/coqui-peer), which holds the peer id, the trust store
and the sans-IO handshake trait; this crate adds X.509 and rustls. See the
[documentation](https://boriken-dev.github.io/coqui-peer-tls/).

> **Status: alpha.** `0.0.0-alpha.1` is a pre-release: the API may change in any release
> before 1.0.

## Features

- **Certificate ids**: a certificate's id is `coqui-peer`'s `PeerId`, the SHA-256 of the
  certificate, written `sha256:<hex>`; SHA-384, SHA-512 and SHA-1 pins can be read.
- **Trust you choose**: pinned fingerprints, a CA with subject and SAN globs, both, or any
  certificate whose key the peer proves; a client can verify a server by the web PKI, with a
  CA bundle or the operating system's verifier, alone or beside pins.
- **Raw public keys**: opt in with `Policy::certificate`, and peers authenticate with a bare
  `SubjectPublicKeyInfo` (RFC 7250), pinned by its SHA-256 id, with no CA and no certificate
  lifetime in the decision.
- **Pairing**: an untrusted peer that proves its key is recorded as waiting in the trust store,
  and an operator accepts it by fingerprint; or two devices pair by an invitation, a PIN or a
  device flow on a connection of their own, bound to it by the TLS exporter.
- **Key rotation**: a peer announces its successor certificate; store-backed pins promote it
  once proven and retire the old one after a window you choose.
- **Policy**: `intermediate` by default (TLS 1.2 and 1.3), with `modern` (TLS 1.3 only) and
  `legacy` presets; settings that differ from the default are reported as data, never refused. A policy can carry an access control list,
  applied by address at the `ClientHello` and by fingerprint before the trust store.
- **Your own stack**: the rustls verifiers as values, configurations around a verifier of your
  own, per-connection configurations for quinn, and the identity's chain and key.
- **Streams**: blocking `dial` and `accept` over any `Read + Write`, async ones over tokio; the
  sans-IO `coqui-peer` method for message transports.
- **A refused client is told why**: a server reads a refused connection on before closing it, so
  that the alert is not lost to a reset, or gives the stream back.
- **Server TLS**: the server proves itself by certificate and the client authenticates inside
  the channel (browsers over `wss://` and WebTransport); short-lived identities for
  WebTransport's `serverCertificateHashes`.
- Nothing installs a process-wide crypto provider, and nothing reads a file or the environment
  unless you give it a path: an identity is a record of the storage you give.

## Installation

```bash
cargo add coqui-peer-tls@0.0.0-alpha.1
```

| Feature | Adds | Needed for | Default |
| --- | --- | --- | --- |
| `generate` | `rcgen`, `time` | `Identity::generate`, `Identity::builder`, `open_or_create` | off |
| `fields` | `x509-parser` | `CertificateFields`: a certificate's names, SANs (UPN included), serial and validity, as a map to pick identities from | off |
| `ca` | `fields`, `globset` | `Trust::Ca`, `Trust::PinnedOrCa`, `CaPolicy` | off |
| `tokio` | `tokio`, `tokio-rustls`, `coqui-peer/tokio` | module `asynch`: async dial, accept, pairing and rotation | off |
| `pin` | `coqui-peer/pin` | PIN pairing | off |
| `serde` | `serde`, `coqui-builder/serde`, `coqui-peer/serde` | `Policy` read through any serde format, the settings types filled from one into a `coqui_builder::Partial`, and `PeerId` as text | off |
| `acl` | `coqui-net-acl` | an access control list inside a `Policy` | off |
| `platform-roots` | `rustls-platform-verifier` | `Roots::platform`: servers verified by the operating system | off |
| `aws-lc` | rustls's aws-lc-rs provider (AWS-LC, built from C) | `crypto = "aws-lc"`: ML-KEM key exchange, ML-DSA, the `cnsa-2.0` profile | off |
| `fips` | `aws-lc` and rustls's `fips` (AWS-LC's FIPS module) | the `fips-140-3-validated` profile; global, see Development | off |

Rust 1.89 or later. A default build depends on `coqui-peer`, `coqui-builder` (the settings types'
description and the builders), `rustls` (0.23.27 or later, ring provider) and `rustls-webpki`, which rustls
already uses.

## Quick start

Dial a peer you pinned, with an identity of your storage:

```rust,no_run
use std::sync::Arc;
use coqui_peer::storage::Memory;
use coqui_peer_tls::{Alpn, ClientBuilder, Identity, Pins, Trust, dial};

let storage = Memory::default(); // your own `Storage`, or files: see "Keeping an identity"
let me = Identity::read(&storage, "identity.pem")?.ok_or("no identity yet")?;
let trust = Trust::Pinned(Pins::fixed([
    "sha256:630dcd2966c4336691125448bbb25b4ff412a49c732db2c8abc1b8581bd710dd".parse()?,
]));
let config = ClientBuilder::new()
    .server(trust)
    .identity(&me)
    .alpn([Alpn::try_from("my-protocol/1")?])
    .build()? // default policy: TLS 1.2 and 1.3
    .config;
let socket = std::net::TcpStream::connect("192.0.2.7:7000")?;
let (stream, peer) = dial(Arc::new(config), socket)?;
println!("connected to {}", peer.fingerprint);
# drop(stream);
# Ok::<(), Box<dyn std::error::Error>>(())
```

Dial a server with a CA-issued certificate, verified by the web PKI for its name:

```rust,no_run
use std::sync::Arc;
use coqui_peer_tls::{Alpn, ClientBuilder, Roots, Trust, dial_named};
use rustls::pki_types::ServerName;

let trust = Trust::Roots(Roots::bundle_file("/etc/ssl/certs/ca-certificates.crt"));
let config = ClientBuilder::new()
    .server(trust)
    .alpn([Alpn::try_from("my-protocol/1")?])
    .build()?
    .config;
let name = ServerName::try_from("example.com")?.to_owned();
let socket = std::net::TcpStream::connect("example.com:443")?;
let (stream, server) = dial_named(Arc::new(config), name, socket)?;
# drop((stream, server));
# Ok::<(), Box<dyn std::error::Error>>(())
```

Roots are a different trust model from pins: any server one of the roots issued a certificate
for the dialled name is trusted. The chain, the dates and the name are always checked.

## API overview

| Module | Purpose |
| --- | --- |
| `coqui_peer_tls` | `Identity`, `PeerIdentity`; `Trust`, `Pins`, `CaPolicy`, `Roots` and their verifiers; `Policy`; the configuration builders (`ServerBuilder`, `ClientBuilder`, `ClientAuth`, `ServerAuth`), `Built`, and `ServerConfigs` / `ConnectionConfig` for a configuration per connection; `dial`, `accept`, `Addressed` and their variants; `accept_or_return`, `Refused` and `Linger`; `Tls` and `TlsHandshake`; pairing over TLS; rotation; `PeerError`, `Refusal`; re-exports of `coqui-peer`'s ids and store and of `coqui_builder::NonDefault`; `Alpn`, `TlsSettings` and the builders' parts (`ServerParts`, `ClientParts`). |
| `coqui_peer_tls::prelude` | The setter traits of the settings types (`TlsSettingsSetters`, `PolicySetters`, `PairConfigSetters`, `LingerSetters`), for a builder in another crate that holds them. |
| `coqui_peer_tls::asynch` | Async dial, accept, pairing and rotation over tokio (`tokio`). |
| `coqui_peer_tls::pair` | `coqui-peer`'s pairing exchange, re-exported. |
| `coqui_peer_tls::acl` | `coqui-net-acl`, re-exported (`acl`). |

## Profiles and policy
`Policy::default()` is `intermediate` and works as it is. `Policy::modern()`, `intermediate()`
and `legacy()` are plain values; start from one and assign the public fields to change (`Policy`
is `#[non_exhaustive]`). `non_defaults()` lists every setting that differs from the default, as data
named by key (`waiting.per_source`): the places where the policy departs from the defaults
(`modern` reports `tls_versions`, `legacy` `pin_digests` and `require_ems`), and
`non_defaults_against(&base)` does the same against a base of your own. `ServerBuilder::build` and
`ClientBuilder::build` return the policy beside the configuration, and `Built::non_defaults()` lists
it. A builder's own `non_defaults()` is over `TlsSettings`, so its keys carry the `policy.` prefix
(`policy.tls_versions`) and `alpn` is listed when set. Nothing is printed.

| Field | `modern` | `intermediate` (default) | `legacy` |
| --- | --- | --- | --- |
| `tls_versions` | `1.3` | `1.2`, `1.3` | `1.2`, `1.3` |
| `cipher_suites`, `kx_groups` | all the provider has | same | same |
| `pin_digests` | sha256, sha384, sha512 | same | plus sha1 |
| `check_validity` | true | true | true |
| `allow_chain_when_pinned` | false | false | false |
| `allow_resumption` | false | false | false |
| `require_ems` | true | true | false |
| `waiting` (`per_source` / `total` / `rerecord`) | 16 / 1000 / 60 s | same | same |
| `acl` | none | none | none |
| `certificate` | `x509` | `x509` | `x509` |

Allowing TLS 1.2 costs nothing between peers that speak 1.3: they negotiate 1.3, and TLS 1.3's
downgrade protection keeps an attacker from forcing 1.2; every 1.2 suite offered is ECDHE with
an AEAD cipher, and the extended master secret is required. `modern` refuses peers that speak
only 1.2; choose it to keep client certificates from passive observers (TLS 1.2 sends them
unencrypted) when such peers exist. `legacy` adds SHA-1 pins and TLS 1.2 without the extended
master secret; a peer that cannot take a TLS 1.3 `ClientHello` at all is served by
`tls_versions = ["1.2"]`.

### Raw public keys

`Policy::certificate` is `x509` in every preset. Set it to `CertificateType::RawPublicKey` (text
`raw_public_key`) and the peers of every configuration built under the policy send their
`SubjectPublicKeyInfo` instead of a certificate, negotiated with the `server_certificate_type` and
`client_certificate_type` extensions of RFC 7250:

```rust,no_run
use coqui_peer_tls::{CertificateType, Identity, Pins, Policy, Trust};
# fn demo(peer: &Identity) {
let mut policy = Policy::modern();
policy.certificate = CertificateType::RawPublicKey;
// A peer is pinned by the id of its key, not of its certificate.
let trust = Trust::Pinned(Pins::fixed([peer.public_key_fingerprint()]));
# let _ = (policy, trust);
# }
```

- An identity is still a certificate and its key; only the key is sent, so the certificate's dates
  and names are not looked at (`check_validity` and `allow_chain_when_pinned` have nothing to decide).
- Only pinned trust and `AnyWithKeyProof` apply: a trust that needs a chain or a name (roots, a CA)
  is a `PeerError::Policy`. A store records a stranger that proved its key as `PUBLIC KEY` material
  and accepts it by id as it does a certificate; pairing and rotation (`announce_as`) follow the policy.
- rustls verifies raw keys in TLS 1.3 only, so TLS 1.3 is what is offered; a policy without it is a
  `PeerError::Policy`.
- The cipher profiles bound the key through the signature schemes they verify, as for a
  certificate: `cnsa-1.0` takes an ECDSA P-384 key, `cnsa-2.0` an ML-DSA-87 one (`aws-lc`).
- rustls offers one type per configuration, so an X.509 peer and a raw-key peer refuse each
  other, the side that finds out with `Refusal::CertificateType`. A server for both picks its
  configuration from the hello with `offers_raw_public_key`.

### Cipher profiles

Apart from the versions, a policy lists the algorithm profiles it allows
(`cipher_profiles`, default `["mozilla"]`) and the provider that runs them (`crypto`, `ring` or,
with the `aws-lc` feature, `aws-lc`). What is offered is the union of the allowed profiles in
the order of the first listed, narrowed to the versions, the provider and any `cipher_suites` /
`kx_groups` list; a version left with no suite is dropped. Each profile is named for exactly
what it claims:

| Profile | What it is |
| --- | --- |
| `mozilla` | Mozilla's server-side TLS guideline 6.0, intermediate. The default. |
| `fips-140-3-compliant` | FIPS 140-3 approved algorithm selection; not a validated module. |
| `fips-140-2-compliant` | The same without the ML-KEM groups, which only a 140-3 module can have approved; not a validated module. Every FIPS 140-2 certificate is on the CMVP Historical List since September 2026. |
| `fips-140-3-validated` | AWS-LC's FIPS module; validated only as its CMVP certificate and tested operating environments state. Needs the `fips` feature; a configuration rustls does not report FIPS is refused. |
| `cnsa-1.0` | CNSSP 15 / RFC 9151 as far as rustls goes: AES-256-GCM, P-384, SHA-384. |
| `cnsa-2.0` | CNSA 2.0 (ML-KEM-1024, ML-DSA-87, AES-256) in the shape of draft-becker-cnsa2-tls-profile-05; needs `crypto = "aws-lc"`. |

The CNSA profiles need a P-384 or ML-DSA-87 identity (or RSA 3072+ of your own): a generated
identity is P-256 unless `Identity::builder().key_algorithm(KeyAlgorithm::P384)` (or `MlDsa87`, with
`aws-lc`) says otherwise. The crate's API header lists every algorithm and what each profile does
not meet.

Session resumption is off in every preset: rustls does not check the peer's certificate again
on a resumed session, so a peer removed from the trust store could reconnect on a session it
held. TLS 1.0, 1.1 and non-AEAD suites cannot be offered; MD5 pins are never accepted.

```rust,no_run
use coqui_peer::storage::Memory;
use coqui_peer_tls::{Alpn, ClientAuth, Digest, Identity, Policy, ServerBuilder, Trust};

let storage = Memory::default(); // or your own
let identity = Identity::read(&storage, "identity.pem")?.ok_or("no identity yet")?;
let mut policy = Policy::default();
policy.pin_digests.push(Digest::Sha1);
policy.waiting.per_source = 4;
let built = ServerBuilder::new()
    .identity(&identity)
    .client_auth(ClientAuth::Required(Trust::AnyWithKeyProof))
    .alpn([Alpn::try_from("my-protocol/1")?])
    .policy(policy)
    .build()?;
for setting in built.non_defaults() {
    eprintln!("{} = {} (default: {})", setting.setting, setting.value, setting.default);
}
# Ok::<(), Box<dyn std::error::Error>>(())
```

## Building configurations

One builder per configuration, the settings named for what they are, then `build()`:

| To get | Write |
| --- | --- |
| a server that requires a pinned or CA-trusted client | `ServerBuilder::new().identity(&identity).client_auth(ClientAuth::Required(trust))` |
| a server that asks for no client certificate | `ServerBuilder::new().identity(&identity).client_auth(ClientAuth::None)` |
| a server whose clients a verifier of your own decides | `ServerBuilder::new().identity(&identity).client_auth(ClientAuth::Verifier(verifier))` |
| a client | `ClientBuilder::new().server(trust)`, with `.identity(&me)` to present a certificate |
| a client verified by a verifier of your own | `ClientBuilder::new().server(ServerAuth::Verifier(verifier))` |
| a server configuration per connection (quinn) | `ServerBuilder::new()...configs()` |
| a server's client verifier for one connection | `PeerClientVerifier::builder(&trust).policy(p).addresses(source, local).build()` |
| a client's server verifier | `PeerServerVerifier::new(&trust, &policy)` |
| a stream that cannot name its addresses | `accept(config, Addressed::new(io, source).local(local))` |
| a pairing configuration | `PairConfig::default()`, then assign `alpn`, `timeout`, `linger` or `policy` |
| a generated identity with a validity window | `Identity::builder().valid_for(..).generate()`, or `.not_before(..).not_after(..)` |
| a generated identity with another key | `Identity::builder().key_algorithm(KeyAlgorithm::P384).generate()`; `MlDsa87` with `aws-lc` |

Each configuration builder has `.alpn(..)` and `.policy(..)` (the keys of `TlsSettings`, set by name),
and `.fill(Partial<TlsSettings>)` and `.fill_from(&mut source)` for a file or the environment; the last
write of a key wins, whichever way it was written. `build()` returns `Result<_, BuildError<PeerError>>`:
`Missing` names an input not given (the identity, the client authentication, the server
verification), `Failed` holds the `PeerError`. Builders are not `Clone`. A builder from another crate
that holds `TlsSettings` takes its setters from `coqui_peer_tls::prelude`.

## Settings as data

The builders' settings are one type, `TlsSettings { alpn, policy }`, and `PairConfig` is its own
plain-data type. `TlsSettings`, `Policy` and `PairConfig` derive `coqui_builder::Describe`, with
defaults that are the real ones, so a file names only what differs from the intermediate preset,
and an unknown key is refused. `alpn` entries are `Alpn`s: text of 1 to 255 bytes (a protocol name
that is not UTF-8 cannot be held; `Alpn` converts from `&str` and from UTF-8 `&[u8]`). With `serde` on
`coqui-builder`, a `Partial` reads TOML, JSON and the other serde formats into them:

```toml
alpn = ["my-protocol/1"]

[policy]
tls_versions = ["1.2", "1.3"]
cipher_profiles = ["mozilla"]   # allowed algorithm profiles
crypto = "ring"                 # or "aws-lc", with the `aws-lc` feature
pin_digests = ["sha256", "sha384", "sha512"]
allow_resumption = false
require_ems = true

[policy.waiting]
per_source = 16
total = 1000
rerecord = "60s"               # a duration: 60, "30s", "250ms", "1.5h"

[policy.acl]                    # optional, with the `acl` feature; see coqui-net-acl
default = "deny"

[[policy.acl.rule]]
action = "permit"
source = "10.9.0.0/16"
destination = "10.6.20.5"
```

```rust,ignore
let settings = toml::from_str::<Partial<TlsSettings>>(text)?.build()?;
let built = ServerBuilder::new()
    .identity(&identity)
    .client_auth(ClientAuth::None)
    .fill(Partial::from(settings))
    .build()?;
```

With `serde`, `Policy` also implements `Deserialize` over the same form (it is never written). A
consumer with its own default profile reads a document over it with `Policy::deserialize_over`,
which merges the document into the base key by key, a table such as `waiting` included, and makes
an access list's fingerprints canonical. Committed examples for
every preset are in the repository's `tests/vectors/policy/`.

## Keeping an identity

The application says where an identity is kept, by giving a `coqui_peer::storage::Storage`: its own
database or key store, memory, or files with `Folder` (coqui-peer's feature `folder`, which this crate
leaves off). The record is PEM: the certificate, then its key.

```rust
use coqui_peer::storage::Memory;
use coqui_peer_tls::Identity;

# #[cfg(feature = "generate")] {
let storage = Memory::default(); // or `Folder::at(state_directory)`, or your own
let identity = Identity::open_or_create(&storage, "identity.pem")?; // made the first time
assert!(!Identity::generate()?.create(&storage, "identity.pem")?); // a record is never replaced
assert_eq!(Identity::read(&storage, "identity.pem")?.unwrap().fingerprint(), identity.fingerprint());
# }
# Ok::<(), coqui_peer_tls::PeerError>(())
```

## A refused client

In TLS 1.3 a client has finished its handshake, and may have written, before the server judges its
certificate. A socket closed with those bytes unread resets the connection, and on Windows the
reset throws away the alert that says why. So `accept`, `accept_with` and the pairing functions
read a connection they refused on before they drop it: they end the sending half, then read until
the client closes, 1 second has passed or 64 KiB arrived (`Linger`). A client that behaves closes
once it has read the alert, after one round trip; one that does not holds the call for that
second, so a server for many strangers runs each connection on a thread or task of its own, or
takes the stream back and lingers elsewhere:

```rust,no_run
use std::net::TcpListener;
use std::sync::Arc;
use std::thread;
use coqui_peer_tls::{Linger, accept_or_return};

# fn demo(listener: TcpListener, config: Arc<rustls::ServerConfig>) -> std::io::Result<()> {
let (socket, _) = listener.accept()?;
match accept_or_return(config, socket) {
    Ok((_stream, peer)) => println!("accepted {}", peer.fingerprint),
    // `refused.error` says why; `refused.stream` is the caller's, not closed yet.
    Err(refused) => {
        thread::spawn(move || refused.linger(Linger::default()));
    }
}
# Ok(())
# }
```

- `asynch::accept_or_return` and `asynch::accept_with_or_return` are the async forms, with
  `asynch::Refused`. Async lingering uses the runtime's timer (`enable_time`), in `asynch::accept`,
  `accept_with` and `asynch::linger` too.
- The blocking functions linger on a stream that can end its sending half and bound a read
  (`PeerAddr::half_close`): a `TcpStream`, or an `Addressed` one made `with_half_close()`. Any
  other stream is dropped at once, and on Windows its peer may read a reset.
- `Linger::NONE` drops at once. A pairing's limits are `PairConfig::linger`, which never outlasts
  what is left of its `timeout`.
- A host that drives the handshake itself (`TlsHandshake`, rustls or tokio-rustls) keeps its stream:
  it sends the alert, then gives the stream to `linger(stream, Linger::default())`, or
  `asynch::linger`, which ends it the same way. That is for after an alert or a refusal was sent,
  never after the transport failed or the other side sent the alert: then it drops the stream.

## Access control

A policy's access control list (feature `acl`) is applied by every server configuration built
under it: by address when the `ClientHello` arrives, before any certificate is sent, and by the
client certificate's fingerprint before the trust store is consulted, so a denied client is
never recorded as waiting. Fingerprint rules may be written in any spelling a `PeerId` parses.
The refusals are `Refusal::AddressDenied`, `PeerDenied` and `AddressUnknown`. For quinn,
`ServerBuilder::configs` gives `ServerConfigs`, which builds a configuration per connection from its addresses, sharing one session
cache, and keeps the refusal its handshake ended with (`ConnectionConfig::refusal`), since
quinn reports only the alert; `PeerClientVerifier::builder` with `addresses` is the verifier alone, and
`Policy::admits_address` decides before the handshake. Under optional client authentication a
rule naming a fingerprint never admits a client.

## Limits

- A waiting entry is recorded only after the peer proves it holds the certificate's key. Each
  entry stores the address the handshake came from, and the per-source caps
  (`waiting.per_source`, `waiting.rerecord`) apply per IPv4 address or per IPv6 /64.
- Not provided: a handshake probe, a helper for reading and writing one connection from two
  threads, and QUIC datagrams.

## Development

```bash
ALL=generate,ca,tokio,pin,serde,acl,platform-roots,fields,aws-lc   # every feature but fips
cargo fmt --all --check
cargo clippy --all-targets --features $ALL -- -D warnings
cargo +1.89 clippy --all-targets --features $ALL -- -D warnings
cargo test --features $ALL
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --features $ALL
cargo +nightly-2026-09-21 public-api --features $ALL -sss --color never | diff -u tools/public-api.txt -
cargo test --features fips          # needs CMake and Go
```

`aws-lc` builds AWS-LC from C (a C compiler; clang on Windows ARM64). `fips` builds AWS-LC's
FIPS module (aws-lc-fips-sys: CMake and Go, and on Windows bindgen with libclang, NASM and
Ninja) and has global effect: rustls's `fips` feature changes defaults for every crate in the
build. If bindgen fails with `ParseQuote is not implemented for syn::File`, cargo paired bindgen
0.73 with prettyplease 0.3; `cargo update -p prettyplease --precise 0.2.37` fixes the lockfile.
The `fips` feature adds no item to the API, so the snapshot is taken without it.

### Releasing

This project follows [Semantic Versioning](https://semver.org/) and keeps a
[`CHANGELOG.md`](https://github.com/Boriken-Dev/coqui-peer-tls/blob/main/CHANGELOG.md).
Pushing a tag matching `v*` runs the release workflow: the tests and a strict documentation
build gate a GitHub release, marked as a pre-release when the version has a `-` suffix. The
crate is published to crates.io with `cargo publish` by a maintainer, after `coqui-net-acl` and
`coqui-peer`.

## License

MPL-2.0; see [LICENSE](https://github.com/Boriken-Dev/coqui-peer-tls/blob/main/LICENSE).
