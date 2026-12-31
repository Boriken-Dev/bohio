# bohio-telnet

[![Version](https://img.shields.io/crates/v/bohio-telnet.svg)](https://crates.io/crates/bohio-telnet)
[![Rust version](https://img.shields.io/crates/msrv/bohio-telnet.svg)](https://crates.io/crates/bohio-telnet)
[![License: MPL-2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/Boriken-Dev/bohio/blob/main/LICENSE)
[![Docs](https://img.shields.io/docsrs/bohio-telnet)](https://boriken-dev.github.io/bohio/rust/bohio_telnet/)
[![CI](https://img.shields.io/github/actions/workflow/status/Boriken-Dev/bohio/test.yml)](https://github.com/Boriken-Dev/bohio/actions/workflows/test.yml)

Terminal providers for [Bohío](https://github.com/Boriken-Dev/bohio): **a machine that speaks telnet, and a serial line behind a
server on the network**.
Documentation: <https://boriken-dev.github.io/bohio/rust/bohio_telnet/>.

## Features

- `telnet`: the console of a switch, a controller or an old system, told the terminal's type and size.
- `rfc2217`: a serial port of a port server, set as the settings say (RFC 2217).
- `serial-tcp`: a serial line a server passes on as its bytes alone.
- Nothing of this is encrypted and nothing proves who the other side is.

## Installation

```text
cargo add bohio-telnet --git https://github.com/Boriken-Dev/bohio
```

| Item | Purpose |
| --- | --- |
| the `telnet` provider | a `bohio_terminal` source over telnet |
| the `rfc2217` provider | a `bohio_terminal` source: a port server's serial line, set up as asked |
| the `serial-tcp` provider | a `bohio_terminal` source: a serial line as bytes over TCP |

`providers/telnet/AGENTS.md` is the API header and lists every key.

The `bohio` program does not build them in: a node loads `bohio-telnet-plugin` as a library (`[providers] paths`), and a program
links this crate.

## Quick start

```toml
[source.switch]
provider = "telnet"
host = "192.0.2.40"

[source.console]
provider = "rfc2217"
host = "ports.example"
port = 2217
baud_rate = 115200
parity = "none"

[source.board]
provider = "serial-tcp"
host = "192.0.2.41"
port = 7003

[access]
terminal = ["native", "switch", "console", "board"]
```

## API overview

`Telnet`, `Rfc2217` and `SerialTcp` are the sources, each made from its settings with `try_from`; `TelnetConfig`,
`Rfc2217Config` and `SerialTcpConfig` are the settings. There is no login of the provider's own: the far end asks in the terminal.
What is typed, a password included, can be read and changed by whoever is on the way.

Each of the three takes `connect_to = "HOST:PORT"`, dialled in place of `host` and `port` (a forwarded port, a relay).

## Development

```text
cargo fmt --all --check
cargo clippy -p bohio-telnet --all-targets -- -D warnings
cargo test -p bohio-telnet
RUSTDOCFLAGS="-D warnings" cargo doc -p bohio-telnet --no-deps
```

### Releasing

Nothing is published to a registry: the workspace depends on git revisions, and a `v*` tag of the repository builds the release
archives.

## License

MPL-2.0.
