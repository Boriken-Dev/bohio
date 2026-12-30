# Bohío: repository orientation

Contributor guidance for this checkout. Each crate has an `AGENTS.md` API header beside its README.

| Header | Covers |
| --- | --- |
| `crates/bohio-proto/AGENTS.md` | the wire types and the CBOR codec |
| `crates/bohio-api/AGENTS.md` | the provider kinds (terminal, desktop, power, media, exec, files) a node reaches its system through, and their contract suite |
| `crates/bohio-transfer/AGENTS.md` | the digests, computed in one pass, the compression codecs, the delta matcher and the screen encodings (no I/O of its own) |
| `crates/bohio-client/AGENTS.md` | the Rust client, the `Open` trait, the proven `Connection` and the bounded `Relay`; it lists the module headers under `crates/bohio-client/src/` |
| `crates/bohio/AGENTS.md` | the host library: features, imports, environment variables; it lists the module headers under `crates/bohio/src/` (configuration, peer grants, engines, desktop, node, the `bohio` command) |
| `crates/bohio-x11/AGENTS.md` | the `Desktop` trait and the X11 backend that runs over any stream |
| `clients/vscode/AGENTS.md` | the VS Code extension: a Bohío host as a remote window, its commands, settings and modules |
| `providers/ssh/AGENTS.md` | the `ssh` provider: every setting of a machine reached over SSH |
| `providers/ssh/plugin/AGENTS.md` | the `ssh` provider as a library a node maps at run time |
| `providers/smb/AGENTS.md` | the `smb` provider: every setting of a share reached over SMB |
| `providers/smb/plugin/AGENTS.md` | the `smb` provider as a library a node maps at run time |
| `providers/winrm/AGENTS.md` | the `winrm` provider: every setting of a Windows machine reached over WinRM |
| `providers/winrm/plugin/AGENTS.md` | the `winrm` provider as a library a node maps at run time |
| `providers/nt/AGENTS.md` | the `nt` provider: every setting of one Windows machine as one source |
| `providers/nt/plugin/AGENTS.md` | the `nt` provider as a library a node maps at run time |
| `providers/terminal/serial/AGENTS.md` | the `serial` terminal provider: every setting of a serial console |
| `providers/terminal/serial/plugin/AGENTS.md` | the `serial` provider as a library a node maps at run time |
| `providers/android/AGENTS.md` | the adb providers: every setting of an Android phone's shell, screen and list |
| `providers/android/plugin/AGENTS.md` | `bohio-android-plugin`: the same as a library a node maps at run time |
| `providers/ipmi/AGENTS.md` | the `ipmi` provider: every setting of a server's management controller |
| `providers/ipmi/plugin/AGENTS.md` | `bohio-ipmi-plugin`: the same as a library a node maps at run time |
| `providers/proxmox/AGENTS.md` | the Proxmox VE providers: every setting of a cluster and its machines |
| `providers/proxmox/plugin/AGENTS.md` | `bohio-proxmox-plugin`: the same as a library a node maps at run time |
| `providers/rdp/AGENTS.md` | the `rdp` provider: every setting of a desktop reached over RDP |
| `providers/rdp/plugin/AGENTS.md` | `bohio-rdp-plugin`: the same as a library a node maps at run time |
| `providers/redfish/AGENTS.md` | the `redfish` provider: every setting of a Redfish management controller |
| `providers/redfish/plugin/AGENTS.md` | `bohio-redfish-plugin`: the same as a library a node maps at run time |
| `providers/telnet/AGENTS.md` | the `telnet`, `rfc2217` and `serial-tcp` providers: every setting |
| `providers/telnet/plugin/AGENTS.md` | `bohio-telnet-plugin`: the same as a library a node maps at run time |
| `providers/vnc/AGENTS.md` | the `vnc` and `idrac` providers: every setting |
| `providers/vnc/plugin/AGENTS.md` | `bohio-vnc-plugin`: the same as a library a node maps at run time |

## Layout

One Cargo workspace (`Cargo.toml`, one committed `Cargo.lock`: the repository builds a binary), and a second one in `app/`.

| Path | What |
| --- | --- |
| `.github/actions/sdk/` | the composite action that installs the SDKs of `tools/sdk.lock` for a job |
| `.github/workflows/` | `test.yml`, `release.yml`, `docs.yml` and `bench.yml` (below) |
| `app/` | the desktop and phone app over these crates, in Rust and Flutter: a Cargo workspace of its own that no build, vendored dependency or minimum Rust version of the node takes part in; its `AGENTS.md` says how it is built |
| `benchmarks/` | `README.md` (schema, scenarios, reproduce), `netem.sh` (emulated links), `scenarios.sh`, `summarize.py`, committed `results/` |
| `crates/bohio/` | host library (engines, `platform`, configuration, grants, `link`, `peer`, `serve`) and the `bohio` binary behind feature `cli` |
| `crates/bohio/examples/support/painted.rs` | the in-memory desktop the GUI tests paint on (included with `#[path]`; no screen is touched) |
| `crates/bohio/tests/plugin_{echo,exec,other}/` | provider libraries the plugin tests build and load (`cdylib` members of the workspace) |
| `crates/bohio-api/` | the provider kinds (guatiao): terminal, desktop, power, media, exec and files sources, their models and the contract suite every provider passes; in-memory test sources behind feature `testing` |
| `crates/bohio-bench/` | the benchmark harness (`publish = false`): scenarios over a link, a raw TCP control, result files |
| `crates/bohio-client/` | Rust client over a `coqui_transport::Channel`; the link is an `Open`, a caller's or `connect::Connection` |
| `crates/bohio-proto/` | wire types and codec, no I/O, for any client |
| `crates/bohio-transfer/` | byte-level work with no I/O: digests of ten algorithms in one pass, and zstd, LZ4 and deflate compression |
| `crates/bohio-x11/` | the `Desktop` trait and the X11 backend, over any stream (an X display, or another machine's through an SSH channel) |
| `clients/vscode/` | the VS Code extension `bohio-remote` (plain JavaScript, no dependencies): a remote resolver for `bohio+NAME`, the pairing and connect commands, the hosts view, and the VSIX packer; `npm test` there runs its tests (the end-to-end one uses the built `bohio` and `vscode_server` example) |
| `docs/`, `mkdocs.yml` | the narrative site: the protocol (the wire, in CDDL), security, providers, agent tools and the hostctl mapping; the Rust API reference is published under `/rust/` |
| `examples/bohio.cfg` | every setting with its default |
| `packaging/` | the systemd units (`systemd/bohio.service`, the GUI helper's, and `systemd/own-desktop/`: user units that run a node on the person's own desktop), the launchd plists (`launchd/`), the Windows service wrapper of the GUI helper (`windows/`) and the container image (`container/Containerfile`); the Windows service itself is `bohio service` |
| `providers/mdns/` | `bohio-mdns`: the `mdns` discovery provider, the machines that announce themselves on the local network (Bonjour); for a program that searches in its own process, since a node does not carry the kind yet |
| `providers/ssh/` | `bohio-ssh`: the `ssh` provider, another machine's terminal, processes and files through SSH (russh over ring), with `plugin/` as the same provider as a library |
| `providers/smb/` | `bohio-smb`: the `smb` provider, the files of a share of an SMB 2 or 3 server (`smb2`; Rust 1.90), with `plugin/` as the same provider as a library; `bohio` builds it in only with feature `smb` |
| `providers/winrm/` | `bohio-winrm`: the `winrm` provider, a Windows machine's PowerShell prompt and processes over WinRM (`psrp-rs`, `sspi`; Rust 1.100), with `plugin/` as the same provider as a library; `bohio` builds it in only with feature `winrm` |
| `providers/nt/` | `bohio-nt`: the `nt` provider, one Windows machine as one source (desktop by `bohio-rdp`, exec and terminal by `bohio-winrm`, files by `bohio-smb`, power by `shutdown.exe`), with `plugin/` as the same provider as a library; `bohio` builds it in only with feature `nt` |
| `providers/terminal/serial/` | `bohio-serial`: the `serial` terminal provider, the console of a system reached through a serial line (a provider is an ordinary library; `plugin/` crates come with run-time loading) |
| `providers/android/` | `bohio-android`: the adb providers: an Android phone's shell and screen, and the phones there are; `plugin/` is the same as a library, and the `bohio` program does not build it in |
| `providers/ipmi/` | `bohio-ipmi`: the `ipmi` provider: a server's serial console and power through its management controller; `plugin/` is the same as a library, and the `bohio` program does not build it in |
| `providers/proxmox/` | `bohio-proxmox`: the Proxmox VE providers: a cluster's machines, their screens, serial ports and power; `plugin/` is the same as a library, and the `bohio` program does not build it in |
| `providers/rdp/` | `bohio-rdp`: the `rdp` desktop provider: a machine that speaks RDP (Rust 1.94); `plugin/` is the same as a library, and the `bohio` program does not build it in |
| `providers/redfish/` | `bohio-redfish`: the `redfish` provider: the servers behind a Redfish controller, their power and virtual media; `plugin/` is the same as a library, and the `bohio` program does not build it in |
| `providers/telnet/` | `bohio-telnet`: the `telnet`, `rfc2217` and `serial-tcp` terminal providers; `plugin/` is the same as a library, and the `bohio` program does not build it in |
| `providers/vnc/` | `bohio-vnc`: the `vnc` and `idrac` desktop providers; `plugin/` is the same as a library, and the `bohio` program does not build it in |
| `tools/` | `build.py`, a copy of the release overlay's build tool (edited there, never here; `self check` holds it equal), its `build.cfg` and `sdk.lock`: the `deps` branch, the SDK lock, offline and release builds; `own_desktop_units.sh` proves the own-desktop units, `wayland_headless.sh` runs a command inside a headless sway |
| `vectors/` | the wire's messages as hex, written and checked by `crates/bohio-proto/tests/vectors.rs`; a clean tree after `cargo test` means they are current |

## Commands

From the repository root:

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --all-features
```

On Linux `--all-features` includes `gui-wayland`, which links the system libpipewire-0.3 (`pipewire-devel` or `libpipewire-0.3-dev`, and libclang);
a machine without it builds the workspace with `--features cli,serial,gui,notify,zstd,zstdmt,guacara` instead (feature names of `crates/bohio`). The Wayland
desktop's test runs inside `tools/wayland_headless.sh` (a headless sway with PipeWire and the portals): `tools/wayland_headless.sh cargo test -p bohio --features gui-wayland --test gui_wayland -- --test-threads=1`.

```bash
python tools/build.py self check        # the copy equals the overlay's
python tools/build.py sdk check --online # the lock agrees with the repository and with its publishers
python tools/build.py deps check         # the deps checkout covers Cargo.lock (--ref SHA for a commit)
python tools/build.py scan REF           # no archive, executable, key or opaque binary
python tools/build.py deps refresh       # after Cargo.lock changes: deps commits, then the pin; push deps before main
```

`docs/building.md` says what each is for; flags are in `--help`.

A narrow run of an integration test that starts the helper program needs it built first, because a test run builds examples
under another name: `cargo build -p bohio --example exec_helper`, then `cargo test -p bohio --test exec`. `tests/link.rs` also runs the
built `bohio` binary (cargo builds it for the test): `bohio serve` runs as a child on `127.0.0.1:0` and the file takes about a minute.

## Rules

- Operations are engines: each serves one operation over a `coqui_transport::Channel` with the caller's `Grant`, and is tested
  in-process over `coqui_transport::memory` channels. Nothing in an engine names a transport.
- One stream per operation; the open's metadata is the request. Control messages are CBOR with string keys, bulk bytes raw
  behind a one-byte tag. A client ignores fields it does not know.
- A peer is a `[peer.<id>]` table in `bohio.cfg` (layered: the system file, then the user's, merged by `config::Layers`); the table
  accepts the key and `allow` says what it may do. A peer with no `allow` gets nothing. Each stream is decided from the layers when it
  opens and every `[link] recheck` while it runs (`link::admission`, over the `Keys` and `Grants` a `node::Node` is given); a revoke ends
  what is running. The data directory holds state only: the identity and the waiting list.
- No hard-coded limits: every bound is a `bohio.cfg` setting with a documented default; the protocol's own constants are named
  and documented where they are defined.
- Threads, not Tokio: one thread per stream. Nothing buffers without bound; a full stream makes the sender wait. A link stream borrows
  its link, so an engine and a client reach it through a `bohio_client::relay::Relay` whose queues are `[link]` settings.
- A started process runs in a tree that is always ended: after it exits, when its stream closes and at its deadline, unless
  it runs as a session, which ends at its exit, `end_session`, its linger, a revoke or the host's stop (a session is the
  same engine on a channel nobody closes: `crates/bohio/src/session/`). A test that leaves a process behind fails.
- Tests that start processes use the `exec_helper` example, read with timeouts, and kill what they start.
- Nothing logs a key, a PIN or a token; argument vectors are never logged.
- `unsafe` is used only where no safe API does the job, and only in the files `crates/bohio/tests/unsafe_files.rs` lists with the reason each
  needed it, what was ruled out and whether Miri reaches it (none of the current files is Miri-reachable: every `unsafe` in them is a system
  call; the buffer layouts of `platform/winfs.rs` are in `platform/winfs_layout.rs`, which forbids `unsafe`). Every other crate forbids it;
  `bohio` denies it crate-wide and each of its modules that needs none forbids it (`platform/mod.rs` and `platform/gui/mod.rs` only deny,
  because listed files are their children). A file that gains or loses `unsafe` changes that list in the same commit.
  Miri, run locally, has nothing in the listed files to reach: no CI job runs it.
- Only text and images are committed.

## CI and release

- `.github/workflows/test.yml` runs fmt, clippy, the workspace tests, a check that `vectors/` is unchanged, strict rustdoc and
  `cargo check --workspace --no-default-features` and `cargo clippy -p bohio --no-default-features --lib` on Linux, Windows and
  macOS, on stable and 1.89, on demand and on `ci-*` tags or branches. Linux installs `socat` so the serial test runs, and its
  `gui-wayland` job runs the Wayland desktop's capture test inside `tools/wayland_headless.sh` (a headless sway with PipeWire and
  the portals).
- `test.yml` also runs `tools` (the copy, the SDK lock and the pinned deps commit), `offline` (a build from the deps branch in a
  namespace with no network, beside a control that must fail) and the release builds: a static musl archive per Linux
  architecture, Windows x64 and ARM64 archives, a universal macOS archive and a container image per architecture, each uploaded as an
  artifact. The matrix is `python tools/build.py release matrix`; CI never commits the deps branch.
- `.github/workflows/release.yml` (a `v*` tag, or on demand without publishing) calls `test.yml`, builds the docs strictly without
  deploying, then attaches every artifact and one `SHA256SUMS` to a GitHub release; nothing goes to a registry.
- `.github/workflows/bench.yml` is on demand only (`workflow_dispatch`; its inputs are listed in the file: the two refs, `samples`, `links`, `a_settings`, `features`, `b_features` and `extra_scenarios`): it measures on emulated links, alternating two refs, with a raw TCP control; never per push.
- `.github/workflows/docs.yml` builds the narrative site strictly with the Rust API reference and deploys Pages.

Nothing is published to a registry. The workspace depends on git revisions of the Coqui crates; a `v*` tag needs the maintainer's go-ahead.
