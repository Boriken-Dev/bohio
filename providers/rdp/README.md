# bohio-rdp

[![Version](https://img.shields.io/crates/v/bohio-rdp.svg)](https://crates.io/crates/bohio-rdp)
[![Rust version](https://img.shields.io/crates/msrv/bohio-rdp.svg)](https://crates.io/crates/bohio-rdp)
[![License: MPL-2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/Boriken-Dev/bohio/blob/main/LICENSE)
[![Docs](https://img.shields.io/docsrs/bohio-rdp)](https://boriken-dev.github.io/bohio/rust/bohio_rdp/)
[![CI](https://img.shields.io/github/actions/workflow/status/Boriken-Dev/bohio/test.yml)](https://github.com/Boriken-Dev/bohio/actions/workflows/test.yml)

A desktop provider for [Bohío](https://github.com/Boriken-Dev/bohio): **a machine that speaks RDP**, the desktop of Windows.
Documentation: <https://boriken-dev.github.io/bohio/rust/bohio_rdp/>.

## Features

- The screen, keyboard and pointer, the clipboard as text, and the machine's sound when asked for.
- The picture through the graphics pipeline of Windows, without H.264.
- TLS with network level authentication; an unknown certificate is asked about before the password.
- NTLM or Kerberos.
- A Microsoft client's `rdp://` link can be read into settings.

## Installation

```text
cargo add bohio-rdp --git https://github.com/Boriken-Dev/bohio
```

| Item | Purpose |
| --- | --- |
| the `rdp` provider | a `bohio_desktop` source over RDP |
| the `graphics` setting | `true` by default; `false` turns the graphics pipeline off for a server that draws wrongly with it |

`providers/rdp/AGENTS.md` is the API header and lists every key.

The `bohio` program does not build it in: a node loads `bohio-rdp-plugin` as a library (`[providers] paths`), and a program
links this crate.

## Quick start

```toml
[source.windows]
provider = "rdp"
host = "192.0.2.30"
# connect_to = "127.0.0.1:3390"   # dialled in place of `host`, which the certificate is still checked against
user = 'OFFICE\bohio'
password = "file:/etc/bohio/rdp.password"
fingerprint = "sha256:..."     # or a certificate an authority vouches for

[access]
desktop = ["native", "windows"]
```

## API overview

`Rdp` is the source, made from an `RdpConfig` with `try_from`; `RdpConfig::at` gives the settings of a machine, and
`RdpConfig::from_link` reads them from a client's link. A program that opens with `open_with` and an `Asker` is asked for what the
settings lack; a node asks nobody, so its settings name the user, the password and a certificate that is trusted. Needs Rust 1.94.

## Development

```text
cargo fmt --all --check
cargo clippy -p bohio-rdp --all-targets -- -D warnings
cargo test -p bohio-rdp
RUSTDOCFLAGS="-D warnings" cargo doc -p bohio-rdp --no-deps
```

### Releasing

Nothing is published to a registry: the workspace depends on git revisions, and a `v*` tag of the repository builds the release
archives.

## License

MPL-2.0.
