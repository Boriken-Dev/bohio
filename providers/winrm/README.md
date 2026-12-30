# bohio-winrm

[![Version](https://img.shields.io/crates/v/bohio-winrm.svg)](https://crates.io/crates/bohio-winrm)
[![Rust version](https://img.shields.io/crates/msrv/bohio-winrm.svg)](https://crates.io/crates/bohio-winrm)
[![License: MPL-2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/Boriken-Dev/bohio/blob/main/LICENSE)
[![Docs](https://img.shields.io/docsrs/bohio-winrm)](https://boriken-dev.github.io/bohio/rust/bohio_winrm/)
[![CI](https://img.shields.io/github/actions/workflow/status/Boriken-Dev/bohio/test.yml)](https://github.com/Boriken-Dev/bohio/actions/workflows/test.yml)

A provider for [Bohío](https://github.com/Boriken-Dev/bohio): **commands and a PowerShell prompt on a Windows machine over WinRM**, by
PowerShell remoting, with nothing of Bohío installed on it. They are served to a node's peers through the same grants as the node's own.
Documentation: <https://boriken-dev.github.io/bohio/rust/bohio_winrm/>.

## Features

- Programs with their arguments, folder and environment, standard input, output and error as bytes, the exit code, and kill.
- A PowerShell prompt that keeps its session, edits the line at this side, shows the host's colours and asks for secrets unechoed.
- Signed in with NTLM or Kerberos; over HTTP every message is sealed, and an unsealed one is refused. A refused sign-in is tried once.
- The server needs only WinRM, and an account that is an administrator or in Remote Management Users.

## Installation

```text
cargo add bohio-winrm --git https://github.com/Boriken-Dev/bohio
```

It needs Rust 1.100.

| Item | Purpose |
| --- | --- |
| `Winrm` | the provider |
| `WinrmSettings` | the provider's settings: every key and its default |

`providers/winrm/AGENTS.md` is the API header: every key, what the source does and what it cannot.

## Quick start

A node built with feature `winrm` (not on by default) registers the provider as `winrm`; `bohio-winrm-plugin` is the same provider as a
library that any node maps at run time.

## API overview

```toml
[source.win]
provider = "winrm"
host = "win.example"
user = 'EXAMPLE\ada'
password = "file:/etc/bohio/win.password"

[access]
exec = ["native", "win"]
terminal = ["native", "win"]

[peer."sha256:..."]
allow = ["info", "exec", "terminal"]
sources = ["win"]
```

then `bohio remote HOST exec --source win -- whoami` or `bohio remote HOST shell --source win`.

## Development

```text
cargo fmt --all --check
cargo clippy -p bohio-winrm --all-targets -- -D warnings
cargo test -p bohio-winrm
RUSTDOCFLAGS="-D warnings" cargo doc -p bohio-winrm --no-deps
```

### Releasing

Nothing is published to a registry: the workspace depends on git revisions, and a `v*` tag of the repository builds the release
archives.

## License

MPL-2.0.
