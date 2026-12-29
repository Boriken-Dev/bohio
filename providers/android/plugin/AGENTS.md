# `bohio-android-plugin` — API header

A `cdylib` and nothing else: no Rust API. It exports guatiao's entry symbol and declares the three adb providers
(`bohio_android::AdbShell`, `bohio_android::Android`, `bohio_android::AdbPhones`); a node with `[providers] paths = [..]` naming
the file maps it and offers providers `adb-shell` and `android` (settings: `providers/android/AGENTS.md`). The `bohio` program
does not build them in.

- Library id `bohio-android-plugin`, version the workspace's. Provider ids `adb-shell` (terminal), `android` (desktop),
  `adb-phones` (discovery).
- A node carries no discovery: `adb-phones` cannot be configured as a `[source]`.
- The adb server, and scrcpy's server file for the screen, are those of the machine the node runs on.
- Not the workspace's lints: the entry symbols are `no_mangle`, so the crate holds the `unsafe` code guatiao's `providers!` macro
  generates (guatiao's, not this repository's; `crates/bohio/tests/unsafe_files.rs` does not see it). Nothing depends on this crate.
