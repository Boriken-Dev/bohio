# `bohio-winrm` — API header

Header-file-style reference for the `bohio-winrm` crate: the `winrm` provider of the `bohio_exec` and `bohio_terminal` kinds, a
Windows machine reached over WinRM by PowerShell remoting, with every setting and gotcha, so it can be configured and embedded without
reading its source. Development documentation lives with the source at <https://github.com/Boriken-Dev/bohio>.

No Cargo features. **MSRV Rust 1.100** (`psrp-rs` needs it; the rest of the workspace builds with 1.89). Depends on `bohio-api` (the
kinds), `psrp-rs` (MS-PSRP; its own WinRM transport is not used), `sspi` (NTLM and Kerberos), `coqui-syshttp` (the system's proxy and
trust) with `hyper` (HTTP/1.1), `tokio` (a small runtime for each source) and `tracing`. `#![forbid(unsafe_code)]`. Version
`0.0.0-alpha.0`, not published.

Imports: the root holds `Winrm` (the provider; `Winrm::try_from(settings)`, which checks the settings and touches no network),
`WinrmSettings` (its settings; `WinrmSettings::new(host, user)` has every default, and the embedder sets `password`), `ID` (`"winrm"`)
and `library` (written by `guatiao::local_providers!`: `registry.register_local("bohio-winrm", bohio_winrm::library)`; `bohio` does it
with feature `winrm`, which is not on by default). `Winrm::with_password(settings, SharedPassword)` is for a host that has other
clients of the account: the password is that one (`bohio_api::sign_in`), and `settings.password` is not read. A source whose
shared password is not set yet is `unavailable` and starts nothing.

## The provider

Provider id `winrm`. `[source.<name>] provider = "winrm"` and:

| Key | Default | Meaning |
| --- | --- | --- |
| `host` | required | the server's name or address; refused when it holds whitespace, a control character, `/`, `\`, `@`, `?` or `#` |
| `port` | `5985`, `5986` with `tls` | 1 to 65535 |
| `tls` | `false` | HTTPS. Without it the connection is HTTP and every message is sealed by the sign-in |
| `public_key_pin` | none | with `tls` only: trust a server with this public key instead of what the system trusts, `sha256/<base64>` or `sha256:<hex>` of its SubjectPublicKeyInfo (not a certificate fingerprint) |
| `user` | required | a name, `DOMAIN\name`, or `name@domain` (sent as written); an empty name is refused. The session of whoever runs the node is never used |
| `domain` | none | the account's domain, when `user` does not name it; refused when `user` names another one |
| `password` | required | a **reference** (`file:PATH`, `credential:NAME` or `secret:INSTANCE/ITEM#FIELD`), never the secret. The schema marks `host` and `port` as deciding who gets it (`x-destination`) |
| `kdc` | found as the system finds it | the domain controller Kerberos asks, `tcp://name:88` or `udp://name:88` |
| `configuration` | `Microsoft.PowerShell` | the session configuration to open |
| `connect_timeout` | `15s` | connecting, and signing in; not zero. Every time here is `bohio_api::Interval` |
| `operation_timeout` | `30s` | how long the server may take to answer a request, beyond what the request waits for; not zero |
| `poll_wait` | `20s` | how long one wait for output lasts before it is asked again; not zero |
| `reconnect_after` | `5s` | after a failed connect the source is `unavailable` without trying for this long (`0s` tries every use); it does not apply to a refused sign-in |
| `input_poll` | `200ms` | how often a program that reads standard input is asked for its output while nothing is sent; not zero |
| `idle_connections` | `4` | signed-in connections kept when nothing uses them |
| `max_envelope` | `153600` | the largest message asked of or taken from the server, in bytes; at least 8192. A server's `MaxEnvelopeSizekb` must not be smaller |
| `max_value` | `16777216` | the largest single value taken from the server, in bytes; at least 1048576 |
| `piece_bytes` | `65536` | the most of a program's input or output in one piece; at least 1 |
| `queue_pieces` | `16` | pieces that wait for a reader or a writer before the other side waits; at least 1 |
| `history_lines` | `1000` | lines the prompt remembers; `0` none |
| `max_input` | `1048576` | the most bytes of one typed command, and of what is typed ahead of it; at least 1 |
| `worker_threads` | `2` | threads of the source's runtime; at least 1 |

A key it does not have, or a value that cannot work, is refused naming the key before the provider is built. An account named
`administrator` and a `public_key_pin` are logged as `non-default:` by the built-in provider.

## The server

WinRM enabled with its default listener, and an account that may open the session configuration: a member of Administrators, or of
Remote Management Users. The plain WinRS shell (`cmd`) is not used. What the account can do in PowerShell there, a peer holding the
source can do.

## Connections and signing in

- Negotiate: NTLM or Kerberos, with the account's password. No Basic, no certificate sign-in, no CredSSP, no stored or current-user
  credentials.
- Over HTTP every message is sealed (`application/HTTP-SPNEGO-session-encrypted`, MS-WSMV 2.2.9.1) and an unsealed answer is refused.
  There is no setting that changes this.
- A connection is signed in once and then carries one request at a time. A request takes a connection nothing else is using, or makes
  one, so **the number of connections follows what runs at once**: one program or one running command uses one while nothing is sent to
  it, and two while input or a stop goes beside the wait for output; a terminal waiting at its prompt has no request in flight and uses
  none of them. Each is signed in once; `idle_connections` of them are kept.
- **A refused sign-in is sent once.** After the server has judged the account every use is `unavailable` with that reason until the
  source is made again, because accounts lock. With a shared password the other clients of the account are told too: a domain
  controller's refusal of the account is told to them at once, and a 401 to the proof with no reason (which does not tell a wrong
  password from a want of right) leaves the next one a try, and only a second one stops them all.
- Kerberos: the domain controller is found as `sspi` finds it (DNS on Windows and macOS, `krb5.conf` elsewhere) or named by `kdc`; with
  none found the sign-in is NTLM. No KDC proxy over HTTP, and no channel binding over HTTPS: a server whose
  `CbtHardeningLevel` is `Strict` refuses an HTTPS sign-in.

## Limits of WinRM

- **Output that keeps coming with pauses under about half a second is held** by the server until a pause or a full reply (with
  Microsoft's client too).
- A server bounds the shells of one user (`MaxShellsPerUser`, 30 by default). Each program and each terminal is one.
- A terminal left idle longer than the server's shell idle timeout (2 hours by default) is closed by the server.

## Programs (`bohio_exec`)

`describe` offers `start`, `stdin`, `stderr`, `shell`, `cwd`, `env`, `listed`, `kill_tree` and `exit_status`; it **lacks `signals`**.

- Each program has a shell and a runspace of its own. A PowerShell script there starts it with `System.Diagnostics.Process` and carries
  standard input, output and error **as the bytes they are**; arguments are quoted for `CommandLineToArgvW` and every value travels as a
  parameter, none is part of the script's text. No input pipe (`stdin: false`) closes the program's input at once.
- The program is found by the server's own `PATH` and system folders, never by what the request's environment names. The request's
  `path` is not used.
- Shell kinds `powershell`, `pwsh` and `cmd` (`cmd /d /s /c "script"`); any other is refused.
- A missing program or working directory is `not_found`. Without `cwd` the program starts in the account's profile folder.
- **A server in Constrained Language Mode refuses to start programs** (`refused`, saying so): the script needs full language.
- `kill` stops the script, which ends the program **and what it started** with `taskkill /T /F`. It follows parent ids: a process whose
  parent had already ended is not found by it, and ends when the server removes the shell, if the server's host then ends it. No job
  object is used. The exit of a killed program is a signal without a number (`-1`).
- A program that ended while a process it left behind holds its output open is over after a second without output.
- A dropped connection leaves the program to the server until it removes the shell.

## Terminal (`bohio_terminal`)

`describe` offers `read`, `write`, `resize`, `signals` and `exit_status`; it **lacks `programs`**, `break`, `line`, `asks` and
`x11_forward`. An `open` that names a program is `invalid`. `cwd`, `env` and `clear_env` are applied to the session before the first
prompt; a directory that is not there is `not_found`.

- A PowerShell prompt over one runspace: variables and the folder are kept between commands, and the prompt is what the server's
  `prompt` function says.
- **This side edits the line and echoes it**: insertion, Backspace, Delete, arrows, Home, End, history, Ctrl-A/E/U/K/W/L, and Ctrl-C to
  give the line up. There is no completion (Tab is a space).
- Enter runs the line with `Out-Default`; more lines are asked for (`>> `) while PowerShell's parser says the input is incomplete, and an
  empty line ends them.
- What the host writes is shown with its colours as escape codes, errors in red, warnings, verbose and debug lines in yellow. Progress
  is not shown.
- Ctrl-C (and the signal `interrupt`) stops what runs. `terminate`, `kill` and `hangup` end the session; `quit`, `user1` and `user2` are
  answered not delivered.
- `Read-Host`, secure strings, choices and credentials ask in the terminal; a secret is not echoed.
- `exit` or `exit N` ends the terminal with that code.
- **Programs that draw the screen do not work** (no console exists on the server), and a native program run at the prompt reads no
  input. No remote pseudo console is made and nothing is compiled on the server.
- **The server is told the size once**, when the session opens: `psrp-rs` sends it with every command and cannot change it. A later
  resize changes how this side wraps the line being typed, not how the server lays out its output.

## Errors

A refused sign-in is `refused`; a server that is not reached, or does not answer in time, is `unavailable`; a SOAP fault of the server is
`refused` for access denied and `internal` otherwise, with the server's code and words.

## Tests

`cargo test -p bohio-winrm` (Rust 1.100): unit tests for sealing, the SOAP messages, the quoting of arguments, the line editor and the
host messages, and `tests/sign_in.rs` against a server in the test's process that signs a client in (a refused sign-in is sent once, every
message is sealed, an unsealed answer is refused). No program is run by it. `tests/real_server.rs` is ignored: it runs
`bohio_api::contract::exec` and `contract::terminal` and more against a server named by `BOHIO_WINRM_ADDRESS`, `_USER`, `_DOMAIN` and
`_PASSWORD` (`cargo test -p bohio-winrm --test real_server -- --ignored`).
