# `bohio-nt` — API header

Header-file-style reference for the `bohio-nt` crate: the `nt` provider, one Windows machine as **one source** with one address and
one account, with every setting and gotcha, so it can be configured and embedded without reading its source. Development
documentation lives with the source at <https://github.com/Boriken-Dev/bohio>.

No Cargo features. **MSRV Rust 1.100** (that of `bohio-winrm`). Depends on `bohio-api` (the kinds), `bohio-rdp`, `bohio-winrm` and
`bohio-smb`: nothing of a protocol is in this crate. `#![forbid(unsafe_code)]`. Version `0.0.0-alpha.0`, not published.

Imports: the root holds `Nt` (the provider; `Nt::try_from(settings)`, which checks the settings and touches no network, and
`Nt::attended(settings, asker)`), `NtSettings` (its settings; `NtSettings::new(host, user)`), `Table<T>` (the table of one part;
`Table::new(map)`), `Part` (the settings types a table is read as), `ID` (`"nt"`) and `library` (written by
`guatiao::local_providers!`: `registry.register_local("bohio-nt", bohio_nt::library)`; `bohio` does it with feature `nt`, which is not
on by default).

## The parts

| Kind | From | Table |
| --- | --- | --- |
| desktop | `bohio-rdp` | `rdp` |
| exec, terminal | `bohio-winrm` | `winrm` |
| files | `bohio-smb` | `smb` |
| power | `shutdown.exe`, run over the `winrm` part | `winrm` |

## Settings

`[source.<name>] provider = "nt"` and:

| Key | Default | Meaning |
| --- | --- | --- |
| `host` | required | the machine's name or address, for every part |
| `user` | required | a name, `DOMAIN\name` or `name@domain`, for every part |
| `domain` | none | the account's domain, when `user` does not name it |
| `password` | none | a **reference** (`file:PATH`, `credential:NAME` or `secret:INSTANCE/ITEM#FIELD`), never the secret. Without one, whoever opens the desktop or a terminal is asked |
| `rdp` | on | the settings of the `rdp` provider (`providers/rdp/AGENTS.md`) without `host`, `connect_to`, `user`, `domain`, `password`; and `enabled` |
| `winrm` | on | the same of the `winrm` provider (`providers/winrm/AGENTS.md`); power goes with it |
| `smb` | on | the same of the `smb` provider (`providers/smb/AGENTS.md`), `share` and `root` among them; `shares`; and `enabled` |

```toml
[source.pc]
provider = "nt"
host = "pc.example"
user = 'EXAMPLE\ada'
password = "file:/etc/bohio/pc.password"

[source.pc.smb]
share = "data"                # or shares = ["data", "media"]

[source.pc.rdp]
fingerprint = "sha256:..."    # the certificate the machine must have
```

- `enabled = false` in a table turns its part off. A table left out leaves its part on with every default.
- A key a table does not have, or `host`, `connect_to`, `user`, `domain` or `password` in one, is refused naming it (`smb.password`).
- **Files need a share.** Without `smb.share` or `smb.shares` there are none, and `describe` says so.
- `smb.shares` makes each share a folder at the top of `/`. It is instead of `share` and `root`. Share names are matched without
  case. The top lists the shares and nothing is made, removed or renamed there (`denied`); a rename from one share to another is
  `crosses_devices`. Each share is a connection and a sign-in of its own.

## The password

**Once the machine turned the password down, no part sends it again until the source is made anew**: accounts lock. Every part says so
in its `describe`, and what is opened is refused.

What counts as the password being turned down, and what stays the part's own:

| Part | Refuses every part | Stays its own |
| --- | --- | --- |
| SMB | the server's status for a wrong password, an unknown, locked, disabled, restricted or expired account | a share the account may not open, a logon type it is not granted |
| RDP | a wrong password, a locked, disabled or expired account | an account that may not sign in remotely, no NLA or NTLM |
| WinRM | the domain controller's refusal of the account; and see below | an account that may not use WinRM, when the server says so with anything but 401 |

**WinRM does not tell a wrong password from a want of right** when it answers 401 to the proof with no reason. RDP can
end a sign-in without a word too. The first such refusal stays the part's own and the next part may try; a second one counts as the
password's, unless a part had it accepted. So an account without the right to WinRM has the other parts, and a wrong password
reaches the machine twice at most.

A source made without a password:

- `open_asking` (terminal) and `open_with` (desktop) ask their asker, once for each name (`Asker::who`), and what one name was given
  serves only that name, for as long as something it opened is held. A nameless asker shares nothing.
- Every other use (a program, files, power) brings nobody to ask and is `REFUSED`, saying that no password is set.
- `Nt::refusal()` is what the machine said when it turned the source's own password down, once it did.
- `Nt::attended(settings, asker)` is for an application that made the source for one person: whatever use comes first asks them, one
  question serves every part, and whoever else opens something is asked nothing. A question that got no password is not put again to
  the uses that were already waiting on it; a later use asks again. A password the machine refused is not asked for again: make the
  source again. Its errors name the host and the user.

The desktop's certificate is judged as `bohio-rdp` judges it: by `rdp.tls` and `rdp.fingerprint`, else asked of whoever opens (of the
owner, for an attended source), before any password; without anybody to ask it is refused.

## What describe tells

A part that is turned off is `unavailable` naming the key that turned it off. Else, with a password known: the exec and terminal parts
sign in and the files part connects its share, so a closed port, a service that is off or a refused account is the reason; the desktop
part only takes a connection to its port, so a right refused there shows when a desktop is opened. So does a right WinRM refuses only
when a shell is made. With no password known, each part only takes a connection to its port, and a kind that brings nobody to ask is
`unavailable`. An attended source's `describe` asks nothing.

## Power

Offers `status`, `off` (`shutdown.exe /s /f /t 0`), `soft_off` (`/s /t 0`, which a program with unsaved work may hold up) and `reset`
(`/r /f /t 0`, a restart). Lacks `on`, `cycle` and `nmi` (`UNSUPPORTED`). `state` is `on` while the machine answers over WinRM, else
`GONE` with the reason: a machine that is off cannot be told from one that is away. An action answers `on` with `done` false once
`shutdown.exe` took it, `unknown` when the connection was lost while it ran, `REFUSED` when the account may not.

The account needs the right "Force shutdown from a remote system" (`SeRemoteShutdownPrivilege`), which only administrators have
at first; membership of Remote Management Users is not enough. After a `reset` the machine still answers for some seconds.

## Tests

`cargo test -p bohio-nt`: the settings, the shares' top, power against a fake, and `tests/sign_in.rs` against servers on 127.0.0.1
(a refused password is not sent by another part; an attended source asks once). `tests/real_server.rs` is ignored: from one source it
runs `bohio_api::contract`'s exec, terminal and files suites and opens the desktop until a picture comes, on the machine named by
`BOHIO_NT_ADDRESS`, `_USER`, `_DOMAIN`, `_PASSWORD` and `_SHARE`
(`cargo test -p bohio-nt --test real_server one_source -- --ignored`). Its other test restarts the machine, and only with
`BOHIO_NT_RESTART=yes`.
