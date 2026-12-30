# `bohio-mdns` — API header

Header-file-style reference for the `bohio-mdns` crate: the `mdns` provider of the `bohio_discovery` kind, with every
setting and gotcha, so it can be configured and embedded without reading its source. Development documentation lives with the source at
<https://github.com/Boriken-Dev/bohio>.

No Cargo features. MSRV Rust 1.89. Depends on `bohio-api` (the kind) and `mdns-sd` (the protocol). `#![forbid(unsafe_code)]`.
Version `0.0.0-alpha.0`, not published.

Imports: the root holds `Mdns` (the provider, a `DiscoverySource`), `MdnsConfig` (its settings), `Service` (one service looked for),
`Announcement` and `Announced` (a service of the program's own) and
`library` (written by `guatiao::local_providers!`: `registry.register_local("bohio-mdns", bohio_mdns::library)`). A node does not
carry the discovery kind yet: a program searches in its own process, with `Mdns::try_from(MdnsConfig { .. })?`.

```rust
pub struct MdnsConfig { pub services: Vec<Service>, pub listen: Interval, pub interface: Option<String>, pub port: u64 }   // Default
pub struct Service { pub announced: String, pub scheme: String, pub shows: Option<String> }
impl TryFrom<MdnsConfig> for Mdns     // BAD_VALUE names the key
impl DiscoverySource for Mdns         // offers `watch`, lacks `asks`
#[non_exhaustive] pub struct Announced { pub service, name, host: String, pub at: SocketAddr, pub id: Option<String>, pub interface: Option<String>, pub port: u16 }
impl Announced { pub fn new(service: &str, name: &str, host: &str, at: SocketAddr) -> Self; }
impl Announcement { pub fn start(&Announced) -> Result<Self, String>; }   // stands until dropped
```

| Key | Default | Meaning |
| --- | --- | --- |
| `services` | `_rfb._tcp` as `vnc`, `_ssh._tcp` as `ssh`, `_rdp._tcp` as `rdp`, `_telnet._tcp` as `telnet`, `_bohio._tcp` as `tcp` | what is looked for, the preferred first: `announced` is the type (RFC 6763, no domain), `scheme` begins the address, `shows` is `desktop`, `terminal` or `machines` (it leads to others) |
| `listen` | `"5s"` | when a search without `for_ms` counts everything as told; not zero |
| `interface` | all | listen on this network interface alone |
| `port` | `5353` | the UDP port; another one hears only programs that use it too |

What is found:

- `Found::id` is `HOST/NAME` (`attic.local/Attic`), the same in every search. One machine with several services under one name is one
  `Found`; two desktops of one machine under two names are two.
- `ways`: for each service in the order of `services` by the machine's name (`vnc://attic.local:5900`), then by its address
  (`vnc://192.0.2.7:5900`, whose `name` is the address) for a computer that cannot look up `.local` names. A host name that could not stand
  in an address is left out. An IPv6 address good on one link only is never given.
- `tags` has `id:ID` when the announcement says which id is proven there. It is a claim until the link proves it.
- With `watch`, `complete` comes after the time to listen, and `gone` when a machine withdraws its last service or its announcement runs out.
- `search` answers at once. Trouble with a network interface is a notice (`cannot_listen`); a search that heard nobody and had trouble ends as
  `lost`, with the reason. At most 1024 machines are held; more is a notice (`too_many`).

An `Announcement` tells everybody on the network what is in `Announced`, and nothing else: no name of this computer. At an unspecified
address it tells every address of that family this computer has. Dropping it takes it back, in at most half a second.

Gotchas: anybody on the network can announce anything, so names are for showing (control characters and those that turn text around are
taken out) and an address proves nothing. Each search has sockets and a thread of its own until it is let go of, at most 0.1 s later. On
Windows the firewall asks about a program the first time it listens.

Tests: `src/known.rs` (what is made of an announcement), `tests/search.rs` (settings everywhere; real announcements on Linux, on the loopback
interface and ports of their own).
