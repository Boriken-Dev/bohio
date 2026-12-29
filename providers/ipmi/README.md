# bohio-ipmi

[![Version](https://img.shields.io/crates/v/bohio-ipmi.svg)](https://crates.io/crates/bohio-ipmi)
[![Rust version](https://img.shields.io/crates/msrv/bohio-ipmi.svg)](https://crates.io/crates/bohio-ipmi)
[![License: MPL-2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/Boriken-Dev/bohio/blob/main/LICENSE)
[![Docs](https://img.shields.io/docsrs/bohio-ipmi)](https://boriken-dev.github.io/bohio/rust/bohio_ipmi/)
[![CI](https://img.shields.io/github/actions/workflow/status/Boriken-Dev/bohio/test.yml)](https://github.com/Boriken-Dev/bohio/actions/workflows/test.yml)

A provider for [Bohío](https://github.com/Boriken-Dev/bohio): **a server's management controller over IPMI 2.0**: the serial
console over the LAN, and the server's power.
Documentation: <https://boriken-dev.github.io/bohio/rust/bohio_ipmi/>.

## Features

- A terminal source: the server's serial line (firmware, boot loader, and the system once set to use that line).
- A power source: status, on, off, soft off, power cycle and reset.
- RMCP+ with cipher suite 17 or 3: both sides prove they know the password, and everything after is signed and encrypted.
- A console somebody else holds is not taken from them.

## Installation

```text
cargo add bohio-ipmi --git https://github.com/Boriken-Dev/bohio
```

| Item | Purpose |
| --- | --- |
| the `ipmi` provider | a `bohio_terminal` and a `bohio_power` source for one controller |

`providers/ipmi/AGENTS.md` is the API header and lists every key.

The `bohio` program does not build it in: a node loads `bohio-ipmi-plugin` as a library (`[providers] paths`), and a program
links this crate.

## Quick start

```toml
[source.bmc]
provider = "ipmi"
host = "192.0.2.20"            # the controller, not the server
user = "operator"
password = "file:/etc/bohio/bmc.password"

[access]
terminal = ["native", "bmc"]
power = ["bmc"]
```

## API overview

`Ipmi` is both sources, made from an `IpmiConfig` with `try_from`; `Privilege` is what the session asks the controller for.
The terminal asks for a user or password the settings lack, where somebody can be asked; the power source asks nobody, so its settings
name both. IPMI over LAN has to be switched on in the controller, and a BMC key (`KG`) is not supported.

## Development

```text
cargo fmt --all --check
cargo clippy -p bohio-ipmi --all-targets -- -D warnings
cargo test -p bohio-ipmi
RUSTDOCFLAGS="-D warnings" cargo doc -p bohio-ipmi --no-deps
```

### Releasing

Nothing is published to a registry: the workspace depends on git revisions, and a `v*` tag of the repository builds the release
archives.

## License

MPL-2.0.
