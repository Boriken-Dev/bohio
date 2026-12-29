# bohio-proxmox-plugin

[![Version](https://img.shields.io/crates/v/bohio-proxmox-plugin.svg)](https://crates.io/crates/bohio-proxmox-plugin)
[![Rust version](https://img.shields.io/crates/msrv/bohio-proxmox-plugin.svg)](https://crates.io/crates/bohio-proxmox-plugin)
[![License: MPL-2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/Boriken-Dev/bohio/blob/main/LICENSE)
[![Docs](https://img.shields.io/docsrs/bohio-proxmox-plugin)](https://boriken-dev.github.io/bohio/rust/bohio_proxmox_plugin/)
[![CI](https://img.shields.io/github/actions/workflow/status/Boriken-Dev/bohio/test.yml)](https://github.com/Boriken-Dev/bohio/actions/workflows/test.yml)

The Proxmox VE providers of [Bohío](https://github.com/Boriken-Dev/bohio) (the screens, serial ports and power of a cluster's
machines) **built as a library a node maps at start**: a `cdylib` and nothing else. Documentation:
<https://boriken-dev.github.io/bohio/rust/bohio_proxmox_plugin/>.

## Features

- One library that offers providers `proxmox-screen`, `proxmox-serial` and `proxmox-power`: name the file, or a directory
  holding it, in `[providers] paths`.
- It declares `proxmox` (the machines of a cluster) too, which a node does not carry: discovery is for a program that links
  `bohio-proxmox`.
- The `bohio` program does not build them in: a node has them only by loading this library.

## Installation

Build the library from a checkout of the repository:

```text
cargo build --release -p bohio-proxmox-plugin
```

The built library is a `.so`, `.dll` or `.dylib` in the target directory: copy it where the node's `[providers] paths` names.

## Quick start

```toml
[providers]
paths = ["/usr/local/lib/bohio/providers"]   # a file, or a directory of libraries

[source.vm-screen]
provider = "proxmox-screen"
host = "pve.example"
user = "bohio@pve!node"        # an API token's name
secret = "file:/etc/bohio/pve.token"
tls = "ca"                     # the cluster's own authority
ca_file = "/etc/bohio/pve-root-ca.pem"
node = "pve1"
vmid = 100

[access]
desktop = ["native", "vm-screen"]
```

`bohio providers` lists each library the node loaded, with its digest.

## API overview

None: this crate has no Rust API. It exports guatiao's entry symbol and declares the providers. Its `AGENTS.md` is its header.

## Development

```text
cargo fmt --all --check
cargo clippy -p bohio-proxmox-plugin --all-targets -- -D warnings
cargo test -p bohio-proxmox-plugin
RUSTDOCFLAGS="-D warnings" cargo doc -p bohio-proxmox-plugin --no-deps
```

### Releasing

Nothing is published to a registry: the workspace depends on git revisions, and a `v*` tag of the repository builds the release
archives.

## License

MPL-2.0.
