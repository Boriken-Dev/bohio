# `bohio-ssh` — API header

Header-file-style reference for the `bohio-ssh` crate: the `ssh` provider of the `bohio_terminal`, `bohio_exec`, `bohio_files` and `bohio_desktop` kinds, with
every setting and gotcha, so it can be configured and embedded without reading its source. Development documentation lives with the
source at <https://github.com/Boriken-Dev/bohio>.

No Cargo features. MSRV Rust 1.89. Depends on `bohio-api` (the kinds), `bohio-x11` (the X11 backend and the desktop types), `x11rb` (the display authority file), `getrandom` (the forwarding cookie), `russh` (pure Rust over `ring`: no C toolchain, no `aws-lc`), `russh-sftp` (the files),
`tokio` (a small runtime for each source) and `tracing`. `#![forbid(unsafe_code)]`. Version `0.0.0-alpha.0`, not published.

Imports: the root holds `Ssh` (the provider), `SshSettings` (its settings; `SshSettings::new(host)` has every default), `ID` (`"ssh"`) and
`library` (written by `guatiao::local_providers!`: `registry.register_local("bohio-ssh", bohio_ssh::library)`; `bohio` does it with
feature `ssh`), `Connection`, `Captured`, `Platform` and `ReverseForward` (below).

## The hosts of an ssh configuration

`SshHosts` (provider `ssh-config`, a `DiscoverySource` with `watch`) finds the hosts that an OpenSSH client configuration names.
`HostsConfig { file: "~/.ssh/config", watch_every: "10s" }`. Each `Host` name without a pattern is a `Found` with one way,
`ssh://USER@HOSTNAME:PORT`, whose `settings` are this crate's: `identity` (the first `IdentityFile` that is there), `agent`, `agent_address`,
`connect_timeout`. A host with a `ProxyJump` or `ProxyCommand` is `ssh://USER@NAME:PORT` with `client = "openssh"`, which reads the file
itself (`ssh_args = ["-F", FILE]` for one that is not the usual). The first value counts, `Include` is followed (wildcards in the last part of a
path), and a `Match` counts when it is `all` or names hosts alone. `StrictHostKeyChecking` and known hosts files are not taken over.

## A source that asks its owner

`Ssh::attended(settings: SshSettings, asker: Object<dyn Asker>) -> Result<Ssh, ProviderError>` is for an application that makes the source
for one machine: whatever is needed to reach the host (its key, a passphrase, a password, the host's own questions) is asked of `asker`,
for a command, a file, a terminal and the desktop alike, over one connection. The asker `open_asking` brings is not asked, and `asks`
is not offered. The time an answer takes counts against no limit of a use; other uses wait for it, and `describe` asks and connects to nothing. After a refused or
declined answer nobody is asked for `reconnect_after`. With `client = "openssh"` nothing is asked.

Whoever uses the source need not be its owner, so its errors name no address, account, key or file (what the system's client prints is
passed on as it is). `Ssh::trouble(&self) -> Option<String>` tells the owner, once, why the last connection could not be made.

## The connection as a library

`Ssh::connection()` (a source built with a host; `NULL` otherwise) or `Connection::new(&SshSettings)` gives a handle that shares the
source's login, channel limit and timeouts; cloning shares the connection. Nothing touches the network until the first call that needs
the host. Every call below is blocking and must not run on the runtime's own threads.

```rust
impl Connection {
    pub fn new(settings: &SshSettings) -> Result<Self, ProviderError>;
    pub fn target(&self) -> String;                       // HOST:PORT
    pub fn trusted_host_key(&self) -> Option<String>;     // with host_key_check = "tofu": the key trusted at first contact, to pin as `host_key`
    pub fn run(&self, command: &str, max_output: usize) -> Result<Captured, ProviderError>;
    pub fn platform(&self) -> Result<Platform, ProviderError>;
    pub fn open_socket(&self, path: &str, max_strangers: usize) -> Result<TcpStream, ProviderError>;
    pub fn connect(&self) -> Result<(), ProviderError>;   // logs in now, if there is no connection
    pub fn forward_tcp(&self, local: TcpStream, host: &str, port: u16) -> Result<(), ProviderError>;
    pub fn reverse_forward(&self, remote_host: &str, remote_port: u16, target: &str) -> Result<ReverseForward, ProviderError>;
}
pub struct Captured { pub stdout: Vec<u8>, pub truncated: bool, pub exit: Option<TerminalExit> }
pub struct Platform { pub os: Option<String>, pub arch: Option<String> }   // `uname -sm` as std::env::consts names them: linux, macos, freebsd; x86_64, aarch64, x86
impl ReverseForward { pub fn remote_host(&self) -> &str; pub fn remote_port(&self) -> u16; pub fn close(&self); }
```

- `run` takes one line for the account's login shell (the caller quotes it), keeps at most `max_output` bytes of standard output (`truncated` says
  more came), leaves standard error unread, and waits `operation_timeout` for the output to end and `exit_grace` for the exit; `exit` is `None` when
  it did not end. It counts against `max_channels` (`BUSY` past it); an unreachable host is `GONE`.
- `platform` is `run("uname -sm")`; a host whose `uname` fails answers a `Platform` of `None`s.
- `open_socket` opens `direct-streamlocal@openssh.com` to a unix socket on the host and returns one end of a loopback connection the runtime
  relays to the channel. It does not count against `max_channels`. Other connections that reach the loopback listener first are dropped, at
  most `max_strangers` of them before the call fails. A socket the host cannot open is `GONE` naming the path.
- `forward_tcp` opens `direct-tcpip` to `host:port`, resolved on the host, and returns once the channel is open; the runtime then copies
  between it and `local` until either side ends. It does not count against `max_channels`. A refusal is `GONE` and drops `local`.
- `reverse_forward` sends `tcpip-forward` (`remote_port` 0: the host picks, `remote_port()` says which) and carries each connection the host
  accepts to `target` (`HOST:PORT` on this machine). The server must allow TCP forwarding; a refusal is `INTERNAL`. A forward outlives its
  connection: the next use that remakes the connection asks the host for the same port again, and when the host will not give it back the
  forward stays closed with nothing reported. `close()` (not from the runtime's threads) and drop send `cancel-tcpip-forward`.
- With `client = "openssh"` `open_socket`, `connect`, `forward_tcp` and `reverse_forward` are `unsupported`: they need the one
  connection the provider keeps.

## The provider

Provider id `ssh`. `[source.<name>] provider = "ssh"` and:

| Key | Default | Meaning |
| --- | --- | --- |
| `host` | required | name or address; refused when it starts with `-`, holds whitespace, a control character or `@` (the system `ssh` would read it as an option or as `user@host`), for both clients |
| `port` | `22` | 1 to 65535 |
| `connect_to` | none | `HOST:PORT` to connect to in place of `host` and `port` (a forwarded port, a relay); the host's key is still looked up, asked about and checked under `host:port`. Not with `client = "openssh"` |
| `user` | `USER` / `USERNAME` | the account on the host; refused when it starts with `-` or holds whitespace or a control character |
| `identity` | first of `~/.ssh/id_ed25519`, `id_ecdsa`, `id_rsa` that exists | a private key file (`~/` expanded) |
| `agent` | `true` | try the keys an agent holds first: the OpenSSH agent's pipe `\\.\pipe\openssh-ssh-agent` (or the pipe `SSH_AUTH_SOCK` names) then Pageant on Windows, `SSH_AUTH_SOCK` elsewhere; no agent is not an error |
| `agent_address` | as `agent` says | where the agent listens: a socket's path, on Windows a pipe of this computer (`\\.\pipe\NAME`), and then no Pageant |
| `agent_timeout` | `30s` | the agent's time for each answer, not counted in `connect_timeout`: a locked one waits to be opened. An agent that is late is given up, and the key file and the password are tried; not zero |
| `password`, `passphrase` | none | **references** (`file:PATH`, `credential:NAME` or `secret:INSTANCE/ITEM#FIELD`), never the secret; the node reads them when it builds the source and again when something is opened on it. The schema marks `host`, `port`, `connect_to`, `host_key`, `known_hosts` and `host_key_check` as deciding who gets them (`x-destination`) |
| `host_key` | none | `sha256:HEX` of the host's public key blob; a pinned key is the only one accepted (except under `off`) |
| `known_hosts` | `~/.ssh/known_hosts` | read by `strict` and `tofu` |
| `host_key_check` | `strict` | `strict` (pinned or in known_hosts), `tofu` (a host with no entry is trusted at first contact and that key is held for the life of the source), `off` (any key) |
| `connect_timeout` | `15s` | connecting and logging in; not zero. Every time below is `bohio_api::Interval`: a number of seconds (`5`) or text with a unit (`500ms`, `30s`, `5m`, `1h`) |
| `keepalive`, `keepalive_max` | `30s`, `3` | probe an idle connection; `0s` sends none; drop it after that many unanswered |
| `max_channels` | `8` | session channels open at once (the server's `MaxSessions` is 10 in OpenSSH); a request past it waits `operation_timeout`, then is `busy` naming this key; a server that refuses sooner says so |
| `reconnect`, `reconnect_after` | `true`, `5s` | make the connection again on the next use; after a failed connect the source is `unavailable` without trying for this long (`0s` tries every use) |
| `probe_every` | `30s` | with `client = "openssh"`, how long a login probe's answer is kept (each probe is a full `ssh` login, one at a time); `0s` logs in for each probe |
| `operation_timeout` | `30s` | waiting for a slot, for the server to open a channel or answer a request, and for a write; not zero |
| `exit_grace` | `1s` | how long output and the end of a channel are awaited after the program exited (a descendant can hold the channel open) |
| `queue_chunks` | `16` | chunks of output held ahead of the reader |
| `worker_threads` | `2` | threads of the source's runtime |
| `sftp_in_flight` | `16` | SFTP requests of one file in flight at once (reads ahead, writes behind); over a slow link throughput is this many packets per round trip, and the host holds this many packets of a file in memory; at least 1 |
| `sftp_packet` | `32768` | bytes of data one SFTP read or write carries; the server's `limits@openssh.com` and 255 KiB cap it; at least 1 |
| `x11_display` | none | the host's X display to serve as the desktop (`:0`); a number, never a host |
| `x11_socket_dir` | `/tmp/.X11-unix` | where the host keeps its X sockets (`X<n>` in it) |
| `xauth` | `xauth` | the program on the host that lists the display's cookie (`xauth list :N`); a host without it is served with no cookie |
| `x11_forward` | `false` | programs this source starts open their windows on the node's own display (needs `X11Forwarding yes` and an `xauth` on the host); needs `x11_trusted` |
| `x11_trusted` | `false` | forward as `ssh -Y` does; required by `x11_forward` because this build cannot ask the display for an untrusted authorization |
| `login_shell_check` | `true` | before the first program or terminal command with words, the source runs a probe line once and refuses (`unsupported`) when the account's login shell does not read single quotes as a POSIX shell does (`fish`, `cmd.exe`, PowerShell); `false` skips it and is logged `non-default:` |
| `x11_local_display` | the node's `DISPLAY` | the node's display forwarded windows go to: `:N` (its socket) or `HOST:N` (TCP port 6000+N) |
| `x11_max_connections` | `64` | forwarded X connections open at once; one past it is refused; at least 1 |
| `x11_answer_max` | `65536` | bytes of `xauth`'s answer read when the display's cookie is asked for; at least 1 |
| `x11_max_strangers` | `16` | connections to the display's loopback bridge that are not the node's own before it gives up; at least 1 |
| `client` | `russh` | who speaks SSH: `russh` (this provider's client) or `openssh` (the system's `ssh` program, see below) |
| `ssh_program`, `ssh_args` | `ssh` on `PATH`, none | the `openssh` client's program, and arguments put after the options this provider sets and before the host |

A key it does not have, or a value that cannot work (a zero timeout, a port of 0, a malformed pin), is refused naming `source.<name>.<key>`
before the provider is built. Everything else that differs from the default is accepted and logged as `non-default:` by the built-in provider.
Building the source never touches the network or a key file; the first `describe`, terminal or process connects.

## Behaviour

- Login order: agent keys, then the key file, then the password. The refusal names each way tried and never a secret.
- Algorithms: everything `russh` speaks, the strong ones first. SHA-1 key exchanges and MACs, CBC ciphers, 3DES and DSA keys come last, so
  only a server with nothing better gets them. `arcfour`, `hmac-md5` and `umac` are not in `russh`.
- **Exec**: one exec channel. The command line is `cd -- 'DIR' && exec env [-i] [-u 'K'] -- 'K=V' 'prog' 'arg'...`, every word single-quoted for the host's
  login shell, which must be a POSIX one (a Windows server is not served). The environment is on the line because servers refuse the `env`
  channel request by default. A program word that starts with `-` is made `./WORD` (`exec` and `env` would read it as an option), and under
  `env` a program word with an `=` is run as `sh -c 'exec "$@"' sh WORD ...` (`env` would read it as an assignment). A shell kind (`sh`, `bash`, `zsh`, `powershell`, `pwsh`; `cmd` is refused) runs a script as `KIND -c SCRIPT`.
  Standard output and standard error are separate; exit status or signal arrive in either order with the end of the channel, and the process
  ends `exit_grace` after the exit. A program missing on the host is exit status 127 with the shell's message, not `not_found`; a missing
  working directory is exit status 1. `on_host_death` is ignored: nothing of the node runs on the host, so what the node's death leaves
  running is the host's own (its `sshd` closes the program's pipes and, under a terminal, hangs it up when the connection ends).
  The login-shell probe (`login_shell_check`) is cached for the source only when it was conclusive (POSIX, or another shell's answer once
  the probe ended); output an rc file prints before it is ignored, and a probe that did not end is an error that the next start asks again.
- **Terminal**: a pty (`TERM` from the request's environment, else `xterm-256color`) running the program, or the account's login shell when
  the request names none. Resize is a window change; `interrupt` writes the control byte `0x03` (the line discipline signals the foreground
  program), the other signals are SSH signal requests.
- **Signals** are SSH `signal` requests: OpenSSH 7.9+ delivers them to the program (not its group), others ignore them, and one that arrives before
  the program has started is lost. `kill` signals KILL, closes the channel and reports the program as ended by signal 9 whether or not the
  host answers; the program's descendants are not ended (`lacks` `kill_tree`). A signal that ended the program is reported with Linux's
  number whatever the host; OpenSSH names 13, and any other (`BUS`, `SYS`, `TRAP`, `XCPU`) arrives as `SIG@openssh.com`, which is reported as
  `bohio_api::model::UNNAMED_SIGNAL` (`-1`): a signal ended it and which is not known.
- A program under a program list is the one the host finds at that name on the account's own `PATH`, not the node's.
- `describe`: asks for the connection (waiting at most `connect_timeout + operation_timeout`, and `agent_timeout` with `agent`); `available: false` with the reason when it
  fails, and for `reconnect_after` after that without trying again.

## `known_hosts`

Read anew for each connection, never written. Names are compared in lower case, `[HOST]:PORT` for a port other than 22, with `*`, `?`, `!` and
hashed names. A line with the presented key accepts it, whatever other lines say; a `@revoked` one refuses it, though not a key pinned by
`host_key`; `@cert-authority` lines are left out, as certificates are not asked for. The kinds of key the file holds are asked for first.

## Questions (`open_asking`)

`TerminalSource::open_asking` asks the `Asker` it is given (`bohio_api::ask`) for what the settings leave open, in this order: an
`identity` question for a host key neither `host_key` nor `known_hosts` knows (never for one that differs from the known one, and not
with `tofu` or `off`); a `passphrase` for an encrypted key file with no `passphrase` set, up to three times; then, once agent, keys and
the `password` setting have failed, the host's own questions (`prompts`, keyboard-interactive, its words as they are; a lone hidden
one for the password that it begins with is a `password` question) or else a `password`, up to three times. A declined question leaves the ways that need no answer; `cancelled` and `timed_out` end the opening; both
fail it with `REFUSED`, and so does a host that is reached and lets nobody in with what it was given (without an asker that is `GONE`, as
an unreachable one is). The time a question stands does not count against `connect_timeout`; a host that closes the connection
meanwhile withdraws it.

A live connection the source made by itself is used with no question. One made with answers belongs to the asker's `who()`: it serves
their terminals only (an empty name shares with nobody), never `open`, files, programs or the desktop, and ends with the last of them. Nothing is written to `known_hosts`:
the host keeps what was accepted, and gives it back as `host_key` or as the next answer. With `client = "openssh"` nothing is asked.

## Files (SFTP)

One SFTP session on a channel of the connection (it counts against `max_channels`), opened on first use and again after the connection is
remade. `open_dir(path)` takes an **absolute POSIX path** of the host; every name below it is joined to it, and a `..` or an absolute
name is `outside_root` before it reaches the host. `describe` offers `read`, `write`, `symlink`, `set_times`, `set_mode`, `set_readonly`,
`list_stats` and `posix_paths`, plus what the server's version reply advertises:

| Extension | Offered as | Without it |
| --- | --- | --- |
| `posix-rename@openssh.com` | `atomic_replace` (rename over a name in one step) | `rename(.., overwrite)` over an existing name is `unsupported`; to a free name it is the plain rename |
| `hardlink@openssh.com` | `hard_link` | `unsupported` |
| `statvfs@openssh.com` | `statvfs` | `unsupported` |
| `fsync@openssh.com` | `sync` | `unsupported` (the library alone would skip it silently), so with `[filesystem] sync_writes` (the default `true`) every write to this server is refused, naming that setting; `sync_writes = false` lets a write through and is node-wide: native writes stop being flushed too |

It **lacks `confined`**: the server resolves each name by path on every call, so a symbolic link inside a directory can lead out of it. The
node's own check (a path is under one of the peer's `fs_roots`) is lexical and holds; a link a peer can make with `symlink` (or one the
machine has) is the machine's to police. SFTP version 3 has no "exists" or "not empty" status: the provider asks the server (`lstat`,
`readdir`) to tell `exists`, `not_empty`, `is_a_directory` and `not_a_directory` from a plain failure. Times are whole seconds (the protocol
has no more) and are set both at once (the one left alone is read first); read-only is the write bits of the mode. `remove_dir_all` walks the
tree on the client and never follows a link. A file reads ahead and writes behind by `sftp_in_flight` packets: a write's failure is told by
the next call that can (`write_at`, `sync`, `set_len`, `stat`, `read_at`), and a file dropped with writes in flight waits for them before
its handle is closed. A server without an `sftp` subsystem makes only the files unavailable, with that reason.

## The system's ssh client (`client = "openssh"`)

Each terminal, program and SFTP session is one `ssh` process (`-tt` or `-T` and the command; `-s host sftp` for the files), with
`-o BatchMode=yes`, `ConnectTimeout`, `ServerAliveInterval`/`CountMax` (from `keepalive`), `StrictHostKeyChecking` (`yes`, `accept-new`
for `tofu`, `no` with a null known_hosts for `off`), `UserKnownHostsFile` (when `known_hosts` is set), `-i` and `IdentitiesOnly` (when
`identity` is set), `IdentityAgent=none` (when `agent = false`), `-p` and `-l`, then `ssh_args`. The account's own `ssh_config`,
Kerberos and `ProxyJump` apply, and the program's own agent is what logs in. A session counts against `max_channels` like a channel.
`describe` runs `ssh ... true` (at most `connect_timeout + operation_timeout`) to say whether the host can be reached.

`bohio_ssh::system_ssh(&settings, request)` gives the words of an `ssh` that a program with a terminal of its own runs in it: without
`BatchMode`, so it asks there for a password or whether to trust a host, and follows the terminal's size. On Windows the system's own
`ssh.exe` is used where `PATH` has none.

What it cannot do, refused when the source is built: `connect_to` (the program's own configuration says where it connects),
`host_key` (the client keeps `known_hosts`), `password` and `passphrase` (batch
mode never asks), `x11_display` and `x11_forward` (they need channels of one connection). What a session lacks, said in `describe`:
terminal `resize` (a pty starts at the client's default size, and the new size is not passed on) and exec `signals`. A terminal still
offers `signals`, but the only one it takes is `interrupt`, written as the control byte (any other is `unsupported`); `kill` ends the ssh
process and the host's program is left to its own hangup.
A program's exit status is the client's: `255` is ssh's own failure, and its message is on the standard error (merged into the
output under a terminal). A desktop through the helper (`[gui] source`) needs nothing more, since it is an exec session. The
test suites run against it with `BOHIO_TEST_SSH_CLIENT=openssh`; tests of what only the russh client does print `SKIPPED`.

## Desktop (X11)

With `x11_display` set the source is a `bohio_desktop` source: each connection of the X backend (`bohio_x11::X11Desktop`, `lock_unknown`: the lock
state is reported unknown, so `[gui] input_when_lock_unknown` decides) is a `direct-streamlocal@openssh.com` channel to the display's socket, which does not count against `max_channels`
(OpenSSH's `MaxSessions` counts sessions) and is joined to a loopback connection of the node that only the connection made for it can
take (x11rb reads a socket). The cookie is `xauth list :N` run through an exec channel, asked once and again after a connection
failed. `describe` says `lock_detection` is lacking; without `x11_display` the source is `unavailable` with that reason. A root that
cannot be read (XWayland, WSLg) is composed from the viewable windows by the backend. A Wayland-only host has no display to name.

With `x11_forward` every session (program or terminal) asks the host for X forwarding with a random cookie of the source; a host that
refuses is logged and the program runs without it. The host's `x11` channels are accepted by the handler (russh's default accepts and
drops them), the first request is read, its cookie compared with the source's and replaced with the one `x11rb`'s authority file lookup
gives for `x11_local_display`, and the bytes are relayed until either side ends. Only `x11_trusted = true` is supported: the SECURITY
extension's untrusted authorization has no binding in x11rb, so `x11_forward` without it is refused when the source is built. A node
with no X display (Windows) fails each forwarded connection with the reason in the log.

## Gotchas

- Channels count against the server until they are closed, but a slot of `max_channels` is let go as soon as a handle is dropped or killed, before
  the host has closed the channel: keep the server's `MaxSessions` above `max_channels` by a margin for a burst of starts and kills.
- A server accepts only a few failed logins: a wrong key can lock the account's throttle for a while.
- A write that cannot make progress for `operation_timeout` fails; a connection that stops answering is dropped by `keepalive`.
- An SFTP session that stops answering fails a request after `operation_timeout`; the next call opens another session.
- From Windows into WSL's loopback relay a bulk full-duplex transfer has stalled the whole session in measurement: bulk tests run inside WSL.

Tests: `tests/fake.rs` runs the provider against an in-process server (`tests/support/`, with an SFTP subsystem over the real file system; programs need `sh`, or `Options { direct: true }` starts the program of the provider's command line itself, as the helper test does on a machine with no `sh`);
`tests/real_sshd.rs` (it holds the `Connection` tests: platform, the trusted key, a reverse forward and its remake after a dropped connection, a unix socket) starts a private no-root `sshd` on loopback (on Windows inside the WSL distribution `BOHIO_TEST_WSL_DISTRO` names, else WSL's default; `BOHIO_TEST_REQUIRE_SSHD=1` makes a missing one a
failure instead of a skip). Both run `bohio_api::contract::files`.

`crates/bohio/tests/ssh.rs` has an ignored measurement against a real machine from another site, `a_live_machine_serves_programs_and_files_through_the_ssh_source`
(`BOHIO_TEST_LIVE_SSH=HOST,USER,REMOTE_DIR`, agent login, `BOHIO_TEST_LIVE_BYTES`): a node serves the machine to an in-process peer and prints the time of
`true` and of one file going there and back. A real-server run is a measurement of one link, never a CI result. With `BOHIO_TEST_SSH_CLIENT=openssh`
the real-sshd tests use the system's client (on Windows `icacls` first narrows the test key file, which `ssh.exe` insists on).
