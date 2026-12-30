# bohio-smb

[![Version](https://img.shields.io/crates/v/bohio-smb.svg)](https://crates.io/crates/bohio-smb)
[![Rust version](https://img.shields.io/crates/msrv/bohio-smb.svg)](https://crates.io/crates/bohio-smb)
[![License: MPL-2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/Boriken-Dev/bohio/blob/main/LICENSE)
[![Docs](https://img.shields.io/docsrs/bohio-smb)](https://boriken-dev.github.io/bohio/rust/bohio_smb/)
[![CI](https://img.shields.io/github/actions/workflow/status/Boriken-Dev/bohio/test.yml)](https://github.com/Boriken-Dev/bohio/actions/workflows/test.yml)

A provider for [Bohío](https://github.com/Boriken-Dev/bohio): **the files of a share of an SMB 2 or 3 server** (Windows, Samba, a
NAS), with nothing of Bohío installed on it. They are served to a node's peers through the same grants as the node's own files.
Documentation: <https://boriken-dev.github.io/bohio/rust/bohio_smb/>.

## Features

- A files source over one connection to one share, in Rust: nothing of the operating system's SMB client is used.
- Files are read and written at offsets on one handle; links of a Windows server are removed and renamed as themselves.
- Signed always, encrypted when the server asks or when the source requires it; a refused sign-in is tried once.
- Sign-in is NTLM with a password. No Kerberos.

## Installation

```text
cargo add bohio-smb --git https://github.com/Boriken-Dev/bohio
```

It needs Rust 1.90.

| Item | Purpose |
| --- | --- |
| `Smb` | the provider |
| `SmbSettings` | the provider's settings: every key and its default |

`providers/smb/AGENTS.md` is the API header: every key, what the source does and what it cannot.

## Quick start

A node built with feature `smb` (not on by default) registers the provider as `smb`; `bohio-smb-plugin` is the same provider as a
library that any node maps at run time.

## API overview

```toml
[source.nas]
provider = "smb"
host = "nas.example"
share = "media"
user = 'EXAMPLE\ada'
password = "file:/etc/bohio/nas.password"

[access]
fs = ["native", "nas"]

[peer."sha256:..."]
allow = ["info", "fs.read"]
sources = ["nas"]
fs_roots = ["/films"]         # directories of the share behind the source
```

then `bohio remote HOST read --source nas /films/list.txt`.

## Development

```text
cargo fmt --all --check
cargo clippy -p bohio-smb --all-targets -- -D warnings
cargo test -p bohio-smb
RUSTDOCFLAGS="-D warnings" cargo doc -p bohio-smb --no-deps
```

### Releasing

Nothing is published to a registry: the workspace depends on git revisions, and a `v*` tag of the repository builds the release
archives.

## License

MPL-2.0.
