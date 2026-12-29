# `bohio-telnet-plugin` — API header

A `cdylib` and nothing else: no Rust API. It exports guatiao's entry symbol and declares the three providers
(`bohio_telnet::Telnet`, `bohio_telnet::Rfc2217`, `bohio_telnet::SerialTcp`); a node with `[providers] paths = [..]` naming the
file maps it and offers providers `telnet`, `rfc2217` and `serial-tcp` (settings: `providers/telnet/AGENTS.md`). The `bohio`
program does not build them in.

- Library id `bohio-telnet-plugin`, version the workspace's. Provider ids `telnet`, `rfc2217`, `serial-tcp`, all terminal sources.
- Nothing between the node and the far end is encrypted or proven.
- Not the workspace's lints: the entry symbols are `no_mangle`, so the crate holds the `unsafe` code guatiao's `providers!` macro
  generates (guatiao's, not this repository's; `crates/bohio/tests/unsafe_files.rs` does not see it). Nothing depends on this crate.
