# guacara-secrets-remote

[![Version](https://img.shields.io/badge/version-planned-lightgrey.svg)](https://github.com/Boriken-Dev/guacara/blob/main/CHANGELOG.md#unreleased)
[![Rust version](https://img.shields.io/badge/rust-1.89%2B-blue.svg)](https://github.com/Boriken-Dev/guacara/blob/main/Cargo.toml)
[![License: MPL-2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/Boriken-Dev/guacara/blob/main/LICENSE)
[![CI](https://img.shields.io/github/actions/workflow/status/Boriken-Dev/guacara/test.yml)](https://github.com/Boriken-Dev/guacara/actions/workflows/test.yml)

A Guácara provider over **another Guácara**: the items that a paired machine, or a program that shares vaults on this computer
such as the desktop app, lets this one use, asked over a proven link each time. A reference names one as `secret:<instance>/<their instance>%2F<their item>#<field>`.

## Features

- Lists, looks, reads, writes and removes, as far as the other machine lets this one; it does not lock or act.
- A write or a removal is asked for once. When the link ends before its answer, the answer says that it may have been
  done.
- The other machine decides every request: what is not granted is `Refused`, and a use its owner must confirm waits for
  them.
- Nothing is kept here. A host's own cache may keep a value until the end it carries.
- It says that it relays, so a host that serves other machines serves its items onwards only where its settings say so (`passes_on`);
  the other side is then told who asked first.

## Installation

```bash
cargo add guacara-secrets-remote --git https://github.com/Boriken-Dev/guacara
```

| Feature | Default | Adds |
| --- | --- | --- |
| `web` | no | addresses over `ws://`, `wss://` and `webtransport://` |
| `serial` | no | addresses over a serial line, `serial://` |

The `guacara` command and the desktop app have it built in (`guacara-providers`, feature
`remote`).

## Quick start

Pair the two machines (`guacara peers pair`, in
[the command's README](https://github.com/Boriken-Dev/guacara/tree/main/crates/guacara-cli#between-two-machines)), then name the
other as an instance:

```toml
[instances.desk]
provider = "remote"
[instances.desk.settings]
address = "desk.example.org:7722"
peer = "sha256:..."                  # as `guacara peers list` shows it
# identity = "/etc/guacara/identity.pem"   # this machine's, a full path; default: guacara/identity.pem in the
#                                          # configuration directory
```

```bash
guacara list desk
guacara get --show secret:desk/vault%2Fgithub#password
```

What is shared on this computer needs no address and no id. Where that is comes from the variable `GUACARA_SOCK`
(`pipe://NAME`, `pipe:///PATH`), or else is this user's usual place; the desktop app shares there once `Let other programs ask`
is on, and asks about each program the first time. It gives nothing from a vault that is locked.

```toml
[instances.here]
provider = "remote"
```

## API overview

| Item | Purpose |
| --- | --- |
| `Remote` | the provider, id `remote`; `Remote::over` for a link of one's own |
| `RemoteSettings` | its settings |

## Development

```bash
cargo test -p guacara-secrets-remote
```

The tests run the contract suite over links in memory.

### Releasing

Nothing is published yet.

## License

[MPL-2.0](https://github.com/Boriken-Dev/guacara/blob/main/LICENSE).
