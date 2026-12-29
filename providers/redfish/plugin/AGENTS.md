# `bohio-redfish-plugin` — API header

A `cdylib` and nothing else: no Rust API. It exports guatiao's entry symbol and declares the `redfish` provider
(`bohio_redfish::Redfish`: its discovery, power and media kinds); a node with `[providers] paths = [..]` naming the file maps it
and offers provider `redfish` for power and media (settings: `providers/redfish/AGENTS.md`). The `bohio` program does not build
it in.

- Library id `bohio-redfish-plugin`, version the workspace's. Provider id `redfish`.
- A node carries no discovery: the source serves it power and media only.
- Power and media ask nobody: the `[source]` names the account, and the certificate is vouched for or pinned.
- Not the workspace's lints: the entry symbols are `no_mangle`, so the crate holds the `unsafe` code guatiao's `providers!` macro
  generates (guatiao's, not this repository's; `crates/bohio/tests/unsafe_files.rs` does not see it). Nothing depends on this crate.
