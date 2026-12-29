# bohio-redfish-plugin

[![Version](https://img.shields.io/crates/v/bohio-redfish-plugin.svg)](https://crates.io/crates/bohio-redfish-plugin)
[![Rust version](https://img.shields.io/crates/msrv/bohio-redfish-plugin.svg)](https://crates.io/crates/bohio-redfish-plugin)
[![License: MPL-2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/Boriken-Dev/bohio/blob/main/LICENSE)
[![Docs](https://img.shields.io/docsrs/bohio-redfish-plugin)](https://boriken-dev.github.io/bohio/rust/bohio_redfish_plugin/)
[![CI](https://img.shields.io/github/actions/workflow/status/Boriken-Dev/bohio/test.yml)](https://github.com/Boriken-Dev/bohio/actions/workflows/test.yml)

The `redfish` provider of [Bohío](https://github.com/Boriken-Dev/bohio) (the power and virtual media of a server behind a management
controller that speaks Redfish) **built as a library a node maps at start**: a `cdylib` and nothing else. Documentation:
<https://boriken-dev.github.io/bohio/rust/bohio_redfish_plugin/>.

## Features

- One library that offers provider `redfish`, a power source and a media source: name the file, or a directory holding it, in
  `[providers] paths`.
- A node does not carry its discovery: that is for a program that links `bohio-redfish`.
- The `bohio` program does not build it in: a node has it only by loading this library.

## Installation

Build the library from a checkout of the repository:

```text
cargo build --release -p bohio-redfish-plugin
```

The built library is a `.so`, `.dll` or `.dylib` in the target directory: copy it where the node's `[providers] paths` names.

## Quick start

```toml
[providers]
paths = ["/usr/local/lib/bohio/providers"]   # a file, or a directory of libraries

[source.bmc]
provider = "redfish"
host = "192.0.2.20"            # the controller, not the server
user = "operator"
password = "file:/etc/bohio/bmc.password"
fingerprint = "sha256:..."     # or a certificate an authority vouches for

[access]
power = ["bmc"]
media = ["bmc"]
```

`bohio providers` lists each library the node loaded, with its digest.

## API overview

None: this crate has no Rust API. It exports guatiao's entry symbol and declares the provider. Its `AGENTS.md` is its header.

## Development

```text
cargo fmt --all --check
cargo clippy -p bohio-redfish-plugin --all-targets -- -D warnings
cargo test -p bohio-redfish-plugin
RUSTDOCFLAGS="-D warnings" cargo doc -p bohio-redfish-plugin --no-deps
```

### Releasing

Nothing is published to a registry: the workspace depends on git revisions, and a `v*` tag of the repository builds the release
archives.

## License

MPL-2.0.
