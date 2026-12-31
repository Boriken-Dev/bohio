# guacara-link

[![Version](https://img.shields.io/badge/version-planned-lightgrey.svg)](https://github.com/Boriken-Dev/guacara/blob/main/CHANGELOG.md#unreleased)
[![Rust version](https://img.shields.io/badge/rust-1.89%2B-blue.svg)](https://github.com/Boriken-Dev/guacara/blob/main/Cargo.toml)
[![License: MPL-2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/Boriken-Dev/guacara/blob/main/LICENSE)
[![CI](https://img.shields.io/github/actions/workflow/status/Boriken-Dev/guacara/test.yml)](https://github.com/Boriken-Dev/guacara/actions/workflows/test.yml)

The link between two Guácaras: **two machines paired once by a PIN, a connection each proves its key on, and two
protocols over it**. It carries requests and answers; what a machine may use is decided by whoever implements `Serving`
(`guacara::peers` is that).

## Features

- One identity a machine, made on first use, and pairing by a PIN a person types at the other machine.
- `ssh-agent/1`: messages of the SSH agent protocol, so a key signs at the machine that holds it.
- `guacara-secrets/1`: list, look and read, as Guatiao values of `guacara-api`'s own models.
- Every question is decided from the key the link proved, for every request, and once a second while one runs.
- Limits on both sides: 256 KiB a request, 1 MiB an answer, 8 requests a link, 4 links a peer, 32 links in all, 150
  seconds for an answer.
- A connection that has proved no key takes no peer's place: 16 at once beside the links, 4 from one address, 5 seconds
  each, and a newcomer ends the oldest.
- A PIN takes one guess. A wrong one, which may be a stranger's, shows another PIN, three in all, and then the pairing
  ends and says so.
- The link is [cabuya](https://github.com/Boriken-Dev/cabuya)'s: a Noise session, sealed end to end, over TCP, a pipe or
  socket of this computer, a WebSocket, WebTransport or a serial line. An address says which: `box:7722`,
  `wss://box.example.org/guacara`, `webtransport://box:7722`, `serial://COM3`.

## Installation

```bash
cargo add guacara-link --git https://github.com/Boriken-Dev/guacara
```

| Feature | Default | Adds |
| --- | --- | --- |
| `web` | no | `ws://`, `wss://` and `webtransport://` |
| `serial` | no | `serial://`, one link at a time |

A workspace that builds it needs the same `[patch.crates-io]` line for `coqui-peer` as this
repository's root manifest, so that a `PeerId` is one type.

## Quick start

```rust
use std::sync::{Arc, atomic::AtomicBool};
use guacara_api::guatiao::Value;
use guacara_link::{Asking, Asks as _, Identity, Link, PeerId, Protocol, Serving, pipe, serve_link};

struct Echo(PeerId);

impl Serving for Echo {
    fn admits(&self, peer: &PeerId) -> bool { *peer == self.0 }
    fn grants(&self, _: &PeerId, protocol: Protocol) -> bool { protocol == Protocol::SshAgent }
    fn ssh_agent(&self, _: &PeerId, request: &[u8]) -> Vec<u8> { request.to_vec() }
    fn secrets(&self, _: &PeerId, _: Asking) -> Option<Value> { None }
}

# fn main() -> Result<(), guacara_link::Error> {
let (here, there) = (Identity::generate()?, Identity::generate()?);
let (near, far) = pipe()?;                      // in memory; `Link::dial` and `serve` are the same over an address
let served = here.clone();
let serving: Arc<dyn Serving> = Arc::new(Echo(there.peer_id()));
std::thread::spawn(move || serve_link(far, None, &served, &serving, &AtomicBool::new(false)));

let link = Link::over(near, &there, here.peer_id())?;
assert_eq!(**link.request(Protocol::SshAgent, b"hello", None)?, *b"hello");
# Ok(())
# }
```

## API overview

| Item | Purpose |
| --- | --- |
| `Identity`, `PeerId` | this machine's key, and what a machine is known by |
| `pair_answer`, `pair_join`, `Shown` | pairing: show a PIN and wait; type it |
| `pair_answer_over`, `pair_join_over` | the same over connections your program made |
| `Route`, `Listener`, `Listening` | where a machine is, and where this one listens |
| `Link`, `Dialer` | ask a machine; ask it again after a link ended |
| `Serving`, `serve`, `serve_link` | answer machines |
| `Protocol`, `Asking` | what is carried |
| `pipe`, `Wire` | a connection in memory, for tests |
| `Error` | why a link was not made or did not answer |

## Development

```bash
cargo test -p guacara-link
```

### Releasing

Nothing is published yet.

## License

[MPL-2.0](https://github.com/Boriken-Dev/guacara/blob/main/LICENSE).
