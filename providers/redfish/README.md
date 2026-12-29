# bohio-redfish

[![Version](https://img.shields.io/crates/v/bohio-redfish.svg)](https://crates.io/crates/bohio-redfish)
[![Rust version](https://img.shields.io/crates/msrv/bohio-redfish.svg)](https://crates.io/crates/bohio-redfish)
[![License: MPL-2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/Boriken-Dev/bohio/blob/main/LICENSE)
[![Docs](https://img.shields.io/docsrs/bohio-redfish)](https://boriken-dev.github.io/bohio/rust/bohio_redfish/)
[![CI](https://img.shields.io/github/actions/workflow/status/Boriken-Dev/bohio/test.yml)](https://github.com/Boriken-Dev/bohio/actions/workflows/test.yml)

Sources for [Bohío](https://github.com/Boriken-Dev/bohio): **the servers behind a management controller that speaks Redfish**
(DMTF DSP0266): what it manages, their power and their virtual media.
Documentation: <https://boriken-dev.github.io/bohio/rust/bohio_redfish/>.

## Features

- Discovery: the systems a controller manages, and for a Dell how to open its consoles.
- Power: what the system's reset action allows.
- Media: show an image the controller fetches from a URL, and eject it.
- HTTPS only; an unknown certificate is asked about before any password.

## Installation

```text
cargo add bohio-redfish --git https://github.com/Boriken-Dev/bohio
```

| Item | Purpose |
| --- | --- |
| the `redfish` provider | a `bohio_discovery`, `bohio_power` and `bohio_media` source for one controller |

`providers/redfish/AGENTS.md` is the API header and lists every key.

The `bohio` program does not build it in: a node loads `bohio-redfish-plugin` as a library (`[providers] paths`), and a program
links this crate.

## Quick start

```toml
[source.bmc]
provider = "redfish"
host = "192.0.2.20"            # the controller, not the server
user = "operator"
password = "file:/etc/bohio/bmc.password"
fingerprint = "sha256:..."     # or a certificate an authority vouches for

[access]
power = ["bmc"]
media = ["bmc"]
```

## API overview

`Redfish` is all three sources, made from a `RedfishConfig` with `try_from`. A node carries the power and media sources; a
search is for a program that links the crate. Power and media ask nobody: the settings name the account, and the certificate is
vouched for or pinned by `fingerprint`.

## Development

```text
cargo fmt --all --check
cargo clippy -p bohio-redfish --all-targets -- -D warnings
cargo test -p bohio-redfish
RUSTDOCFLAGS="-D warnings" cargo doc -p bohio-redfish --no-deps
```

### Releasing

Nothing is published to a registry: the workspace depends on git revisions, and a `v*` tag of the repository builds the release
archives.

## License

MPL-2.0.
