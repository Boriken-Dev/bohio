# bohio-nt-plugin

[![Version](https://img.shields.io/crates/v/bohio-nt-plugin.svg)](https://crates.io/crates/bohio-nt-plugin)
[![Rust version](https://img.shields.io/crates/msrv/bohio-nt-plugin.svg)](https://crates.io/crates/bohio-nt-plugin)
[![License: MPL-2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/Boriken-Dev/bohio/blob/main/LICENSE)
[![Docs](https://img.shields.io/docsrs/bohio-nt-plugin)](https://boriken-dev.github.io/bohio/rust/bohio_nt_plugin/)
[![CI](https://img.shields.io/github/actions/workflow/status/Boriken-Dev/bohio/test.yml)](https://github.com/Boriken-Dev/bohio/actions/workflows/test.yml)

The `nt` provider of [Bohío](https://github.com/Boriken-Dev/bohio) (one Windows machine as one source: desktop, commands, prompt,
files and power) **built as a library a node maps at start**: a `cdylib` and nothing else. Documentation:
<https://boriken-dev.github.io/bohio/rust/bohio_nt_plugin/>.

## Features

- One library that offers provider `nt`: name the file, or a directory holding it, in `[providers] paths`.
- A node built without Cargo feature `nt`, which is every node by default, gets the provider this way.

## Installation

Build the library from a checkout of the repository, with Rust 1.100 or later:

```text
cargo build --release -p bohio-nt-plugin
```

The built library is a `.so`, `.dll` or `.dylib` in the target directory: copy it where the node's `[providers] paths` names.

## Quick start

```toml
[providers]
paths = ["/usr/local/lib/bohio/providers"]   # a file, or a directory of libraries

[source.pc]
provider = "nt"
host = "pc.example"
user = "ada"
password = "file:/etc/bohio/pc.password"
```

`bohio providers` lists each library the node loaded, with its digest.

## API overview

None: this crate has no Rust API. It exports guatiao's entry symbol and declares the provider. Its `AGENTS.md` is its header.

## Development

```text
cargo fmt --all --check
cargo clippy -p bohio-nt-plugin --all-targets -- -D warnings
cargo test -p bohio-nt-plugin
RUSTDOCFLAGS="-D warnings" cargo doc -p bohio-nt-plugin --no-deps
```

### Releasing

Nothing is published to a registry: the workspace depends on git revisions, and a `v*` tag of the repository builds the release
archives.

## License

MPL-2.0.
