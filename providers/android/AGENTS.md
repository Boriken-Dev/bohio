# `bohio-android` — API header

Header-file-style reference for the `bohio-android` crate: the `adb-shell`, `android` and `adb-phones` providers of the
`bohio_terminal`, `bohio_desktop` and `bohio_discovery` kinds, with every setting and gotcha, so it can be configured and embedded
without reading its source. Development documentation lives with the source at
<https://github.com/Boriken-Dev/bohio>.

No Cargo features. MSRV Rust 1.89. Depends on `bohio-api` (the kinds). `unsafe` code is forbidden.
Version `0.0.0-alpha.0`, not published.

Imports: the root holds `AdbShell`, `Android`, `AdbPhones` (the providers), `AdbShellConfig`, `AndroidConfig`, `AdbPhonesConfig` (their
settings) and `library` (written by `guatiao::local_providers!`: `registry.register_local("bohio-android", bohio_android::library)`).
A node does not have them built in: it loads `bohio-android-plugin`, and carries the shell and the screen, not the discovery.

```rust
pub struct AdbShellConfig { pub serial: Option<String>, pub adb: Option<String>, pub adb_server: String, pub connect_timeout: Interval }
pub struct AndroidConfig { pub serial: Option<String>, pub adb: Option<String>, pub adb_server: String, pub connect_timeout: Interval,
                           pub server_file: Option<String>, pub server_version: Option<String>, pub max_size: Option<u64>,
                           pub max_fps: Option<u64>, pub bit_rate: Option<u64>, pub stay_awake: bool }
pub struct AdbPhonesConfig { pub adb: Option<String>, pub adb_server: String, pub connect_timeout: Interval }
impl TryFrom<AndroidConfig> for Android        // and likewise for the others; BAD_VALUE names what is wrong
impl TerminalSource for AdbShell   // offers read, write, programs, resize, exit_status; lacks signals, break, line
impl DesktopSource for Android     // offers capture, input, clipboard, news, refresh, sound, video
impl DiscoverySource for AdbPhones // offers watch; lacks asks
```

The screen lacks `resize`, `pointer_picture`, `clipboard_formats`, `lock_detection` and `multi_display`.

| Key | Provider | Default | Meaning |
| --- | --- | --- | --- |
| `serial` | `adb-shell`, `android` | the only one | the phone as `adb devices` names it, one word |
| `adb` | all | looked for | the adb program that starts the server; looked for on `PATH` and where Android's tools are put |
| `adb_server` | all | `"127.0.0.1:5037"` | where adb's server listens, an address and a port |
| `connect_timeout` | all | `"15s"` | how long one request may take; not zero |
| `server_file` | `android` | looked for | scrcpy's `scrcpy-server` file, 4.0 or later |
| `server_version` | `android` | from the file | that file's version; absent, the one in its name, or what the file says |
| `max_size` | `android` | the screen's | the longer side of the video, at most; above zero |
| `max_fps` | `android` | none | pictures of the video a second, at most; above zero |
| `bit_rate` | `android` | 8 million | bits of the video a second; above zero |
| `stay_awake` | `android` | `false` | the phone does not sleep while it is shown and charges |

No setting is sensitive.

The shell:

- With Android 7 or later it has a terminal, a size and an exit status; before that it carries bytes only.
- A program's arguments are quoted and run with `exec`; the working directory and environment are set first. With no program, the only
  kind is none or `sh`. A connection lost without an exit ends as `lost`.

The screen:

- One display, named `0`. Capture is the phone's `screencap` as RGB8; a phone turned during a capture is `BUSY`. Changes are noticed by a
  small video, or, on a phone that cannot encode one, by marking the screen changed every second.
- Pointer: left is a finger, right is Back, middle is Home, forward is Recent apps. Text past U+024F is pasted through the clipboard.
  At most 100 clicks or notches per event.
- A view-only open sends no input and sets no clipboard. An open asks nobody.
- Sound is Android 11 and later, and the phone is silent while somebody listens: opus or PCM at 48000 Hz, at most 1s kept. A phone that
  cannot is `unsupported`.
- Video is the phone's encoder: h264, hevc, av1, vp8 or vp9, each watcher with a server of its own, at most 8 MiB or 240 packets kept.
- scrcpy's server is put on the phone under `/data/local/tmp/` while it is shown.

Discovery: lists what adb knows, cable or paired over the network, with its state (`device`, `unauthorized`, `offline`, ...). Only a
phone in state `device` gets the ways `adb://SERIAL` and `adb+shell://SERIAL`.

Gotchas: the phone has to trust the computer whose adb server is used, and asks its owner once. The adb server and scrcpy's file are
those of the computer the source runs on.

Tests: `tests/android.rs`, the providers against a phone in the test's own process (`tests/phone/`: adb's server and scrcpy's behind
it). `tests/real_phone.rs` is ignored unless a phone is there (`PHONE_SERIAL`, `PHONE_ADB_SERVER`, `SCRCPY_SERVER`, `PHONE_VIDEO=1`); it
changes the clipboard and presses and types nothing.
