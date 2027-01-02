# `bohio` — API header

Header-file-style reference for the `bohio` crate: every public item with its signature, contract and gotchas, so the
crate can be used without reading its source. It ships inside the package with the module headers listed below, and is self-contained. Development documentation lives
with the source at <https://github.com/Boriken-Dev/bohio>.

| Feature | Adds | Needed for | Default |
| --- | --- | --- | --- |
| `node` | everything but `access::Native`: modules `config`, `control`, `exec`, `forward`, `fs`, `gateway`, `git`, `gui`, `info`, `limit`, `link`, `listen`, `local`, `mcp`, `media`, `node`, `ownership`, `pair`, `peer`, `policy`, `power`, `profile`, `secret`, `session`, `shell`, `stats`, `vscode`, the registry (`access::Sources` and the rest of `access`), `Config`, `Grant`, `Peers`; `bohio-client`, `bohio-transfer`, `coqui-*`, `cabuya`, `rustls`, `toml*`, `anycfg`, `globset`, `regex`, `sysinfo`, `x509-parser`; every other feature but `gui-wayland` implies it | a node, and its configuration | on |
| `cli` | module `cli`, the `bohio` binary; `clap`, `tracing-subscriber`, `crossterm`, `ctrlc`, and `notify` | the command | on |
| `programs` | `guatiao-source-remote`: provider programs (`[[providers.program]]`) and libraries run in a process of their own (`isolate`, `isolated`); builds libffi (`configure` and `make` outside MSVC); without it `Sources::libraries` reports each as `failed` | provider programs | on with `cli` |
| `gui` | snapshot encoding (`image`: PNG, JPEG; `image-webp`: lossless WebP), and a watch's tiles and rectangle encodings (`bohio-transfer/screen`); without it a snapshot and a watch are `unsupported` | `bohio-gui/1` | on |
| `gui-wayland` | on Linux, `gui::{WaylandDesktop, WaylandSettings, Persist}`: a Wayland session through `xdg-desktop-portal` (`ashpd`, `pollster`) and a PipeWire stream (`pipewire`); it links the system libpipewire-0.3 (pkg-config, libclang), so glibc builds only, and it does nothing off Linux | a Wayland desktop | off |
| `ssh` | `bohio-ssh`: the `ssh` provider (`[source.NAME] provider = "ssh"`): a machine reached over SSH as terminal and exec sources, registered with the built-in providers | the machine's terminal and processes | on (in `default`, not implied by `cli`) |
| `smb` | `bohio-smb`: the `smb` provider (`[source.NAME] provider = "smb"`): a share of an SMB server as a files source, registered with the built-in providers (a build without it can load the same provider as a library, `[providers] paths`); needs Rust 1.90 | the files of a share | off |
| `winrm` | `bohio-winrm`: the `winrm` provider (`[source.NAME] provider = "winrm"`): a Windows machine over WinRM as terminal and exec sources, registered with the built-in providers (a build without it can load the same provider as a library, `[providers] paths`); needs Rust 1.100 | that machine's PowerShell prompt and processes | off |
| `nt` | `bohio-nt`: the `nt` provider (`[source.NAME] provider = "nt"`): one Windows machine as desktop, exec, terminal, files and power sources with one account, registered with the built-in providers (a build without it can load the same provider as a library, `[providers] paths`); needs Rust 1.100 | that machine's screen, prompt, processes, files and power | off |
| `serial` | `bohio-serial`: the `serial` terminal provider (`[source.NAME] provider = "serial"`), registered with the built-in providers (a build without it can load the same provider as a library, `[providers] paths`) | a serial console | on (in `default`, not implied by `cli`) |
| `zstd` | `bohio-transfer/zstd`, `bohio-client/zstd`: Zstandard through the C library (compiles C with `cc`); without it `zstd` is not offered and `lz4` and `deflate` remain | compression with zstd | on |
| `zstdmt` | `zstd` and `bohio-transfer/zstdmt`: zstd worker threads | `[compression] workers` above 0 | off |
| `notify` | `gui::DesktopNotifier` (`notify-rust`) | the desktop notice of the presence indicator | on with `cli` |
| `guacara` | `cli`, and `secret:NAME/ITEM#FIELD` references read from the vaults of `[secrets.vault.<name>]` (`guacara`, `guacara-providers`: a sealed file, the system's store, a Bitwarden server, another program's or machine's vaults; an HTTP client with them); without it the command refuses such a reference | a source's password kept in a vault | off |

MSRV Rust 1.89 (1.90 with feature `smb`, 1.100 with feature `winrm` or `nt`). Without `node` (`default-features = false`) the library is `access::{Native, NativeSettings, NATIVE_ID, DesktopOf, code_of, gui_error}` and nothing else public; it depends on `bohio-api`, `bohio-proto`, `bohio-x11`, `guatiao`, `cap-std`, `cap-fs-ext`, `rustix` or `win32job`, `serde`, `thiserror` and `tracing` (about 70 crates on Linux; the node build is about 290). `src/knobs.rs` holds the settings types it shares with `config` (`HostDeath`, `Span`, `WindowsCapture`) and `src/hostfs.rs` the confined file calls. With `node`, a library-only build depends on `bohio-proto`, `bohio-client` (the link and its relay),
`coqui-transport`, `cabuya` (with `sealed`), `coqui-peer` and `coqui-transport-pipe` (each a git revision; one copy of each builds), `serde`, `toml`,
`thiserror`, `tracing`, `anycfg` (the layers) and `toml_edit` (in-place edits of a peer table), `cap-std` and `cap-fs-ext` (confined file access), `bohio-transfer` (digests), and `rustix` (Unix) or
`win32job` (Windows). Version `0.0.0-alpha.0`, not published.

Imports: the root holds `Config`, `ConfigError`, `Environment`, `Grant`, `Peers`, `Permission`. Public modules:
`access`, `config`, `control`, `exec`, `forward`, `fs`, `gateway`, `git`, `gui`, `info`, `limit`, `link`, `listen`, `local`, `mcp`, `media`, `node`, `ownership`, `pair`, `peer`, `policy`, `power`, `profile`, `secret`, `session`, `shell`, `stats`, `vscode`, `cli` (feature `cli`). `unsafe_code` is denied crate-wide, forbidden in every module that needs none, and allowed only in the ten files of the table below, whose reasons `tests/unsafe_files.rs` records. The library prints nothing, reads no environment variable and installs no logger; it starts threads only inside
`exec::serve`, `shell::serve`, the transfer and control engines, `node::Node` (a thread per connection, per stream and per relay) and
`pair::Armed` waits and the pairing a node answers.

| File with `unsafe` | What it does |
| --- | --- |
| `platform/guard.rs` | the Unix guardian (fork) |
| `platform/winproc.rs` | CreateProcessW with handle and job lists, console events |
| `platform/winacl.rs` | the security API: an access list read for the owner check, and `ReplaceFileW` keeping a replaced file's own list |
| `platform/winfs.rs` | NT handle-relative filesystem calls (its buffers are built in `platform/winfs_layout.rs`, which forbids `unsafe`) |
| `platform/gui/windows.rs` | SendInput, session, clipboard |
| `platform/gui/windows_clipboard.rs` | the Windows clipboard: its formats and the global blocks its content is in |
| `platform/gui/windows_sound.rs` | what a Windows computer plays, captured from the default output device (WASAPI loopback) |
| `platform/gui/windows_capture.rs` | DXGI and GDI |
| `platform/gui/macos.rs` | ScreenCaptureKit and Core Graphics |
| `platform/gui/macos_sound.rs` | what a Mac plays, captured by ScreenCaptureKit |

## Module headers

Each module's API header sits beside its code and ships in the package with this one.

| Header | Covers |
| --- | --- |
| `src/config/AGENTS.md` | `bohio.cfg`: every setting and default, the layers, `bohio::profile`, and the peer grants (`bohio::policy`, `[peer.<id>]`) |
| `src/access/AGENTS.md` | sources and the providers behind them (`[source.<name>]`, `[access]`), power, media, secrets and the console |
| `src/exec/AGENTS.md` | `bohio-exec/1`: running a program in a tree of its own |
| `src/shell/AGENTS.md` | `bohio-shell/1`: a program on a terminal |
| `src/session/AGENTS.md` | detached sessions and `bohio-attach/1` |
| `src/fs/AGENTS.md` | files: the roots, transfers, trees and bundles, search and follow |
| `src/forward/AGENTS.md` | `bohio-connect/1`, `bohio-listen/1` and `bohio-accept/1`, the rules, and the forwards a peer's table keeps up |
| `src/gui/AGENTS.md` | the desktop: `bohio-gui/1`, the backends, the per-user helper and the helper on another machine |
| `src/cli/AGENTS.md` | the `bohio` command |
| `src/AGENTS.md` | the single-file modules: `control`, `info`, `limit`, `node`, `link`, `peer`, `pair`, `listen`, `local`, `mcp` |

Exit status: 0 success, 1 the operation failed (one line on standard error), 2 the invocation was wrong; `remote exec` exits with the program's.

## Environment variables

| Name | Effect |
| --- | --- |
| `BOHIO_CONFIG` | the one configuration layer when `--config` is not given; must exist when set |
| `BOHIO_LOG` | log level or filter for standard error, default `warn` (`trace` shows every link event; none holds a secret) |
| `NO_COLOR` | set: no colour in log lines |
| `BOHIO_TRUST_OWNER` | accounts (comma separated) whose ownership of the lowest layer, its directory and the system file counts as the operator's; every command reads it, `serve --trust-owner` is the same |
| `PATH` | where shells are looked for in `info`, and the programs a grant lists by `exec` and `shell` |
| `DISPLAY`, `WAYLAND_DISPLAY`, `XDG_SESSION_TYPE`, `XDG_SESSION_ID` (Unix) | whether a desktop is reachable and which: the command fills `[source.native]`'s `x11_display`, `x11_wayland` and `x11_session` from them when the file leaves them out; `gui-helper` names its session by `XDG_SESSION_ID` or `DISPLAY` |
| `SESSIONNAME` (Windows), `USERNAME`, `USER` | the session and the account `gui-helper` reports to the node |
| `SystemRoot` (Windows) | where the system's own programs are looked for |
| `CREDENTIALS_DIRECTORY` | the directory a `credential:NAME` secret is a file of (set by systemd's `LoadCredential`) |
| `APPDATA`, `LOCALAPPDATA`, `ProgramData` (Windows); `XDG_CONFIG_HOME`, `XDG_DATA_HOME`, `HOME` (Unix) | where the user's and the system's configuration files and the data directory are looked for |

## Gotchas

- Nothing logs a key, a PIN or a request: link events carry a peer id and a protocol name, and `bohio pair` writes the PIN to standard output
  only. `tests/link.rs` captures every process's log at `trace` and fails when a PIN or any stored key bytes appear in it. `bohio` has no
  invitation flow, so there is no invitation secret.
- A peer id is public; `bohio peer list` and the log print them. A key that proves itself and is not accepted is recorded under the connection's source
  address, so a flood from one source cannot fill the waiting list for the others.
- A revoked peer's link ends at its key check (`[link] key_recheck`, `2 x recheck` unset) at the latest; its streams end at the first re-check or at that check, whichever comes first, and either way hear a revoke.
- `bohio serve` stops only when killed: the exec trees it started are ended when the stream drops, and on Windows by the job object when the
  process dies; on Unix a killed host leaves nothing to end them.
- A loopback connect to a closed port in the ephemeral range can connect a socket to itself; opening a `tcp://` address refuses one.
