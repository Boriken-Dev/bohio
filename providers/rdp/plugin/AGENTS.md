# `bohio-rdp-plugin` — API header

A `cdylib` and nothing else: no Rust API. It exports guatiao's entry symbol and declares the `rdp` provider (`bohio_rdp::Rdp`);
a node with `[providers] paths = [..]` naming the file maps it and offers provider `rdp` (settings: `providers/rdp/AGENTS.md`).
The `bohio` program does not build it in. MSRV Rust 1.94.

- Library id `bohio-rdp-plugin`, version the workspace's. Provider id `rdp`.
- A node opens a desktop without anybody to ask: the `[source]` names the user and the password, and the certificate is
  vouched for or pinned.
- Not the workspace's lints: the entry symbols are `no_mangle`, so the crate holds the `unsafe` code guatiao's `providers!` macro
  generates (guatiao's, not this repository's; `crates/bohio/tests/unsafe_files.rs` does not see it). Nothing depends on this crate.
