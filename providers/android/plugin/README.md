# bohio-android-plugin

[![Version](https://img.shields.io/crates/v/bohio-android-plugin.svg)](https://crates.io/crates/bohio-android-plugin)
[![Rust version](https://img.shields.io/crates/msrv/bohio-android-plugin.svg)](https://crates.io/crates/bohio-android-plugin)
[![License: MPL-2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/Boriken-Dev/bohio/blob/main/LICENSE)
[![Docs](https://img.shields.io/docsrs/bohio-android-plugin)](https://boriken-dev.github.io/bohio/rust/bohio_android_plugin/)
[![CI](https://img.shields.io/github/actions/workflow/status/Boriken-Dev/bohio/test.yml)](https://github.com/Boriken-Dev/bohio/actions/workflows/test.yml)

The `adb-shell`, `android` and `adb-phones` providers of [Bohío](https://github.com/Boriken-Dev/bohio) (an Android phone reached
over adb) **built as a library a node maps at start**: a `cdylib` and nothing else. Documentation:
<https://boriken-dev.github.io/bohio/rust/bohio_android_plugin/>.

## Features

- One library that offers providers `adb-shell` (the phone's shell) and `android` (its screen): name the file, or a directory
  holding it, in `[providers] paths`.
- It declares `adb-phones` (the phones adb knows) too, which a node does not carry: discovery is for a program that links
  `bohio-android`.
- The `bohio` program does not build them in: a node has them only by loading this library.

## Installation

Build the library from a checkout of the repository:

```text
cargo build --release -p bohio-android-plugin
```

The built library is a `.so`, `.dll` or `.dylib` in the target directory: copy it where the node's `[providers] paths` names.

## Quick start

```toml
[providers]
paths = ["/usr/local/lib/bohio/providers"]   # a file, or a directory of libraries

[source.phone-shell]
provider = "adb-shell"
serial = "emulator-5554"       # as `adb devices` names it; left out: the only one

[source.phone-screen]
provider = "android"
serial = "emulator-5554"

[access]
terminal = ["native", "phone-shell"]
desktop = ["native", "phone-screen"]
```

`bohio providers` lists each library the node loaded, with its digest.

## API overview

None: this crate has no Rust API. It exports guatiao's entry symbol and declares the providers. Its `AGENTS.md` is its header.

## Development

```text
cargo fmt --all --check
cargo clippy -p bohio-android-plugin --all-targets -- -D warnings
cargo test -p bohio-android-plugin
RUSTDOCFLAGS="-D warnings" cargo doc -p bohio-android-plugin --no-deps
```

### Releasing

Nothing is published to a registry: the workspace depends on git revisions, and a `v*` tag of the repository builds the release
archives.

## License

MPL-2.0.
