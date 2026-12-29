# `bohio-proxmox-plugin` — API header

A `cdylib` and nothing else: no Rust API. It exports guatiao's entry symbol and declares the four Proxmox providers
(`bohio_proxmox::Discovery`, `Screen`, `Serial`, `Power`); a node with `[providers] paths = [..]` naming the file maps it and
offers providers `proxmox-screen`, `proxmox-serial` and `proxmox-power` (settings: `providers/proxmox/AGENTS.md`). The `bohio`
program does not build them in.

- Library id `bohio-proxmox-plugin`, version the workspace's. Provider ids `proxmox` (discovery), `proxmox-screen` (desktop),
  `proxmox-serial` (terminal), `proxmox-power` (power).
- A node carries no discovery: `proxmox` cannot be configured as a `[source]`.
- A node opens a screen and reaches power without anybody to ask: those sources need the token in their settings, and a
  certificate that is vouched for or pinned.
- Not the workspace's lints: the entry symbols are `no_mangle`, so the crate holds the `unsafe` code guatiao's `providers!` macro
  generates (guatiao's, not this repository's; `crates/bohio/tests/unsafe_files.rs` does not see it). Nothing depends on this crate.
