# bohio-vnc-plugin

[![Version](https://img.shields.io/crates/v/bohio-vnc-plugin.svg)](https://crates.io/crates/bohio-vnc-plugin)
[![Rust version](https://img.shields.io/crates/msrv/bohio-vnc-plugin.svg)](https://crates.io/crates/bohio-vnc-plugin)
[![License: MPL-2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/Boriken-Dev/bohio/blob/main/LICENSE)
[![Docs](https://img.shields.io/docsrs/bohio-vnc-plugin)](https://boriken-dev.github.io/bohio/rust/bohio_vnc_plugin/)
[![CI](https://img.shields.io/github/actions/workflow/status/Boriken-Dev/bohio/test.yml)](https://github.com/Boriken-Dev/bohio/actions/workflows/test.yml)

The `vnc` and `idrac` providers of [Bohío](https://github.com/Boriken-Dev/bohio) (the desktop of a machine that speaks VNC, and the
console of a Dell server) **built as a library a node maps at start**: a `cdylib` and nothing else. Documentation:
<https://boriken-dev.github.io/bohio/rust/bohio_vnc_plugin/>.

## Features

- One library that offers providers `vnc` and `idrac`, both desktop sources: name the file, or a directory holding it, in
  `[providers] paths`.
- A node opens a desktop without anybody to ask, and neither provider has a password setting: through a node, `vnc` reaches
  only a server that asks for no password, and `idrac`, which always signs in, opens nothing.
- The `bohio` program does not build them in: a node has them only by loading this library.

## Installation

Build the library from a checkout of the repository:

```text
cargo build --release -p bohio-vnc-plugin
```

The built library is a `.so`, `.dll` or `.dylib` in the target directory: copy it where the node's `[providers] paths` names.

## Quick start

```toml
[providers]
paths = ["/usr/local/lib/bohio/providers"]   # a file, or a directory of libraries

[source.lab]
provider = "vnc"
host = "192.0.2.10"            # a server that asks for no password
fingerprint = "sha256:..."     # needed where the server shows a key or certificate nothing vouches for

[access]
desktop = ["native", "lab"]
```

`bohio providers` lists each library the node loaded, with its digest.

## API overview

None: this crate has no Rust API. It exports guatiao's entry symbol and declares the providers. Its `AGENTS.md` is its header.

## Development

```text
cargo fmt --all --check
cargo clippy -p bohio-vnc-plugin --all-targets -- -D warnings
cargo test -p bohio-vnc-plugin
RUSTDOCFLAGS="-D warnings" cargo doc -p bohio-vnc-plugin --no-deps
```

### Releasing

Nothing is published to a registry: the workspace depends on git revisions, and a `v*` tag of the repository builds the release
archives.

## License

MPL-2.0.
