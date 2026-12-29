# bohio-telnet-plugin

[![Version](https://img.shields.io/crates/v/bohio-telnet-plugin.svg)](https://crates.io/crates/bohio-telnet-plugin)
[![Rust version](https://img.shields.io/crates/msrv/bohio-telnet-plugin.svg)](https://crates.io/crates/bohio-telnet-plugin)
[![License: MPL-2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/Boriken-Dev/bohio/blob/main/LICENSE)
[![Docs](https://img.shields.io/docsrs/bohio-telnet-plugin)](https://boriken-dev.github.io/bohio/rust/bohio_telnet_plugin/)
[![CI](https://img.shields.io/github/actions/workflow/status/Boriken-Dev/bohio/test.yml)](https://github.com/Boriken-Dev/bohio/actions/workflows/test.yml)

The `telnet`, `rfc2217` and `serial-tcp` providers of [Bohío](https://github.com/Boriken-Dev/bohio) (a machine that speaks telnet, and
a serial line behind a server on the network) **built as a library a node maps at start**: a `cdylib` and nothing else. Documentation:
<https://boriken-dev.github.io/bohio/rust/bohio_telnet_plugin/>.

## Features

- One library that offers providers `telnet`, `rfc2217` and `serial-tcp`, all terminal sources: name the file, or a directory
  holding it, in `[providers] paths`.
- The `bohio` program does not build them in: a node has them only by loading this library.

## Installation

Build the library from a checkout of the repository:

```text
cargo build --release -p bohio-telnet-plugin
```

The built library is a `.so`, `.dll` or `.dylib` in the target directory: copy it where the node's `[providers] paths` names.

## Quick start

```toml
[providers]
paths = ["/usr/local/lib/bohio/providers"]   # a file, or a directory of libraries

[source.switch]
provider = "telnet"
host = "192.0.2.40"

[source.console]
provider = "rfc2217"
host = "ports.example"
port = 2217
baud_rate = 115200

[access]
terminal = ["native", "switch", "console"]
```

`bohio providers` lists each library the node loaded, with its digest.

## API overview

None: this crate has no Rust API. It exports guatiao's entry symbol and declares the providers. Its `AGENTS.md` is its header.

## Development

```text
cargo fmt --all --check
cargo clippy -p bohio-telnet-plugin --all-targets -- -D warnings
cargo test -p bohio-telnet-plugin
RUSTDOCFLAGS="-D warnings" cargo doc -p bohio-telnet-plugin --no-deps
```

### Releasing

Nothing is published to a registry: the workspace depends on git revisions, and a `v*` tag of the repository builds the release
archives.

## License

MPL-2.0.
