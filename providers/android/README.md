# bohio-android

[![Version](https://img.shields.io/crates/v/bohio-android.svg)](https://crates.io/crates/bohio-android)
[![Rust version](https://img.shields.io/crates/msrv/bohio-android.svg)](https://crates.io/crates/bohio-android)
[![License: MPL-2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/Boriken-Dev/bohio/blob/main/LICENSE)
[![Docs](https://img.shields.io/docsrs/bohio-android)](https://boriken-dev.github.io/bohio/rust/bohio_android/)
[![CI](https://img.shields.io/github/actions/workflow/status/Boriken-Dev/bohio/test.yml)](https://github.com/Boriken-Dev/bohio/actions/workflows/test.yml)

Providers for [Bohío](https://github.com/Boriken-Dev/bohio): **an Android phone reached over adb**: its shell, and its screen, sound
and clipboard by [scrcpy](https://github.com/Genymobile/scrcpy)'s server. Nothing is installed on the phone.
Documentation: <https://boriken-dev.github.io/bohio/rust/bohio_android/>.

## Features

- `adb-shell`: the phone's shell, or a program on it, with its exit status.
- `android`: the screen, with touches and keys, the clipboard, sound (Android 11 and later) and video.
- `adb-phones`: the phones adb knows, on a cable or paired over the network.
- The phone has to trust this computer, which it asks its owner once.

## Installation

```text
cargo add bohio-android --git https://github.com/Boriken-Dev/bohio
```

| Item | Purpose |
| --- | --- |
| the `adb-shell` provider | a `bohio_terminal` source: a phone's shell |
| the `android` provider | a `bohio_desktop` source: a phone's screen |
| the `adb-phones` provider | a `bohio_discovery` source: the phones there are |

`providers/android/AGENTS.md` is the API header and lists every key.

The `bohio` program does not build them in: a node loads `bohio-android-plugin` as a library (`[providers] paths`), and a program
links this crate.

## Quick start

```toml
[source.phone-shell]
provider = "adb-shell"
serial = "emulator-5554"       # as `adb devices` names it; left out: the only one

[source.phone-screen]
provider = "android"
serial = "emulator-5554"
max_size = 1280                # the longer side of the video

[access]
terminal = ["native", "phone-shell"]
desktop = ["native", "phone-screen"]
```

## API overview

`AdbShell`, `Android` and `AdbPhones` are the sources, each made from its settings with `try_from`; every setting is optional.
adb's own server on this computer is asked for the phone, and started when it is not running. The screen needs scrcpy's server file
(scrcpy 4.0 or later), looked for beside adb and on the search path unless `server_file` names it. A node carries the shell and the
screen, not the phone list.

## Development

```text
cargo fmt --all --check
cargo clippy -p bohio-android --all-targets -- -D warnings
cargo test -p bohio-android
RUSTDOCFLAGS="-D warnings" cargo doc -p bohio-android --no-deps
```

### Releasing

Nothing is published to a registry: the workspace depends on git revisions, and a `v*` tag of the repository builds the release
archives.

## License

MPL-2.0.
