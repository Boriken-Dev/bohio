# bohio-proxmox

[![Version](https://img.shields.io/crates/v/bohio-proxmox.svg)](https://crates.io/crates/bohio-proxmox)
[![Rust version](https://img.shields.io/crates/msrv/bohio-proxmox.svg)](https://crates.io/crates/bohio-proxmox)
[![License: MPL-2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/Boriken-Dev/bohio/blob/main/LICENSE)
[![Docs](https://img.shields.io/docsrs/bohio-proxmox)](https://boriken-dev.github.io/bohio/rust/bohio_proxmox/)
[![CI](https://img.shields.io/github/actions/workflow/status/Boriken-Dev/bohio/test.yml)](https://github.com/Boriken-Dev/bohio/actions/workflows/test.yml)

Providers for [Bohío](https://github.com/Boriken-Dev/bohio): **the machines of a Proxmox VE cluster**: discovery, screens,
serial ports and power, through the cluster's API, with an account or an API token.
Documentation: <https://boriken-dev.github.io/bohio/rust/bohio_proxmox/>.

## Features

- `proxmox`: every virtual machine and container, with how to open each.
- `proxmox-screen`: a virtual machine's display, as VNC over the API's WebSocket.
- `proxmox-serial`: a virtual machine's serial port or a container's console.
- `proxmox-power`: status, on, off, soft off, cycle and, for a virtual machine, reset.

## Installation

```text
cargo add bohio-proxmox --git https://github.com/Boriken-Dev/bohio
```

| Item | Purpose |
| --- | --- |
| the `proxmox` provider | a `bohio_discovery` source over one cluster |
| the `proxmox-screen` provider | a `bohio_desktop` source: one machine's screen |
| the `proxmox-serial` provider | a `bohio_terminal` source: one machine's serial line or console |
| the `proxmox-power` provider | a `bohio_power` source: one machine's power |

`providers/proxmox/AGENTS.md` is the API header and lists every key.

The `bohio` program does not build them in: a node loads `bohio-proxmox-plugin` as a library (`[providers] paths`), and a program
links this crate.

## Quick start

```toml
[source.vm-screen]
provider = "proxmox-screen"
host = "pve.example"
user = "bohio@pve!node"        # an API token's name, or an account: "root@pam"
secret = "file:/etc/bohio/pve.token"
tls = "ca"                     # the cluster's own authority
ca_file = "/etc/bohio/pve-root-ca.pem"
node = "pve1"
vmid = 100

[source.vm-power]
provider = "proxmox-power"
host = "pve.example"
user = "bohio@pve!node"
secret = "file:/etc/bohio/pve.token"
tls = "ca"
ca_file = "/etc/bohio/pve-root-ca.pem"
node = "pve1"
vmid = 100

[access]
desktop = ["native", "vm-screen"]
power = ["vm-power"]
```

## API overview

`Discovery`, `Screen`, `Serial` and `Power` are the sources, each made from its settings with `try_from`; `Cluster` is the part
of the settings all four share, written flat in a `[source]`. The token's rights decide what works: `VM.Audit` to see machines,
`VM.Console` for a screen or terminal, `VM.PowerMgmt` for power. A node carries all but the discovery.

## Development

```text
cargo fmt --all --check
cargo clippy -p bohio-proxmox --all-targets -- -D warnings
cargo test -p bohio-proxmox
RUSTDOCFLAGS="-D warnings" cargo doc -p bohio-proxmox --no-deps
```

### Releasing

Nothing is published to a registry: the workspace depends on git revisions, and a `v*` tag of the repository builds the release
archives.

## License

MPL-2.0.
