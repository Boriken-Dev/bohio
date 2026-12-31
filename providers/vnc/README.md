# bohio-vnc

[![Version](https://img.shields.io/crates/v/bohio-vnc.svg)](https://crates.io/crates/bohio-vnc)
[![Rust version](https://img.shields.io/crates/msrv/bohio-vnc.svg)](https://crates.io/crates/bohio-vnc)
[![License: MPL-2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/Boriken-Dev/bohio/blob/main/LICENSE)
[![Docs](https://img.shields.io/docsrs/bohio-vnc)](https://boriken-dev.github.io/bohio/rust/bohio_vnc/)
[![CI](https://img.shields.io/github/actions/workflow/status/Boriken-Dev/bohio/test.yml)](https://github.com/Boriken-Dev/bohio/actions/workflows/test.yml)

Desktop providers for [Bohío](https://github.com/Boriken-Dev/bohio): **a machine that speaks VNC, and the console of a Dell
server** through its iDRAC.
Documentation: <https://boriken-dev.github.io/bohio/rust/bohio_vnc/>.

## Features

- `vnc`: the screen, keyboard and pointer, clipboard, resize and, from a virtual machine's server, sound.
- `idrac`: a server's console, without the controller's web page.
- The server's key or certificate is asked about before any password.
- A connection that is not encrypted says so.

## Installation

```text
cargo add bohio-vnc --git https://github.com/Boriken-Dev/bohio
```

| Item | Purpose |
| --- | --- |
| the `vnc` provider | a `bohio_desktop` source over VNC (RFB) |
| the `idrac` provider | a `bohio_desktop` source: a Dell server's console |
| `open_over` | a VNC session over a stream another protocol gives, for a provider |

`providers/vnc/AGENTS.md` is the API header and lists every key.

The `bohio` program does not build them in: a node loads `bohio-vnc-plugin` as a library (`[providers] paths`), and a program
links this crate.

## Quick start

```toml
[source.lab]
provider = "vnc"
host = "192.0.2.10"
# connect_to = "127.0.0.1:5901"             # dialled in place of `host`, which the machine is still known by
# web_path = "/websockify"                  # where a web server carries the screen in a WebSocket
password = "file:/etc/bohio/lab.password"   # left out for a server that asks for none
fingerprint = "sha256:..."                  # needed where the server shows a key or certificate nothing vouches for

[access]
desktop = ["native", "lab"]
```

## API overview

`Vnc` and `Idrac` are the sources, each made from its settings with `try_from`; `open_over` opens a session on a stream that
is already there. A password comes from the settings, or is asked for by a program that opens with `open_with` and an `Asker`. A
node opens a desktop without anybody to ask, so there `vnc` needs `password` where the server wants one, and `idrac` needs `user` and
`password`.

## Development

```text
cargo fmt --all --check
cargo clippy -p bohio-vnc --all-targets -- -D warnings
cargo test -p bohio-vnc
RUSTDOCFLAGS="-D warnings" cargo doc -p bohio-vnc --no-deps
```

### Releasing

Nothing is published to a registry: the workspace depends on git revisions, and a `v*` tag of the repository builds the release
archives.

## License

MPL-2.0.
