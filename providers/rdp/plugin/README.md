# bohio-rdp-plugin

[![Version](https://img.shields.io/crates/v/bohio-rdp-plugin.svg)](https://crates.io/crates/bohio-rdp-plugin)
[![Rust version](https://img.shields.io/crates/msrv/bohio-rdp-plugin.svg)](https://crates.io/crates/bohio-rdp-plugin)
[![License: MPL-2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/Boriken-Dev/bohio/blob/main/LICENSE)
[![Docs](https://img.shields.io/docsrs/bohio-rdp-plugin)](https://boriken-dev.github.io/bohio/rust/bohio_rdp_plugin/)
[![CI](https://img.shields.io/github/actions/workflow/status/Boriken-Dev/bohio/test.yml)](https://github.com/Boriken-Dev/bohio/actions/workflows/test.yml)

The `rdp` provider of [Bohío](https://github.com/Boriken-Dev/bohio) (the desktop of a machine that speaks RDP) **built as a library a
node maps at start**: a `cdylib` and nothing else. Documentation:
<https://boriken-dev.github.io/bohio/rust/bohio_rdp_plugin/>.

## Features

- One library that offers provider `rdp`, a desktop source: name the file, or a directory holding it, in `[providers] paths`.
- The `bohio` program does not build it in: a node has it only by loading this library.

## Installation

Build the library from a checkout of the repository, with Rust 1.94 or newer:

```text
cargo build --release -p bohio-rdp-plugin
```

The built library is a `.so`, `.dll` or `.dylib` in the target directory: copy it where the node's `[providers] paths` names.

## Quick start

```toml
[providers]
paths = ["/usr/local/lib/bohio/providers"]   # a file, or a directory of libraries

[source.windows]
provider = "rdp"
host = "192.0.2.30"
user = 'OFFICE\bohio'
password = "file:/etc/bohio/rdp.password"
fingerprint = "sha256:..."     # or a certificate an authority vouches for

[access]
desktop = ["native", "windows"]
```

`bohio providers` lists each library the node loaded, with its digest.

## API overview

None: this crate has no Rust API. It exports guatiao's entry symbol and declares the provider. Its `AGENTS.md` is its header.

## Development

```text
cargo fmt --all --check
cargo clippy -p bohio-rdp-plugin --all-targets -- -D warnings
cargo test -p bohio-rdp-plugin
RUSTDOCFLAGS="-D warnings" cargo doc -p bohio-rdp-plugin --no-deps
```

### Releasing

Nothing is published to a registry: the workspace depends on git revisions, and a `v*` tag of the repository builds the release
archives.

## License

MPL-2.0.
