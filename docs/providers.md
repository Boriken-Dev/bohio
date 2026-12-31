# Sources and providers

A Bohío node reaches the system it is for through **sources**. A source is a configured instance of a **provider**, and each
thing a source gives is one of six **capabilities**, each a [guatiao](https://github.com/Boriken-Dev/guatiao) kind of the
`bohio-api` crate:

| Capability | Kind | A source is |
| --- | --- | --- |
| terminal | `bohio_terminal` (`TerminalSource`) | a console: a pseudo-terminal, a serial line, a BMC's serial-over-LAN |
| desktop | `bohio_desktop` (`DesktopSource`) | a screen with input: the node's own, a VNC or RDP server, a BMC's KVM |
| power | `bohio_power` (`PowerSource`) | the system's power: a BMC, a hypervisor, a smart switch |
| media | `bohio_media` (`MediaSource`) | virtual media: an image the system boots or installs from |
| discovery | `bohio_discovery` (`DiscoverySource`) | what can be reached: the machines that announce themselves on a network (`providers/mdns/`), phones on a cable; for a program that searches in its own process, a node does not carry it yet |
| exec | `bohio_exec` (`ExecSource`) | processes: the node's own operating system, or a machine reached over SSH |
| fs | `bohio_files` (`FilesSource`) | a directory tree: the node's own file system, or one reached over a protocol |

`native` is this node's own terminal and screen. It is a provider of the same kinds as any other, registered the same way, so
nothing a node can do is reachable only because it is built in. Processes are a capability like the others: `native` is the
first `exec` source, `[access] exec` lists the sources (`"native"` and `"none"` keep their meaning) and a request names one with
`source` (the default exec source when it names none). Files are a capability too: the filesystem engines (read,
write, list, walk, search, hash, delta, bundle, follow, move, copy) reach files only through `FilesSource`, and `native` is its
first provider. `[access] fs` lists the file sources (the first is the default; `"native"` and `"none"` keep their meaning).
A source opens a root as a directory handle and every name below it is resolved against that handle; `native` keeps the
operating system's directory-handle safety inside the provider (`describe` offers `confined`), and a source that resolves names
by path each call says so by lacking it. `[source.native] list_chunk` (`256`) is how many directory entries one read of a
listing returns.

A node serves **one system**: several sources of a capability are alternative paths to it (a serial port and serial-over-LAN
to the same machine). A node in front of many systems is several nodes.

## Configuring sources

```toml
[access]
terminal = ["console", "native"]   # the first is the default
desktop = []                       # this node serves no desktop
fs = "none"                        # files are not served at all
exec = "none"                      # or a list of sources: ["native"]

[source.console]
provider = "serial"
path = "/dev/ttyUSB0"
baud_rate = 115200
reopen_after = "1s"

[peer."sha256:..."]
allow = ["info", "shell", "session"]
sources = ["native"]               # beyond the default console
```

`[source.<name>]` names a provider and gives that provider's own keys; they are checked against the provider's schema before it
is built, so a misspelled key or a wrong type is `ConfigError::Invalid` naming `source.<name>.<key>`, and an unknown provider
lists the known ones. `native` takes no `provider` and no other. `[access]` lists the sources of each capability; the first is
the default. With no `[source]` and no `[access]` a node is what it always was: native for terminal, desktop, files and
processes.

A peer reaches **only each capability's default source** unless its table says `sources = [..]`; a source added to the node
later grants nobody anything. `info.access` lists, for a peer holding `info`, the sources its grant reaches with `provider`,
`default`, `available`, the `reason` when not, and what each `offers` and `lacks`; it is asked of the providers at every `info`
and never cached.

## Providers in the tree

| Crate, under `providers/` | Provider ids | Capabilities |
| --- | --- | --- |
| `bohio-serial` (`terminal/serial/`) | `serial` | terminal |
| `bohio-ssh` (`ssh/`) | `ssh` | terminal, exec, fs, desktop |
| `bohio-smb` (`smb/`, Rust 1.90) | `smb` | fs |
| `bohio-winrm` (`winrm/`, Rust 1.100) | `winrm` | terminal, exec |
| `bohio-nt` (`nt/`, Rust 1.100) | `nt` | desktop, terminal, exec, fs, power |
| `bohio-mdns` (`mdns/`) | `mdns` | discovery |
| `bohio-telnet` (`telnet/`) | `telnet`, `rfc2217`, `serial-tcp` | terminal |
| `bohio-ipmi` (`ipmi/`) | `ipmi` | terminal, power |
| `bohio-redfish` (`redfish/`) | `redfish` | discovery, power, media |
| `bohio-proxmox` (`proxmox/`) | `proxmox`, `proxmox-screen`, `proxmox-serial`, `proxmox-power` | discovery, desktop, terminal, power |
| `bohio-vnc` (`vnc/`) | `vnc`, `idrac` | desktop |
| `bohio-rdp` (`rdp/`) | `rdp` | desktop |
| `bohio-android` (`android/`) | `adb-shell`, `android`, `adb-phones` | terminal, desktop, discovery |

Each crate's `AGENTS.md` lists its settings. The `bohio` program builds `serial` and `ssh` in, by their features, and `smb`,
`winrm` and `nt` when built with the features of those names (not on by default: they need Rust 1.90, 1.100 and 1.100). It builds none of
`telnet`, `ipmi`, `redfish`, `proxmox`, `vnc`, `rdp` and `android`: a node loads each as the library `providers/<name>/plugin/`
([Loading a provider library](#loading-a-provider-library)), and a program links the crate. A node carries no discovery, and it opens
a desktop with nobody to ask: a desktop's settings must hold all it needs, the password among it (`password = "file:PATH"`).

An iPhone or iPad (screen, files, power, discovery) has a provider in a repository of its own under GPL-3.0-or-later,
[`bohio-ios`](https://github.com/Boriken-Dev/bohio-ios): a node loads it as a library too. It has not been tried with a phone yet.

## A share over SMB

`provider = "smb"` serves the files of one share of an SMB 2 or 3 server (Windows, Samba, a NAS) as a **files** source, with nothing of
Bohío installed there and without the operating system's SMB client. A node has it when built with feature `smb`, else by loading the
library `providers/smb/plugin/`.

```toml
[source.nas]
provider = "smb"
host = "nas.example"
share = "media"
root = "films"                # the folder that is the source's `/`; absent: the share's top
user = 'EXAMPLE\ada'          # or "ada" with `domain`, or "ada@example.com"
password = "file:/etc/bohio/nas.password"
# require_encryption = true   # refuse a server that cannot encrypt (SMB 2)

[access]
fs = ["native", "nas"]

[peer."sha256:..."]
allow = ["info", "fs.read"]
sources = ["nas"]
fs_roots = ["/"]              # directories of the share behind the source
```

The sign-in is NTLM with the password: there is no Kerberos and no guest access, every message is signed, and a sign-in the server
refuses is not tried again until the source is made again, since accounts lock. The source `lacks` `confined` (a junction on the server
can lead out of a root; the node's check is by path), `symlink`, `hard_link` and `set_mode`. A link of a Windows server is removed and
renamed as itself and a recursive removal never goes into one; a link a Samba server follows itself cannot be seen over SMB. Every key,
and what the source cannot do, is in `providers/smb/AGENTS.md`; `docs/security.md` says what a peer holding the source can do.

## A Windows machine over WinRM

`provider = "winrm"` reaches a Windows machine through WinRM by PowerShell remoting, with nothing of Bohío installed there: a
**terminal** source (a PowerShell prompt) and an **exec** source (programs). A node has it when built with feature `winrm`, else by
loading the library `providers/winrm/plugin/`.

```toml
[source.win]
provider = "winrm"
host = "win.example"
user = 'EXAMPLE\ada'          # or "ada" with `domain`, or "ada@example.com"
password = "file:/etc/bohio/win.password"
# tls = true                  # HTTPS on 5986; without it HTTP on 5985, every message sealed

[access]
exec = ["native", "win"]
terminal = ["native", "win"]

[peer."sha256:..."]
allow = ["info", "exec", "terminal"]
sources = ["win"]
```

`bohio remote HOST exec --source win -- whoami` runs a program; `bohio remote HOST shell --source win` opens the prompt. The account
must be an administrator of the server or a member of its Remote Management Users. The sign-in is NTLM or Kerberos; over HTTP nothing
unsealed is sent or taken, and a refused sign-in is not tried again until the source is made again.

A program's standard input, output and error are the bytes they were. The prompt's line is edited by the source; programs that draw the
screen do not work in it. WinRM holds output that keeps coming with pauses under about half a second until a pause or a full reply.
A server in Constrained Language Mode refuses to start programs. Every key, and what the source cannot do, is in
`providers/winrm/AGENTS.md`; `docs/security.md` says what a peer holding the source can do.

## One Windows machine

`provider = "nt"` is one Windows machine as one source, with one address and one account: its **desktop** over RDP, its
**exec** and **terminal** over WinRM, its **files** over SMB and its **power** (restart and shut down) by `shutdown.exe` over
WinRM. Each is the `rdp`, `winrm` or `smb` provider itself. A node has it when built with feature `nt`, else by loading the
library `providers/nt/plugin/`.

```toml
[source.pc]
provider = "nt"
host = "pc.example"
user = 'EXAMPLE\ada'
password = "file:/etc/bohio/pc.password"

[source.pc.smb]
share = "data"                # or shares = ["data", "media"]; without one there are no files

[source.pc.rdp]
fingerprint = "sha256:..."    # a node has nobody to ask about the certificate

[access]
desktop = ["native", "pc"]
exec = ["native", "pc"]
terminal = ["native", "pc"]
fs = ["native", "pc"]
power = ["pc"]
```

Each part's table (`rdp`, `winrm`, `smb`) takes that provider's own settings, without the address and the account, and
`enabled = false` turns it off. A part the machine does not offer is `unavailable` with the reason and the others work.
**Once the machine turned the password down, no part sends it again** until the source is made again. Where the machine gives no
reason, one more part tries it. `providers/nt/AGENTS.md` has the details and every other limit.

## A machine over SSH

`provider = "ssh"` reaches another machine through its SSH server, with nothing of Bohío installed there: a **terminal** source (a pty
running the account's login shell or a program), an **exec** source (programs with separate output and error) and a **files** source
(SFTP). One source is one connection to one host; `[access] terminal`, `exec` and `fs` list it beside `native`, and a peer's `sources`
names it.

```toml
[source.build]
provider = "ssh"
host = "build.example"
user = "ci"
agent = true                  # the keys of the ssh agent first (the OpenSSH pipe or Pageant on Windows, SSH_AUTH_SOCK elsewhere)
host_key = "sha256:..."       # or a known_hosts entry; "strict" is the default check
# max_channels = 8, sftp_in_flight = 16, sftp_packet = 32768, operation_timeout = "30s" ...

[access]
exec = ["native", "build"]
fs = ["native", "build"]
terminal = ["native", "build"]

[peer."sha256:..."]
allow = ["info", "exec", "fs.read", "fs.write", "shell"]
sources = ["build"]
fs_roots = ["/srv/work"]      # directories of the machine behind the source
```

A request names the source: `bohio remote HOST exec --source build -- uname -a`, `bohio remote HOST shell --source build` (its console),
`bohio remote HOST read --source build /srv/work/log` (and `write`, `hash`, `put`, `get`, `walk`, `glob`, `search`, `sync`), `source` on the
agent tools that touch files and on `exec`. A request that names none uses the capability's default source. The names of a files
source are POSIX paths whatever system the node runs on (`posix_paths`), and the peer's `fs_roots` are held to by the node on that
machine's paths. The source's `lacks` (in `info`) say what the server does not give: no `confined` (a link on the machine can lead out
of a root; the node's check is by path), and no `atomic_replace`, `hard_link`, `statvfs` or `sync` where the server lacks those SFTP
extensions. A server without `fsync@openssh.com` cannot flush a file, so with `[filesystem] sync_writes` (the default) every write to it is refused, naming that setting; `sync_writes = false` lets it through and is node-wide, so native writes are no longer flushed either. A source that cannot connect is `available = false` with the reason and the node starts all the same; every key is in
`providers/ssh/AGENTS.md`, and `docs/security.md` says what a peer holding the source can do (everything the account can) and what a host-key check
other than `strict` costs.

`login_shell_check = true` (the default) makes the source run one probe line when the first program or terminal command with words starts, and refuse every such start (`unsupported`, naming the shell) when the account's login shell does not read single quotes as a POSIX shell does. Every word is quoted for a POSIX shell, and under `fish`, `cmd.exe` or PowerShell a peer's argument could end the quote and run another command, so a program list would restrict nothing. `false` skips the probe and is logged `non-default:`.

### The machine's desktop over SSH

Two settings of an ssh source serve a desktop, with nothing of Bohío on the machine. Neither is on by default.

- `x11_display = ":0"` serves the machine's own X server as the source's **desktop**: the node opens a channel to the display's
  socket (`/tmp/.X11-unix/X0`, `x11_socket_dir`), reads the cookie `xauth list` gives for it (a machine without `xauth` is served
  without one) and runs the X11 backend on that stream. `[access] desktop` lists the source and a peer's `gui.view` and `gui.input`
  reach it. The screen is seen and clicked as the machine's own X session would be; the lock state of the machine's login session is
  not told (`lock_detection` is in `lacks`), and a Wayland-only machine has no X server to reach (its XWayland, such as WSLg's, serves
  the X windows alone).
- `x11_forward = true` makes the programs this source starts show their windows on **the node's own desktop** (the way `ssh -X` does):
  the machine's `sshd` needs `X11Forwarding yes` and an `xauth`, each program's X connections come back over the session and go to the
  node's display (`x11_local_display`, else the node's `DISPLAY`; at most `x11_max_connections` at once). It needs `x11_trusted = true`
  (the way `ssh -Y` does), because this build cannot ask the node's display for an untrusted authorization: a forwarded program can
  read and drive everything on the node's display (`docs/security.md`), so the node starts programs on the source only for a peer that holds `gui.view`, `gui.input` and `gui.clipboard`. A node with no X display (Windows) cannot forward.

### The machine's desktop through Bohío's helper

For a machine that is not an X server (a Windows or macOS desktop, a Wayland session) the node can run Bohío's GUI helper there
through the source: `[gui] source = ["build"]` (the name of an exec source; `"build=COMMAND"` names another command line than the
default `bohio gui-helper --stdio`; read from the lowest layer only) makes the node start the helper on the machine with the exec
source `build`, speak `bohio-gui-helper/1` over its standard input and output, and serve the machine's desktop as a session of
the node (listed as `exec:build`, then the helper's `--session` name). SSH's login replaces the pipe's account check
(`docs/security.md`). The node starts it again `source_retry` (`10s`) after it ends or could not start. `bohio` must already be on
the machine, or the node puts it there:

```toml
[gui]
source = ["build"]
helper_upload = ["build=/home/me/.cache/bohio"]
```

With a `helper_upload` entry for the source the default command is `{helper} gui-helper --stdio`, and a command of your own names
the file as `{helper}`.

`helper_upload` (`SOURCE=DIRECTORY`, or `SOURCE@FILES=DIRECTORY` to put the file through another files source; lowest layer only; empty by default, and then nothing is put anywhere) copies the node's own executable (`helper_binary` names another file) into the directory, in the files source's own syntax, each time the helper starts, and `{helper}` in the command is where it went. It is not an ssh feature: any `bohio_files` source can receive the file and any `bohio_exec` source runs it. The file is named for its SHA-256 (`bohio-helper-<16 hex digits>`), written as `.part` with mode `0700` and renamed, and a file of that name that holds the same bytes is used as it is. Three checks are strict by default and each has a setting that turns it off (logged `non-default:`; the cost of each is in `docs/security.md`): the file must be built for what the machine runs, found by comparing its header (ELF, Mach-O or PE) with `uname -sm` run through the exec source (`helper_upload_check_platform = false` for a machine with no `uname`); the directory must not be writable by another account, and its permissions must be reported (a Windows machine reports none: `helper_upload_shared_dir = true`); and a file of that name that is not the helper is not replaced (`helper_upload_overwrite = true`). The directory must exist.

## The console

A source that starts no program (a serial line) is reached with `bohio remote HOST console [--source NAME]`, which opens the
node's **console**, one session the node owns for each such source (`console:<source>`): its output is kept (`[sessions]
scrollback`), a newer attach supersedes an older one, a client's `kill` or a closed stream only detaches, and
`bohio remote HOST attach console:NAME --from OFFSET` (or an agent's `session_read`) reads what was kept. Leave `console` with
`Ctrl-]` then `q`; `Ctrl-]` then `b` sends a Break. `--line 9600,8N1,hardware` changes the line first (each part where it is named), for
everybody who uses it. A request to start a program (`shell`, `exec`) on a source that lacks `programs` is `unsupported`, naming the
source.

## Writing a provider

A provider is one type with the guatiao derives, one settings type and one implementation of a kind. This is
`crates/bohio/examples/provider_echo.rs`, compiled and run by `cargo run -p bohio --example provider_echo -- --peer ID`:

```rust,ignore
struct Echo { line: Arc<Line> }

impl TerminalSource for Echo {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        // A console says honestly what it cannot do: a peer reads it from `info` before it asks.
        Ok(SourceInfo::new("echo", &["read", "write"], &["resize", "signals", "exit_status", "programs"]))
    }

    fn open(&self, request: TerminalOpen) -> Result<Object<dyn Terminal>, ProviderError> {
        if request.program.is_some() {
            return Err(ProviderError::unsupported("the echo console starts no program"));
        }
        Ok(Session { /* .. */ }.into_object())
    }
}
```

- **Calls are synchronous.** The host calls a provider from a thread of its own; a provider that drives an async library runs it
  on threads of its own and blocks in the kind's method. A method documented as blocking (`read` with its `wait_ms`, a power
  `act`) is bounded by the host: `read` by its argument, a power or media call by `[power]` and `[media]` `action_timeout`.
- **`describe` is honest.** `lacks` names what the source cannot do in the kind's vocabulary (`bohio_api::vocab`), and the
  contract suite fails a source that says it lacks `resize` and takes one. `available: false` with a `reason` says the source
  cannot be used now (an unplugged adapter), as availability, not as a failure the first time it is used.
- **Settings are the provider's own type** with `ToValue`, `FromValue` and `Schema`, never a text field. A setting marked
  `#[schema(sensitive)]` holds a reference to a secret, never the secret (see Security).
- **Bounds are settings.** Every queue, interval and size a provider has is a key with a default.
- **A kind grows by appending** methods with a default body; a model grows by fields that default. Each kind's table hash is
  pinned by `crates/bohio-api/tests/kinds.rs`, and `bohio-api.kinds.json` describes the kinds for a provider written in another
  language.
- **Run the contract suite**: `bohio_api::contract::{terminal, desktop, power, media, exec, files}` over your source, with an endpoint your
  test starts (`socat` pseudo-terminals, a QEMU or VNC server in WSL, `bohio_api::testing`'s in-memory sources), never a production BMC.

A provider linked into the node is registered with `Sources::register_library` (a `guatiao::local_providers!` library) or given
as a value with `Sources::with_terminal` and its siblings, then made the default with `with_access`. `Node::with_sources` hands
the node its sources; `Node::with_secrets` says how secret references are read.

### Loading a provider library

A provider that is not linked into the node is a library the node maps at start. Nothing loads unless `[providers] paths` names
something, and then only libraries that declare a Bohío kind (`bohio_terminal`, `bohio_desktop`, `bohio_power`, `bohio_media`, `bohio_exec` or `bohio_files`);
with the default (`paths = []`) no file is read, no library is mapped and nothing extra runs at start.

```toml
[providers]
paths = ["/usr/local/lib/bohio/providers", "/opt/vendor/libbohio_vnc.so"]   # files, or directories of libraries
# check_access = true    # the default: see below
# dlopen = "auto"        # the loader: "auto", "system" or "foreign" (see "Which builds can load")

[source.console]
provider = "serial"       # a provider a library offers is named like a built-in one
path = "/dev/ttyUSB0"
```

- **A file or a directory.** A directory's `.so`, `.dll` or `.dylib` files are taken by name; each is read as data first (headers
  and the kinds it declares), and a file that is not a guatiao library, or declares no Bohío kind, is **skipped** and never mapped.
  One that offers a provider of vaults is mapped only when a `[secrets.vault.<name>]` names a provider that is not built in.
  Paths are read once, at start; a reload of `bohio.cfg` builds sources again from the libraries already mapped and does not look
  at the paths.
- **Reading the file maps nothing.** A `[source.<name>]` whose provider a library offers is known only once the library is
  mapped, so with `[providers] paths` set `bohio config check` and the other readers of `bohio.cfg` do not check the `[source.*]`
  and `[access]` tables; the node maps the libraries first and refuses a name or a setting nobody offers when it starts, naming
  the same key (`source.<name>.provider`).
- **One failure stops nothing else.** Each library is loaded alone. The node logs one line for each at start and
  `bohio providers` (on the node's local endpoint) prints the same: `loaded`, `skipped` or `failed`, the library's path, why or
  what it offers, and its SHA-256 (`bohio providers --format json` for a script). A stale copy of a library beside a newer one
  (the same library id) is `skipped` and names the copy that was loaded; a provider id a built-in already holds stays the
  built-in's (a library never replaces `native` or a built-in `serial`), and the library's report says so.
- **The owner check is a default.** A library, or the directory that holds it, that another account owns or may write is
  **refused** (`failed`, `refused: ...`) while `[providers] check_access` is `true` (the default). Set it to `false` and the node
  loads it without asking the file system, logs `non-default: ...` at start (and `bohio providers` prints it). Only the lowest configuration
  layer sets it, as `[service] check_access`. A path that names nothing, or an empty path, cannot work and is reported `failed`
  (an empty one is a configuration error).
- **What a library may do.** It runs as the node's own account, inside the node's process, with no sandbox: a library is the
  node's code. Loading is unpinned, so nothing says the file is the one you meant; `bohio providers` prints each digest so that
  you can compare it. `docs/security.md` has what that costs.
- **Which builds can load.** Every build can: the glibc, macOS and Windows builds map a library with the platform's loader,
  and the statically linked musl builds (the Linux release archives) have no loader of their own, so on x86_64 and aarch64
  they load through the **system's own** `ld.so` and C library, started inside the node. That needs glibc on the machine
  (the program `ld.so` starts asks for GLIBC_2.2.5 and GLIBC_2.3.3 on x86_64, GLIBC_2.17 on aarch64) and its dynamic linker
  at the usual path (`/lib64/ld-linux-x86-64.so.2`, `/lib/ld-linux-aarch64.so.1`), or `[providers] ld_so` naming it; a
  machine with neither (Alpine, say) reports each library `failed`, with the loader's own reason. A library must be built for
  glibc then, and no C compiler or linker is needed on the machine or at build time. Measured with Bohío's static musl
  test binary serving the serial library built for glibc on aarch64 and x86_64 (`tests/plugins.rs`, run with
  `BOHIO_LIBRARY_DIR` naming the libraries). What follows from it:
  - **One foreign C library for the whole process.** The first library loaded starts it, with the settings of that first
    start (`ld_so`, `allow_reserved_signal_handlers`), and they hold until the node exits.
  - **Signal 33.** glibc takes it when it starts, so the start is refused when the node already handles signal 32 or 33;
    `allow_reserved_signal_handlers = true` starts it anyway and may replace that handler (logged as `non-default:`).
  - **Library code runs on its own threads.** A call into a library is handed to a thread the foreign C library made, and a
    call back into the node comes back to a node thread; that hop is the cost of a call.
  - `[providers] dlopen` chooses the loader: `auto` (the default) takes the foreign one on a static Linux build and the
    platform's elsewhere, `system` never takes the foreign one (a static build then loads nothing: each library is
    `failed`), `foreign` always does (a dynamically linked build loading libraries built for glibc). Any other value than
    `auto` is logged as `non-default:`. `ld_so` and `allow_reserved_signal_handlers` are set by the lowest configuration
    layer only: `ld_so` names a file the node maps and enters, so it must be an absolute path (a relative one is refused when the file is read), is a file whose own name is `ld-linux*` or `ld64*`, and is held to `check_access` like a library
    (refused: a `failed` entry naming it, and no library is mapped into the node).
- **Making one.** `providers/terminal/serial/plugin/` is a provider as a library in one line,
  `bohio_api::guatiao::providers!(bohio_serial::Serial);` in a crate of type `cdylib` that depends on nothing else
  (the entry symbols it writes are `no_mangle` and the macro's generated code is `unsafe`, guatiao's and not seen by `tests/unsafe_files.rs`, so it does not take the workspace's `unsafe_code = "forbid"`). A node built with
  feature `serial` already has `serial`; build without it (`--no-default-features --features cli`) to serve it from the library.

### Provider programs

A provider can also be a **program**: a file the node starts as a child and talks to over the child's standard input and
output, in guatiao's remote protocol. Nothing of the program is shared with the node but those two pipes, so it is written in
any language, built any way and linked to any C library, and one that crashes ends only its own link. Nothing starts unless a
`[[providers.program]]` entry names it.

```toml
[[providers.program]]
name = "echo"                          # optional; default program-1, program-2, ...
command = ["/opt/bohio/program_echo", "--prefix", ">> "]   # the program's file, then its arguments
# env = { NAME = "value" }             # added to the node's own environment; values are never logged
# cwd = "/var/lib/bohio"               # the child's working directory; default the node's own

[source.echo]
provider = "program-echo"              # a provider a program offers is named like any other
```

- **The program serves guatiao.** It speaks the protocol of `guatiao-source-remote` on its standard input and output: the
  `guatiao-remote-server --stdio` binary (it hosts libraries with `--load FILE`), a Rust program that serves a registry
  (`crates/bohio/examples/program_echo.rs` is a whole one, and `providers/terminal/serial/examples/serial_program.rs` serves the
  serial console as one), or anything that speaks the framed protocol in another language. Nothing else may be written to its
  standard output; its standard error is the node's.
- **Both are built on one guatiao wire.** The program and the node each say which when the program starts, and a program built
  on another is refused with both named: build it from the revision of guatiao the node's `Cargo.toml` names.
- **A provider a program serves is one instance.** It is configured where it runs (its arguments, its environment, its own
  files), so a `[source.<name>]` that names it takes `provider` and nothing else: another key is refused naming it, as one a
  provider does not know is.
- **Reading the file starts nothing.** A node starts each program when it starts and lists what it offers; `[source.*]` tables
  that name a provider only a program offers are checked then, not when the file is read, as for a library.
- **The program is a file, not a name on `PATH`.** `command[0]` is looked for as written (an absolute path, or one relative to
  the node's working directory); a name that is no file reports the entry `failed`.
- **A program that exits is reported and started again.** The report says how it ended (`bohio providers` prints
  `failed program NAME PATH the program exited (exit code: 3) (sha256:..., 0 restarts)`). A call in flight when it ends fails, as
  does any call on its old sessions; the node stays up. The next time a source is looked up (the next request that uses one),
  an entry that exited is started again, its sources are built anew, and a new session works. Starts are bounded by settings:
  at most `restart_limit` (default `5`; `0` never starts it again) in `restart_window` (`1m`), at least `restart_delay`
  (`1s`) after it exited. Past the limit the entry stays `failed` until the node is restarted. Each start again repeats
  the owner check (`check_access`) and compares the file's SHA-256 with the one first reported: a file that changed is not
  started (`failed`, naming both digests) unless the entry sets `restart_if_changed = true`, which starts it, reports its new digest
  and logs `non-default:`.
- **A program that never speaks is ended.** `start_timeout` (`10s`) is how long it has to send its first message; the node
  starts all the same, with the entry `failed`. `stop_grace` (`500ms`) is how long it has to leave once the node closes its
  input, before it is ended. `call_timeout` (`30s`, `0` waits for good) bounds one call, `max_calls` (`64`) the calls running at
  once and `max_frame` (`67108864`) the largest frame read from it.
- **The owner check covers the program.** A program file, or the directory that holds it, that another account owns or may
  write is refused (`failed`, `refused: ...`) while `[providers] check_access` is `true`; `false` runs it and logs
  `non-default:`. A program's own descendants are its own concern: the node ends the program, not what it started.
- **It costs a process and a pipe.** A call goes through two pipes and the protocol's framing, with a thread wake-up at each end,
  instead of a function call, so a call is slower than one into a provider in the node's own process by about the cost of a
  round trip through a pipe. `the_cost_of_a_call_in_process_and_over_a_child_is_measured` in `crates/bohio/tests/programs.rs`
  prints both for a trivial write on your machine (`cargo test -p bohio --test programs -- --nocapture cost`).

### A provider in another language

A program is any process that speaks the remote protocol, so the provider's language is the program's. Two ways are shipped as
examples, each serving a Bohío kind to a node that has none of the program's language in it:

- **Rust**: `crates/bohio/examples/program_echo.rs` (an echo console) and `providers/terminal/serial/examples/serial_program.rs`
  (the serial console) serve a registry with `guatiao_source_remote::Server` on `transport::child::stdio()`.
- **Rhai, a script**: `examples/programs/power_rhai/` is a power source of the `bohio_power` kind in 30 lines of
  [Rhai](https://rhai.rs), a file and a manifest beside it. `guatiao-remote-server` serves it through guatiao's Rhai source
  (`guatiao-source-rhai`, a file a host adds, built from the guatiao repository), with the kinds' description
  `crates/bohio-api/bohio-api.kinds.json` that tells the server what the kind's slots are:

```toml
[[providers.program]]
command = [
  "/usr/local/bin/guatiao-remote-server", "--stdio",
  "--kinds", "/opt/bohio/bohio-api.kinds.json",
  "--source", '/opt/bohio/libguatiao_source_rhai.so={"dirs":["/opt/bohio/power_rhai"],"kinds":["/opt/bohio/bohio-api.kinds.json"]}',
]

[source.switch]
provider = "rhai_power_power_switch"     # the library's id, then the provider's name in the script
[access]
power = ["switch"]
```

  `crates/bohio/tests/program_script.rs` runs exactly this: it builds the Rhai source and the host, starts the node, and drives
  the script's `describe`, `state` and `act`. It prints `SKIPPED` with the reason when they cannot be built (no network for the
  Rhai crates, no C compiler for libffi).
- **C**, or any language with a socket-free codec: guatiao's own `crates/guatiao-source-remote/tests/c/remote_codec.h` and
  `remote_peer.c` are the protocol's framing and a server written in C over guatiao's C API; a program built from them starts
  the same way. None ships here: a C provider is a program like the rest and needs nothing of the node.

A script runs in the host's process under the limits the source's configuration sets (`limits`: operations, time, depth,
memory); the files a program reads (a script, a manifest) are its own, not covered by `check_access`, which checks the program
the node starts. Put them where only the node's account may write.

### A library in a process of its own

A library the node cannot map (a static node on a machine with no glibc loader, a second foreign C library, signal 33 taken) or
should not (it is built for another C library, or its crashes must not reach the node) can run **in a process of its own**,
hosted by a program that speaks guatiao's remote protocol, the way a provider program does:

```toml
[providers]
paths = ["/opt/vendor/libbohio_vnc.so"]
isolate = false                                    # the default in every build: map in this process
isolated = ["/opt/vendor/libbohio_media.so"]       # these run in a process of their own whatever `isolate` says
library_host = "/usr/local/bin/guatiao-remote-server"   # default: guatiao-remote-server beside the node
```

- **`isolate = true`** runs every library of `paths` this way; `isolated` names libraries (files, or directories) to run this way
  while the rest of `paths` is mapped. **The default is `false` in every build**, static ones included: a static build maps a
  library through the system's own `ld.so` and glibc (above) and nothing changes unless you ask. A library that cannot be
  mapped is `failed` with the loader's reason and, in it, the hint that `isolate = true` serves it; the node never switches by
  itself.
- **The host** is started as `HOST --stdio --load LIBRARY` and is a program in the sense of the section above: its file and
  directory are checked (`check_access`), a failing host is started again within `restart_limit` (five times in a minute, one
  second apart), and `library_host` names it. The default is `guatiao-remote-server` beside the node: the node does not look on
  `PATH` (the library reads no environment variable), so name the file when it is elsewhere. **The host must match the
  library**: a library built for glibc needs a glibc host, whatever the node is built with. Release archives do not carry a host:
  build one with `cargo build -p guatiao-source-remote --bin guatiao-remote-server` (libffi is built from C, so a C compiler is
  needed), or take one from the machine the library was built on. Shipping it beside the node in the archives is the maintainer's
  decision, not made here.
- **Reported as the library it is.** `bohio providers` lists it with the others (`loaded`, or `failed` and why; "in a process of
  its own"); a missing or unusable host is that entry `failed`, naming the host, and the node starts.
- **One instance.** A provider a host serves is one instance configured where it runs, so a `[source.<name>]` naming it takes
  `provider` alone, and a provider that is built from settings (the `serial` and `ssh` providers) cannot be served by a stock
  `guatiao-remote-server`: write a program for it (`providers/terminal/serial/examples/serial_program.rs`) until the link can
  build an instance. A provider with no settings (an echo console, a read-only status source) works as it is.
- **The owner check covers the library too**: the file and its directory are checked before the host is started, whatever
  `isolate` says.

### Which build loads what

| What | A dynamically linked node | A static node (the Linux release archives) |
| --- | --- | --- |
| A library in the node's process (`paths`) | the platform's loader; built for the node's C library | the system's `ld.so` and glibc, started in the node: needs glibc and its linker on the machine, one foreign C library per process, signal 33 |
| A library in a process of its own (`isolate`, `isolated`) | any host that matches the library | any host that matches the library; the node needs neither glibc nor a loader |
| A provider program (`[[providers.program]]`) | any program in any language | any program in any language |

A program, or an isolated library, therefore needs nothing of the node's build; it needs only the file to run.

### What is not offered yet

Pinning a library by SHA-256 (refusing a file whose digest is not the one named, checked on the bytes that are mapped) is not
offered: `guatiao` can hash a library only after it has mapped it, and a check that runs after the code is mapped protects
nothing. `[providers]` has no `pins` key until it can work; until then the digest `bohio providers` prints is for you to compare.
