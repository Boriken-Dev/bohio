# `bohio-proxmox` — API header

Header-file-style reference for the `bohio-proxmox` crate: the `proxmox`, `proxmox-screen`, `proxmox-serial` and `proxmox-power`
providers of the `bohio_discovery`, `bohio_desktop`, `bohio_terminal` and `bohio_power` kinds, with every setting and gotcha, so
it can be configured and embedded without reading its source. Development documentation lives with the source at
<https://github.com/Boriken-Dev/bohio>.

No Cargo features. MSRV Rust 1.89. Depends on `bohio-api` (the kinds), `bohio-vnc` (the screen), `coqui-syshttp`, `reqwest`,
`tokio`, `tokio-tungstenite`, `futures-util`, `guatiao-serde` and `sha2`. `unsafe` code is forbidden.
Version `0.0.0-alpha.0`, not published.

Imports: the root holds `Discovery`, `Screen`, `Serial`, `Power` (the providers), `DiscoveryConfig`, `ScreenConfig`, `SerialConfig`,
`PowerConfig` (their settings), `Cluster` (what every setting has) and `library` (written by `guatiao::local_providers!`:
`registry.register_local("bohio-proxmox", bohio_proxmox::library)`). A node does not have them built in: it loads
`bohio-proxmox-plugin`, and carries the screen, terminal and power kinds, not the discovery.

```rust
pub struct Cluster { pub host: String, pub port: u16, pub user: Option<String>, pub secret: Option<Secret<String>>,
                     pub tls: String, pub ca_file: Option<String>, pub fingerprint: Option<String>, pub connect_timeout: Interval }
impl Cluster { pub fn at(host: &str) -> Self }
pub struct DiscoveryConfig { pub cluster: Cluster, pub watch_every: Interval }
pub struct ScreenConfig { pub cluster: Cluster, pub node: String, pub vmid: u32 }
pub struct SerialConfig { pub cluster: Cluster, pub node: String, pub vmid: u32, pub keepalive: Interval }
pub struct PowerConfig { pub cluster: Cluster, pub node: String, pub vmid: u32, pub task_timeout: Interval }
impl DiscoveryConfig { pub fn new(cluster: Cluster) -> Self }
impl ScreenConfig { pub fn new(cluster: Cluster, node: &str, vmid: u32) -> Self }     // likewise SerialConfig and PowerConfig
impl TryFrom<ScreenConfig> for Screen                  // and likewise for the others; BAD_VALUE names what is wrong
impl DiscoverySource for Discovery                     // offers watch, asks
impl DesktopSource for Screen     // offers capture, input, clipboard, news, pointer_picture, resize, refresh, asks
impl TerminalSource for Serial    // offers read, write, resize, asks; lacks programs, signals, exit_status, break, line
impl PowerSource for Power        // offers status, on, off, soft_off, cycle, and reset for a virtual machine; lacks nmi
```

The screen lacks `sound`, `lock_detection` and `multi_display`; a container's power lacks `reset`.

Keys of every one of the four (in a `[source]` they are not nested):

| Key | Default | Meaning |
| --- | --- | --- |
| `host` | required | a node of the cluster, or an address for all of them: a name or an address, without a port; IPv6 brackets are fine |
| `port` | `8006` | the API's port |
| `user` | asked for | the account, `USER@REALM` (`root` is `root@pam`), or an API token's name, `USER@REALM!NAME` |
| `secret` | asked for | the account's password, or the token's value; sensitive |
| `tls` | `"system"` | what the certificate is checked against: `system`, `ca` (the file `ca_file`, where the cluster's `/etc/pve/pve-root-ca.pem` goes) or `insecure` |
| `ca_file` | none | the authorities of `tls = "ca"`, a PEM file read up to 1 MiB |
| `fingerprint` | none | the certificate the node must have, `sha256:HEX`; refused with `tls = "insecure"` |
| `connect_timeout` | `"15s"` | how long one request may take, its answer included; not zero |

Further keys:

| Key | Provider | Default | Meaning |
| --- | --- | --- | --- |
| `watch_every` | `proxmox` | `"10s"` | how long a watching search waits between two looks; not zero |
| `node` | `screen`, `serial`, `power` | required | the node the machine is on |
| `vmid` | `screen`, `serial`, `power` | required | the machine's or container's number, above zero |
| `keepalive` | `proxmox-serial` | `"30s"` | how often a sign of life is sent; not zero |
| `task_timeout` | `proxmox-power` | `"2m"` | how long the node's task is waited for; not zero |

Behaviour:

- HTTPS only. An account's password is exchanged for a ticket, renewed every hour; the code of a second factor (TOTP or a recovery key) is
  asked for, and U2F and WebAuthn are not supported. A token is sent as it is. A certificate that nothing vouches for is asked about before anything secret is
  sent; with nobody to ask it is refused unless `fingerprint` names it. What was asked for is tried up to three times.
- The system's proxy is used; redirects are not followed; an answer is at most 8 MiB and a list 10000 entries.
- A screen or terminal ticket is fetched at each opening, used once and never part of an address.

Discovery:

- A row is `vm/VMID`, grouped by node, with `qemu` or `container`, the state and tags. Ways are `vnc+pve://HOST:PORT/NODE/VMID` and
  `serial+pve://HOST:PORT/NODE/VMID`, only for a running machine: a screen for a virtual machine, a terminal for a container and for a
  virtual machine with a serial port. A stopped machine carries an advice to start it.
- At most 64 nodes. A node that does not answer is told in a row and a notice `node_silent`, its machines kept as unknown; a silent
  cluster while watching is `cluster_silent`; nothing visible is `nothing_seen` (the token may lack `VM.Audit`).

Screen, terminal and power:

- A container has no screen (`unsupported`); a machine that is not running is `unavailable`.
- A screen's opening asks nobody. A terminal of a virtual machine needs a serial port (`serial0` as a socket, then stop and start);
  without one it is `unsupported`. A program in the open is `BAD_VALUE`. Its size is 80x24 when the open gives 0.
- A terminal stops reading at about 256 KiB not taken; 64 KiB typed may wait, then `write` waits up to 10s and is `BUSY`. It has no exit
  status.
- `cycle` is Proxmox's reboot (shut down, then start). Power waits for the node's task up to `task_timeout`; a failed task is `refused`
  with the node's words. It asks nobody.

Gotchas: in a node, `proxmox-screen` and `proxmox-power` need `user`, `secret` and a certificate that is vouched for or pinned, since
nobody is asked.

Tests: `tests/proxmox.rs`, against a cluster in the test's own process (`tests/fake/`: two nodes, the API over TLS and the consoles'
WebSockets).
