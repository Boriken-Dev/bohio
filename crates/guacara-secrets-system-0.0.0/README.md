# guacara-secrets-system

[![Version](https://img.shields.io/badge/version-planned-lightgrey.svg)](https://github.com/Boriken-Dev/guacara/blob/main/CHANGELOG.md#unreleased)
[![Rust version](https://img.shields.io/badge/rust-1.89%2B-blue.svg)](https://github.com/Boriken-Dev/guacara/blob/main/Cargo.toml)
[![License: MPL-2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/Boriken-Dev/guacara/blob/main/LICENSE)
[![CI](https://img.shields.io/github/actions/workflow/status/Boriken-Dev/guacara/test.yml)](https://github.com/Boriken-Dev/guacara/actions/workflows/test.yml)

A Guácara provider over **the system's own credential store**: Windows Credential Manager, the macOS Keychain and the
Linux Secret Service. It keeps nothing itself; what a person keeps through it is in the store every desktop already
has, where the system's own tools can see it.

## Features

- Lists (where the system's store can name its entries), looks at, reads, writes and removes items. An item is an
  entry of the store under the instance's `service`, kept as one encoded record: several fields, their kinds,
  `public`, `encoding`, the hosts and the title all survive.
- A record over what Credential Manager holds in one entry (2,560 bytes) is cut into chunks of 2,048 bytes and put
  together when it is read. The chunks are written before the head that names them, so a write that stops half way
  leaves the old value whole.
- Revisions are a counter of the service, never a digest of a value. `expect` and `create_only` hold a lock file
  between processes, so two writers never both win.
- A locked Secret Service or Keychain answers `locked` with `needs_person`: only a person at the system can open it.
- Never opens the real store in a test process.

## Installation

```bash
cargo add guacara-secrets-system --git https://github.com/Boriken-Dev/guacara
```

The `guacara` command and the desktop app have it built in (`guacara-providers`, feature `system`); a host that loads
providers from files loads the plugin crate `guacara-secrets-system-plugin`. Either way the provider's id is `system`.

| System | Store | Crate | Lists |
| --- | --- | --- | --- |
| Windows | Credential Manager | `windows-native-keyring-store` | yes |
| macOS | Keychain | `apple-native-keyring-store` | yes |
| Linux and other Unix with D-Bus | Secret Service | `zbus-secret-service-keyring-store` | yes |
| anything else | none | | answers `unavailable` |

Windows, macOS and Linux were each run against their real store.

## Quick start

```toml
[instances.keys]
provider = "system"
[instances.keys.settings]
service = "guacara"      # the default
```

```bash
guacara set secret:keys/github#token < token.txt
guacara get --show secret:keys/github#token
guacara list keys
```

## Configuration

| field | default | what |
| --- | --- | --- |
| `service` | `guacara` | the name every entry of the instance lives under, so another program's entries and these never meet, and two installations never share an entry; at most 64 characters once escaped |
| `others` | `false` | whether what other programs keep in the system's store is listed too, as `other:<name>`; it can be read and removed, never changed. The system may ask before it shows one |

An unknown key is refused.

## Behaviour worth knowing

- **Locked, and the system's own window.** `can_lock` is true: the system locks its store, and `unlock` asks the system
  to open it; `lock` is unsupported. `unlock` takes no secret (one is `refused`, and quoted nowhere),
  except on Linux where GNOME Keyring runs: there the password opens the keyring, or makes
  the first one, with nobody at the screen, and `state` says `takes_secret: true`. Unattended, it
  answers `locked` with `needs_person` and shows nothing. Attended, it asks the system for its window and answers
  `waiting` at once (the host watches `state`; a second `unlock` makes no second window); a window closed without
  opening the store is `refused` once, and the next `unlock` asks again. `state` answers `locked` with
  `takes_secret: false`, and `read`, `list`, `look`, `write` and `remove` answer `locked` with `needs_person`, without
  making the call that would wait for a person.
  - **Windows** (run): Credential Manager is never locked for a person who is logged on. `state` is unlocked and
    `unlock` is done.
  - **macOS** (run on x86-64, macOS 15): `state` answers unlocked, also while the Keychain is locked, because the crates
    that open it offer no way to ask that keeps the system's window away. `unlock` answers `locked` with
    `needs_person` and says that the system's window appears when the store is next used; the call that uses it waits for
    the person, so a host calls from a thread of its own. A window closed, or a wrong password given in it, is `refused`.
    Where nobody sits at the screen (a remote shell) a locked keychain answers `locked` with `needs_person` at once.
  - **Linux Secret Service** (run, GNOME Keyring): before every call the default collection's `Locked` property is
    read on the session bus (no item is opened, nothing prompts), kept for two seconds. `locked` and a bus with no
    keyring yet (the first password makes one) answer `locked` without the call; `unlock` attended starts the
    collection's unlock on a thread of its own, which shows the system's window, and answers `waiting`. A call that
    goes ahead gets a time limit of 30 seconds, because the collection can lock between the check and the call.
- **No store.** A system with no store, or a Linux session with no Secret Service on the bus (or no session bus),
  answers `unavailable` with a reason at once; the Linux provider remembers that for ten seconds, so repeated calls
  stay fast.
- **Test processes.** `GUACARA_NO_REAL_STORE=1` makes every call answer `unavailable` ("the system's store is not
  opened: GUACARA_NO_REAL_STORE is set") without touching the store. A host's test harness sets it; the provider's
  own tests never open the store at all.
- **The lock file** is `<service>.lock`, in `%LOCALAPPDATA%\guacara`, `~/Library/Application Support/guacara` or
  `$XDG_DATA_HOME/guacara` (else `~/.local/share/guacara`), and is always empty.
- **Names in the store.** An item `a.b/c` is the entry `h/a%2Eb%2Fc` (its head) and `c/a%2Eb%2Fc/<revision>/<n>` (its
  chunks) under the escaped service, plus `n/revision`, the counter, which goes with the last item (revisions of an emptied service start again at 1). An id
  is at most 200 characters once escaped.
- **Not done.** The item kind `session`, `act`, and entries other programs wrote under the same service (they are not
  listed and a head that is not ours reads as a fault).

## API overview

| Item | Purpose |
| --- | --- |
| `System` | the provider, `SecretProvider` and a Guatiao provider with the id `system` |
| `SystemSettings` | its settings |
| `NO_REAL_STORE` | the name of the variable that keeps the real store closed |

## Development

```bash
cargo test -p guacara-secrets-system
GUACARA_TEST_REAL_STORE=1 cargo test -p guacara-secrets-system real_store -- --ignored
```

The contract suite and the behaviour tests run on an in-memory store with the limits of Credential Manager. The one
test of the real store is ignored unless asked for; it uses a service name of its own, made at random, and takes every
entry it made away. It needs a store that answers (a Linux session with a running, unlocked Secret Service).

### Releasing

Nothing is published yet.

## License

[MPL-2.0](https://github.com/Boriken-Dev/guacara/blob/main/LICENSE).
