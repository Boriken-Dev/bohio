# `bohio-smb-plugin` — API header

A `cdylib` and nothing else: no Rust API. It exports guatiao's entry symbol and declares the `smb` provider (`bohio_smb::Smb`: the files
kind); a node with `[providers] paths = [..]` naming the file maps it and offers provider `smb` (settings: `providers/smb/AGENTS.md`).

- Library id `bohio-smb-plugin`, version the workspace's. Provider id `smb`. **MSRV Rust 1.90**.
- A node built with feature `smb` already registers `smb`: this library then loads, offers nothing new and is reported `loaded` with
  `its provider `smb` is already registered`. Built-in providers are never replaced by a library.
- A library has its own copy of `tracing`, with no subscriber: the `non-default:` lines of its sources, and the warning of a refused
  sign-in, are logged only by the built-in provider. The source's reason in `info` says the same.
- Not the workspace's lints: the entry symbols are `no_mangle`, so the crate holds the `unsafe` code guatiao's `providers!` macro
  generates (guatiao's, not this repository's; `crates/bohio/tests/unsafe_files.rs` does not see it). Nothing depends on this crate:
  `crates/bohio/tests/plugins.rs` builds it itself and loads it.
