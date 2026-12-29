# `bohio-ipmi-plugin` — API header

A `cdylib` and nothing else: no Rust API. It exports guatiao's entry symbol and declares the `ipmi` provider
(`bohio_ipmi::Ipmi`: its terminal and power kinds); a node with `[providers] paths = [..]` naming the file maps it and offers
provider `ipmi` (settings: `providers/ipmi/AGENTS.md`). The `bohio` program does not build it in.

- Library id `bohio-ipmi-plugin`, version the workspace's. Provider id `ipmi`.
- The power source asks nobody: its `[source]` names the user and the password.
- Not the workspace's lints: the entry symbols are `no_mangle`, so the crate holds the `unsafe` code guatiao's `providers!` macro
  generates (guatiao's, not this repository's; `crates/bohio/tests/unsafe_files.rs` does not see it). Nothing depends on this crate.
