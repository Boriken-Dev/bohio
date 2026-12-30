# bohio-smb-plugin

[![Version](https://img.shields.io/crates/v/bohio-smb-plugin.svg)](https://crates.io/crates/bohio-smb-plugin)
[![Rust version](https://img.shields.io/crates/msrv/bohio-smb-plugin.svg)](https://crates.io/crates/bohio-smb-plugin)
[![License: MPL-2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/Boriken-Dev/bohio/blob/main/LICENSE)
[![Docs](https://img.shields.io/docsrs/bohio-smb-plugin)](https://boriken-dev.github.io/bohio/rust/bohio_smb_plugin/)
[![CI](https://img.shields.io/github/actions/workflow/status/Boriken-Dev/bohio/test.yml)](https://github.com/Boriken-Dev/bohio/actions/workflows/test.yml)

The `smb` provider of [Bohío](https://github.com/Boriken-Dev/bohio) (the files of a share of an SMB server) **built as a library a node maps at start**: a `cdylib` and nothing else. Documentation: <https://boriken-dev.github.io/bohio/rust/bohio_smb_plugin/>.

## Features

- One library that offers provider `smb`: name the file, or a directory holding it, in `[providers] paths`.
- A node built without Cargo feature `smb`, which is every node by default, gets the provider this way.

## Installation

Build the library from a checkout of the repository, with Rust 1.90 or later:

```text
cargo build --release -p bohio-smb-plugin
```

The built library is a `.so`, `.dll` or `.dylib` in the target directory: copy it where the node's `[providers] paths` names.

## Quick start

```toml
[providers]
paths = ["/usr/local/lib/bohio/providers"]   # a file, or a directory of libraries

[source.nas]
provider = "smb"
host = "nas.example"
share = "media"
user = "ada"
password = "file:/etc/bohio/nas.password"
```

`bohio providers` lists each library the node loaded, with its digest.

## API overview

None: this crate has no Rust API. It exports guatiao's entry symbol and declares the provider. Its `AGENTS.md` is its header.

## Development

```text
cargo fmt --all --check
cargo clippy -p bohio-smb-plugin --all-targets -- -D warnings
cargo test -p bohio-smb-plugin
RUSTDOCFLAGS="-D warnings" cargo doc -p bohio-smb-plugin --no-deps
```

### Releasing

Nothing is published to a registry: the workspace depends on git revisions, and a `v*` tag of the repository builds the release
archives.

## License

MPL-2.0.
