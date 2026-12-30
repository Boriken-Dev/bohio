# `bohio-smb` — API header

Header-file-style reference for the `bohio-smb` crate: the `smb` provider of the `bohio_files` kind, a share of an SMB 2 or 3 server
(Windows, Samba, a NAS), with every setting and gotcha, so it can be configured and embedded without reading its source. Development
documentation lives with the source at <https://github.com/Boriken-Dev/bohio>.

No Cargo features. **MSRV Rust 1.90** (`smb2` needs it; the rest of the workspace builds with 1.89). Depends on `bohio-api` (the kind),
`smb2` (the SMB 2 and 3 client, in Rust), `tokio` (a small runtime for each source) and `tracing`. `#![forbid(unsafe_code)]`. Version
`0.0.0-alpha.0`, not published.

Imports: the root holds `Smb` (the provider; `Smb::try_from(settings)`, which checks the settings and touches no network), `SmbSettings`
(its settings; `SmbSettings::new(host, share, user)` has every default, and the embedder sets `password`), `ID` (`"smb"`) and `library`
(written by `guatiao::local_providers!`: `registry.register_local("bohio-smb", bohio_smb::library)`; `bohio` does it with feature `smb`,
which is not on by default). `Smb::with_password(settings, SharedPassword)` is for a host that has other clients of the account:
the password is that one (`bohio_api::sign_in`), and `settings.password` is not read. A source whose shared password is not set
yet is `unavailable` and opens nothing.

## The provider

Provider id `smb`. `[source.<name>] provider = "smb"` and:

| Key | Default | Meaning |
| --- | --- | --- |
| `host` | required | the server's name or address; refused when it holds whitespace, a control character, `/`, `\` or `@` |
| `port` | `445` | 1 to 65535 |
| `share` | required | the share's name (`media`, `C$`), without the server; refused when it holds `/`, `\` or a control character |
| `root` | the share's top | the folder of the share that is the source's `/`; `/` or `\` separate its names; `..` is refused |
| `user` | required | a name, `DOMAIN\name`, or `name@domain` (a user principal name, sent as written); an empty name is refused |
| `domain` | none | the account's domain, when `user` does not name it; refused when `user` names another one |
| `password` | required | a **reference** (`file:PATH`, `credential:NAME` or `secret:INSTANCE/ITEM#FIELD`), never the secret; the node reads it when it builds the source and again when something is opened on it. The schema marks `host` and `port` as deciding who gets it (`x-destination`) |
| `require_encryption` | `false` | refuse a server that cannot encrypt, before anything is signed in, and encrypt everything |
| `connect_timeout` | `15s` | connecting, negotiating, and each step of signing in and connecting the share; not zero. Every time here is `bohio_api::Interval` |
| `operation_timeout` | `30s` | how long the server may be silent on a request before it fails; not zero |
| `reconnect_after` | `5s` | after a failed connect the source is `unavailable` without trying for this long (`0s` tries every use); it does not apply to a refused sign-in |
| `request_bytes` | `1048576` | the most one read, write or listing request carries; the server's limits cap it; at least 65536 |
| `worker_threads` | `2` | threads of the source's runtime; at least 1 |

A key it does not have, or a value that cannot work, is refused naming the key before the provider is built. An administrative share
(`C$`) and an account named `administrator` or `root` are accepted and logged as `non-default:` by the built-in provider.

## Signing in

- One source is one connection to one share, made at the first use (`describe`, `open_dir`) and shared by every call.
- **NTLM with a password only**: no Kerberos, no stored or current-user credentials, no guest and no anonymous access. A server or domain
  that refuses NTLM refuses the source.
- Every message is signed, and an unsigned answer is refused. A guest or anonymous session offered in place of the account is refused.
- **A refused sign-in is sent once.** After the server has judged the account (a wrong password, a locked, disabled or expired account, a
  logon type it does not allow, a guest session) every use is `unavailable` with that reason until the source is made again (a changed
  setting or password), because accounts lock. A connection that fails for another reason, one that hangs up or stays silent during the
  sign-in included, is tried again at a use after `reconnect_after`. With a shared password, a status that says the password or the
  account is turned down is told to the other clients, which then do not send it; a logon type the server does not allow and a
  guest session are this source's own.
- Encryption needs SMB 3. A server or a share that asks for it gets it. With `require_encryption` a server speaking SMB 2.0.2 or 2.1, or
  offering no cipher, is `unavailable` saying so.

## Files

`open_dir(path)` takes a `/`-separated path that starts with `/`; `/` is the configured `root`. A `..`, an absolute name or a NUL below a
directory is `outside_root` before it reaches the server. `describe` offers `read`, `write`, `set_times`, `set_readonly`, `statvfs`,
`atomic_replace`, `sync`, `list_stats` and `posix_paths`; it **lacks `confined`, `symlink`, `hard_link` and `set_mode`**.

- **Not confined**: the server resolves each name by path on every call, so a junction or a symbolic link inside a directory can lead out
  of it, and `fs_roots` are held to lexically. The account's permissions on the server are the only limit behind them.
- **Links** of a Windows server (symbolic links, junctions) are told apart: `stat` with `follow` false reports `symlink`, `remove_file`,
  `remove_dir` and `rename` act on the link, and `remove_dir_all` never goes into one. Other reparse points (a deduplicated file, a cloud
  placeholder) are files and directories. `set_times` and `set_readonly` follow links.
- **A link a Samba server follows itself (`follow symlinks`) cannot be seen over SMB**: it looks like what it points at, so
  `remove_dir_all` goes through it and `stat` with `follow` false reports the target.
- `symlink`, `read_link` and `set_mode` are `unsupported`, `hard_link` too. The `mode` of `create_dir` and `open_file` is ignored.
- `FileStat` carries the Windows attribute bits and `readonly`; no mode, inode, link count or owner.
- A read-only file is not removed (`denied`), by `remove_dir_all` either, which stops there with the rest of the tree in place.
- `remove_dir_all` holds each folder it is in open so that nobody renames or deletes it meanwhile.
- A file is one handle on the server for as long as it is open, read and written at offsets; a large `read_at` or `write_at` is cut into
  requests of `request_bytes`, one at a time. Others may read, write, rename and delete it meanwhile.
- **Append** asks where the end is and writes there: two writers of one file can overwrite each other.
- `truncate` at open empties the file right after opening it; without `write` or `append` it is `invalid`. `sync` is SMB's flush.
- Characters Windows refuses in a name (`" * : < > ? \ |`, control characters, a trailing space or period) are stored as the private-use
  characters macOS writes for them, so such a name looks different on the server.
- DFS links are not followed (`unsupported`).

## Errors

The contract's words come from the server's NT status, never from its text: `not_found`, `denied`, `exists`, `not_a_directory`,
`is_a_directory`, `not_empty`, `invalid`, `unsupported`, `crosses_devices`, else `io`. A request the server does not answer within
`operation_timeout` is `io`. A lost connection is `unavailable` saying so; the next use connects again, and **nothing is sent twice**: a
write, a removal or a rename that was in flight may or may not have happened.

## Tests

`cargo test -p bohio-smb`: unit tests for the paths, the settings and the error words, and `tests/sign_in.rs` against a fake that answers
only the negotiation and the sign-in (refused once, guest refused, a hang-up retried, `require_encryption` against SMB 2.1). No files are
served by it. `tests/real_server.rs` is ignored: it runs `bohio_api::contract::files` and more against a share named by
`BOHIO_SMB_ADDRESS`, `_SHARE`, `_USER`, `_DOMAIN` and `_PASSWORD` (`cargo test -p bohio-smb --test real_server -- --ignored`).
