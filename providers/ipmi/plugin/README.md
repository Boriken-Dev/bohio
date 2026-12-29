# bohio-ipmi-plugin

[![Version](https://img.shields.io/crates/v/bohio-ipmi-plugin.svg)](https://crates.io/crates/bohio-ipmi-plugin)
[![Rust version](https://img.shields.io/crates/msrv/bohio-ipmi-plugin.svg)](https://crates.io/crates/bohio-ipmi-plugin)
[![License: MPL-2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/Boriken-Dev/bohio/blob/main/LICENSE)
[![Docs](https://img.shields.io/docsrs/bohio-ipmi-plugin)](https://boriken-dev.github.io/bohio/rust/bohio_ipmi_plugin/)
[![CI](https://img.shields.io/github/actions/workflow/status/Boriken-Dev/bohio/test.yml)](https://github.com/Boriken-Dev/bohio/actions/workflows/test.yml)

The `ipmi` provider of [Bohío](https://github.com/Boriken-Dev/bohio) (a server's management controller: its serial console over the
LAN, and the server's power) **built as a library a node maps at start**: a `cdylib` and nothing else. Documentation:
<https://boriken-dev.github.io/bohio/rust/bohio_ipmi_plugin/>.

## Features

- One library that offers provider `ipmi`, a terminal source and a power source: name the file, or a directory holding it, in
  `[providers] paths`.
- The `bohio` program does not build it in: a node has it only by loading this library.

## Installation

Build the library from a checkout of the repository:

```text
cargo build --release -p bohio-ipmi-plugin
```

The built library is a `.so`, `.dll` or `.dylib` in the target directory: copy it where the node's `[providers] paths` names.

## Quick start

```toml
[providers]
paths = ["/usr/local/lib/bohio/providers"]   # a file, or a directory of libraries

[source.bmc]
provider = "ipmi"
host = "192.0.2.20"            # the controller, not the server
user = "operator"
password = "file:/etc/bohio/bmc.password"

[access]
terminal = ["native", "bmc"]
power = ["bmc"]
```

`bohio providers` lists each library the node loaded, with its digest.

## API overview

None: this crate has no Rust API. It exports guatiao's entry symbol and declares the provider. Its `AGENTS.md` is its header.

## Development

```text
cargo fmt --all --check
cargo clippy -p bohio-ipmi-plugin --all-targets -- -D warnings
cargo test -p bohio-ipmi-plugin
RUSTDOCFLAGS="-D warnings" cargo doc -p bohio-ipmi-plugin --no-deps
```

### Releasing

Nothing is published to a registry: the workspace depends on git revisions, and a `v*` tag of the repository builds the release
archives.

## License

MPL-2.0.
