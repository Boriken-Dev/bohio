# guacara-secrets-file

[![Version](https://img.shields.io/badge/version-planned-lightgrey.svg)](https://github.com/Boriken-Dev/guacara/blob/main/CHANGELOG.md#unreleased)
[![Rust version](https://img.shields.io/badge/rust-1.89%2B-blue.svg)](https://github.com/Boriken-Dev/guacara/blob/main/Cargo.toml)
[![License: MPL-2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/Boriken-Dev/guacara/blob/main/LICENSE)
[![CI](https://img.shields.io/github/actions/workflow/status/Boriken-Dev/guacara/test.yml)](https://github.com/Boriken-Dev/guacara/actions/workflows/test.yml)

A Guácara provider that **keeps its items in a sealed file**: one master key encrypts them, and each password (or
32-byte key) slot of the file wraps that key, like LUKS. It passes the whole contract suite of `guacara-api`, and two
instances or processes on one file see each other's writes and lose none.

## Features

- Lists items a page at a time (by query or by exact host), looks at one, reads several fields in one call (or the
  main one), writes with revisions, `expect`, `create_only` and `drop`, names the items it makes, and removes.
  Revisions come from one counter kept in the file.
- Starts locked: `unlock` takes a password (a wrong one is `refused`) and `lock` drops the open file and its key.
  With `locks_after_secs` it locks itself that long after it was opened.
- Its own actions: `set_up` makes the file (when `create` is set and the file is not there), and while it is open
  `add_password`, `change_password` and `remove_password` change the file's password slots without encrypting the
  items again.
- With `key`, a 32-byte key (in base64, usually a reference to another instance) that opens a key slot of the file,
  it opens itself whenever it is used, until it is locked by hand.
- Every call reads the file again, so a write by another instance is seen on the next call; a write that meets
  another writer's change reads the file again and tries again.

## Installation

```bash
cargo add guacara-secrets-file --git https://github.com/Boriken-Dev/guacara
```

The library has no Cargo features and depends on `guacara-api`, `guacara-sealed`, `base64` and `zeroize`. A host that
loads providers from files loads the plugin crate `guacara-secrets-file-plugin`, which offers `FileStore` with the id
`file`.

## Quick start

```rust
use guacara_api::guatiao::{Map, Value};
use guacara_api::testing::NoHost;
use guacara_api::{Acted, Acting, Answer, Field, Outcome, Read, Reading, SecretProvider, Writing};
use guacara_secrets_file::{FileSettings, FileStore, SET_UP};

# fn main() -> Result<(), guacara_api::guatiao::library::ProviderError> {
# let dir = std::env::temp_dir().join(format!("guacara-secrets-file-readme-{}", std::process::id()));
# std::fs::create_dir_all(&dir).expect("a directory");
let mut settings = FileSettings::new(dir.join("items.sealed"));
settings.create = true;
let store = FileStore::try_from(settings)?;

let mut input = Map::new();
input.set("password", "correct horse battery staple");
let mut set_up = Acting::default();
set_up.action = SET_UP.to_owned();
set_up.input = Some(Value::from(input));
assert_eq!(Acted::from_answer(&store.act(set_up, &NoHost)?)?.outcome, Outcome::Done);

let mut write = Writing::default();
write.item = Some("github".into());
write.fields = vec![Field::new("token", "ghp_example")];
store.write(write, &NoHost)?;

let mut ask = Reading::default();
ask.item = "github".into();
ask.fields = vec!["token".into()];
let read = Read::from_answer(&store.read(ask, &NoHost)?)?;
assert_eq!(read.fields[0].value.expose(), "ghp_example");
# drop(store);
# std::fs::remove_dir_all(&dir).expect("removed");
# Ok(())
# }
```

## Configuration

| field | default | what |
| --- | --- | --- |
| `path` | required | the sealed file |
| `create` | false | whether `set_up` is offered to make the file, and its directory where that alone is missing, when it is not there; without it a missing file makes the instance unavailable |
| `locks_after_secs` | none | how long after it was opened the instance locks itself |
| `key` | none | a 32-byte key in base64 that opens a key slot of the file (sensitive; may be a `secret:` reference) |

An unknown key is refused.

## API overview

| Item | Purpose |
| --- | --- |
| `FileStore` | the provider, `SecretProvider` and a Guatiao provider with the id `file` |
| `FileSettings` | its settings |
| `SET_UP`, `ADD_PASSWORD`, `CHANGE_PASSWORD`, `REMOVE_PASSWORD`, `PASSPHRASE` | the action names, and the label of the first password |

## What the file protects, and what it does not

- Removing or changing a password does not lock out a copy of the file kept from before: the old password still
  opens that copy and gives the master key the file still uses.
- A whole older copy of the file put back in its place before it was opened opens as it is; the file alone cannot
  tell. While an instance holds it open, an older copy put in its place is a fault, until the instance is locked and
  unlocked again. A host that wants to notice a rollback across opens keeps the write counter elsewhere.
- On Unix the file is made readable by its owner only; on Windows it takes its directory's access list.

## Development

```bash
cargo test -p guacara-secrets-file
```

The tests run the contract suite against the library and against its plugin library loaded as a host loads it, and
check two instances on one file.

### Releasing

Nothing is published yet.

## License

[MPL-2.0](https://github.com/Boriken-Dev/guacara/blob/main/LICENSE).
