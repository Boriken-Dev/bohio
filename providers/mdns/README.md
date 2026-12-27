# bohio-provider-mdns

[![Version](https://img.shields.io/crates/v/bohio-provider-mdns.svg)](https://crates.io/crates/bohio-provider-mdns)
[![Rust version](https://img.shields.io/crates/msrv/bohio-provider-mdns.svg)](https://crates.io/crates/bohio-provider-mdns)
[![License: MPL-2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/Boriken-Dev/bohio/blob/main/LICENSE)
[![Docs](https://img.shields.io/docsrs/bohio-provider-mdns)](https://boriken-dev.github.io/bohio/rust/bohio_provider_mdns/)
[![CI](https://img.shields.io/github/actions/workflow/status/Boriken-Dev/bohio/test.yml)](https://github.com/Boriken-Dev/bohio/actions/workflows/test.yml)

A discovery provider for [Bohío](https://github.com/Boriken-Dev/bohio): **the machines that announce themselves on the local
network** (mDNS and DNS-SD, which Apple calls Bonjour). Documentation: <https://boriken-dev.github.io/bohio/rust/bohio_provider_mdns/>.

## Features

- Finds what announces VNC, ssh, RDP or telnet, or the services its settings name.
- A machine that announces several is found once, with a way to open each, by its name and by its address.
- A search ends after a while, or goes on and tells who comes, changes and goes.
- It says so when this computer cannot listen, instead of finding nothing.

## Installation

```text
cargo add bohio-provider-mdns --git https://github.com/Boriken-Dev/bohio
```

| Item | Purpose |
| --- | --- |
| the `mdns` provider | a `bohio_discovery` source over the local network |

`providers/mdns/AGENTS.md` is the API header and lists every key.

## Quick start

```rust,no_run
use bohio_api::ask::{Asker, Nobody};
use bohio_api::discovery::{DiscoverySource, SearchWanted};
use bohio_provider_mdns::{Mdns, MdnsConfig};

let source = Mdns::try_from(MdnsConfig::default())?;
let search = source.search(SearchWanted::default(), Nobody.into_object())?;
loop {
    let news = search.next(1_000)?;
    for found in news.found {
        println!("{}: {}", found.name, found.ways[0].address);
    }
    if news.ended.is_some() {
        break;
    }
}
# Ok::<(), bohio_api::guatiao::library::ProviderError>(())
```

## API overview

`Mdns` is the source, `MdnsConfig` what it looks for and for how long, `Service` one service and the scheme it is opened with.
An announcement is what somebody on the network says and no proof of who is there: that is for whoever opens the address.

On Windows the firewall asks about a program the first time it listens on the network.

## Development

```text
cargo fmt --all --check
cargo clippy -p bohio-provider-mdns --all-targets -- -D warnings
cargo test -p bohio-provider-mdns
RUSTDOCFLAGS="-D warnings" cargo doc -p bohio-provider-mdns --no-deps
```

The tests that listen run on Linux, on the loopback interface.

### Releasing

Nothing is published to a registry: the workspace depends on git revisions, and a `v*` tag of the repository builds the release
archives.

## License

MPL-2.0.
