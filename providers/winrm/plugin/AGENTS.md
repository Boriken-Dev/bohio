# `bohio-winrm-plugin` — API header

A `cdylib` and nothing else: no Rust API. It exports guatiao's entry symbol and declares the `winrm` provider (`bohio_winrm::Winrm`: the
exec and terminal kinds); a node with `[providers] paths = [..]` naming the file maps it and offers provider `winrm` (settings:
`providers/winrm/AGENTS.md`).

- Library id `bohio-winrm-plugin`, version the workspace's. Provider id `winrm`. **MSRV Rust 1.100**.
- A node built with feature `winrm` already registers `winrm`: this library then loads, offers nothing new and is reported `loaded` with
  `its provider `winrm` is already registered`. Built-in providers are never replaced by a library.
- A library has its own copy of `tracing`, with no subscriber: the `non-default:` lines of its sources are logged only by the built-in
  provider.
- Not the workspace's lints: the entry symbols are `no_mangle`, so the crate holds the `unsafe` code guatiao's `providers!` macro
  generates (guatiao's, not this repository's; `crates/bohio/tests/unsafe_files.rs` does not see it). Nothing depends on this crate:
  `crates/bohio/tests/plugins.rs` builds it itself and loads it.
