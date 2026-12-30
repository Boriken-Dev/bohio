# bohio-nt

[![Version](https://img.shields.io/crates/v/bohio-nt.svg)](https://crates.io/crates/bohio-nt)
[![Rust version](https://img.shields.io/crates/msrv/bohio-nt.svg)](https://crates.io/crates/bohio-nt)
[![License: MPL-2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/Boriken-Dev/bohio/blob/main/LICENSE)
[![Docs](https://img.shields.io/docsrs/bohio-nt)](https://boriken-dev.github.io/bohio/rust/bohio_nt/)
[![CI](https://img.shields.io/github/actions/workflow/status/Boriken-Dev/bohio/test.yml)](https://github.com/Boriken-Dev/bohio/actions/workflows/test.yml)

A provider for [Bohío](https://github.com/Boriken-Dev/bohio): **one Windows machine as one source**, with one address and one account,
and nothing of Bohío installed on it. Documentation: <https://boriken-dev.github.io/bohio/rust/bohio_nt/>.

## Features

- The desktop over RDP, programs and a PowerShell prompt over WinRM, files over SMB, restart and shut down.
- One password for all of them, from a secret reference or asked once. Once the machine refuses it, no part sends it again.
- Each part has its own table for its own settings and can be turned off. A part the machine does not offer says why; the others work.
- Several shares can be the top folders of one files source.

## Installation

```text
cargo add bohio-nt --git https://github.com/Boriken-Dev/bohio
```

It needs Rust 1.100.

| Item | Purpose |
| --- | --- |
| `Nt` | the provider; `Nt::attended` is the same for one person, who is asked |
| `NtSettings` | the provider's settings |

`providers/nt/AGENTS.md` is the API header: every key, what the source does and what it cannot.

## Quick start

A node built with feature `nt` (not on by default) registers the provider as `nt`; `bohio-nt-plugin` is the same provider as a
library that any node maps at run time.

## API overview

```toml
[source.pc]
provider = "nt"
host = "pc.example"
user = 'EXAMPLE\ada'
password = "file:/etc/bohio/pc.password"

[source.pc.smb]
share = "data"

[access]
desktop = ["native", "pc"]
terminal = ["native", "pc"]
power = ["pc"]
exec = ["native", "pc"]
fs = ["native", "pc"]
```

## Development

```text
cargo fmt --all --check
cargo clippy -p bohio-nt --all-targets -- -D warnings
cargo test -p bohio-nt
RUSTDOCFLAGS="-D warnings" cargo doc -p bohio-nt --no-deps
```

### Releasing

Nothing is published to a registry: the workspace depends on git revisions, and a `v*` tag of the repository builds the release
archives.

## License

MPL-2.0.
