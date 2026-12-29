# `bohio-vnc-plugin` — API header

A `cdylib` and nothing else: no Rust API. It exports guatiao's entry symbol and declares the two providers (`bohio_vnc::Vnc`,
`bohio_vnc::Idrac`); a node with `[providers] paths = [..]` naming the file maps it and offers providers `vnc` and `idrac`
(settings: `providers/vnc/AGENTS.md`). The `bohio` program does not build them in.

- Library id `bohio-vnc-plugin`, version the workspace's. Provider ids `vnc`, `idrac`, both desktop sources.
- A node opens a desktop without anybody to ask, and neither provider has a password setting: a server that asks for a
  password, and every iDRAC, is refused.
- Not the workspace's lints: the entry symbols are `no_mangle`, so the crate holds the `unsafe` code guatiao's `providers!` macro
  generates (guatiao's, not this repository's; `crates/bohio/tests/unsafe_files.rs` does not see it). Nothing depends on this crate.
