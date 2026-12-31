# `guacara-secrets-file` — API header

Header-file-style reference for the `guacara-secrets-file` crate: every public item with its signature, contract and
gotchas, so the crate can be used without reading its source. It ships inside the package and is self-contained.
Development documentation lives with the source at <https://github.com/Boriken-Dev/guacara>.

No Cargo features. MSRV 1.89, edition 2024. Depends on `guacara-api`, `guacara-sealed`, `base64`, `getrandom`, `web-time` and `zeroize`. The
crate forbids `unsafe`. The crate root exports everything below; there are no public modules.

```rust
#[derive(Provider)]   // id "file", name "File", config = FileSettings
pub struct FileStore { /* private */ }          // SecretProvider; Debug (path and settings, never the key)
impl TryFrom<FileSettings> for FileStore { type Error = ProviderError; }
FileStore::at_the_host(settings) -> Result<FileStore, ProviderError>
    // the host of each call keeps the file (`Host::file`), under the name `path`; in a browser every instance is one

pub struct FileSettings { pub path: PathBuf, pub create: bool, pub locks_after_secs: Option<u64>,
                          pub key: Option<Secret<String>> }
FileSettings::new(path: impl Into<PathBuf>) -> FileSettings   // every other setting at its default

pub const SET_UP: &str = "set_up";
pub const ADD_PASSWORD: &str = "add_password";
pub const CHANGE_PASSWORD: &str = "change_password";
pub const REMOVE_PASSWORD: &str = "remove_password";
pub const PASSPHRASE: &str = "passphrase";       // the label of the password set_up makes
pub const KEY: &str = "key";                     // the label of the slot made for the setting `key`
```

The settings derive `ToValue`, `FromValue`, `Schema`, `Debug`, `Clone`, `PartialEq` and `Eq`; an unknown key is
refused and `path` is required. `key` is sensitive in the schema and prints as nothing; it is 32 bytes in standard
base64 and is usually written as a `secret:` reference, which the host resolves before the instance is built.

`TryFrom` errors with a bad value for an empty `path`, `locks_after_secs` of 0, or a `key` that is not 32 bytes in
base64. It touches no file.

## Behaviour

- **State.** `describe` says it lists, looks, writes, locks, acts and keeps places (`can_place`,
  `can_write_places`). `state` answers:
  - open: unlocked, with the actions `add_password`, `change_password` and `remove_password` and `locks_in`;
  - the file's directory is not there: unavailable, unless `create` is set and the directory above it is there;
  - the file is not there and `create` is set: locked, `takes_secret` false, with the action `set_up`; `unlock`
    answers `Locked` and every item call answers `Locked`;
  - the same with `key`: unlocked and empty, with the action `set_up`; the first write makes the file, opened by the key
    and no password, and `set_up` makes one that both open;
  - the file is not there and `create` is not set: unavailable;
  - the file is there and not open: locked, `takes_secret` true.
- **Unlock and lock.** `unlock` takes a password and tries the file's password slots; a wrong one, or none, is
  `Refused` as data (quoting nothing). `lock` drops the open file and its master key, and nothing of the items is
  held between calls in any state. With `locks_after_secs` the instance locks itself that long after it was opened.
- **The key.** With `key` the instance opens the file's key slot by itself whenever a call needs it, until `lock`
  is called; a password `unlock` after that opens it again, and the key opens it again after a timed lock. A key
  that opens no slot leaves it locked. `unlock` never uses the key.
- **Items.** Every call reads the file again. Lists are ordered by id, paged by `after` and `limit` (default 100,
  at most 1000), filtered by `query` (id, title, public user name or host, without regard to case) and by exact `host`. A read with
  no field names answers the main field: `password`, else the first non-public field that is not a seed or key.
  A read with a lease is `Refused`. Writes honour `create_only`, `expect` and `drop`, take a missing `kind` as
  `login` and a field's missing kind from its name; an item with no id is named `item-<n>`. Options are a bad value.
  Revisions are one counter for the whole file, so a revision is never repeated, even for a removed item.
- **Holds.** Kept in the file, sealed, so every program that opens it goes by them; taking one leaves the vault's `revision` as it is.
  `watch` is unsupported.
- **Vaults.** `vaults` answers one, as `state` stands, where every act is allowed. While open it has an `id`, random, kept with
  the items from the first save on, so a copied, moved or re-keyed file has the same; a `revision`, random, new at every save;
  and `changed_at`. Locked, or before the first save, it has none of the three. A build that does not know them drops them when
  it saves, and the vault then gets another `id`.
- **Places.** Kept with the item (`Place::tidy`d): a write's `places` absent leaves them, a list replaces them, an
  empty list moves the item to the top; `list` takes `under` and `deep`. `places` answers the folders the items make
  (`Placed::gathered`), each `folder`, writable, with the count of items directly in it. A folder is there only while
  an item sits in or beneath it: there is no action that makes an empty one.
- **Writers.** A write over another writer's change (another instance, another process) reads the file again and
  applies the request again, up to 32 times, then fails with an internal error. `expect` is checked against the
  file as it stands, not against what this instance last saw. A write waits for another writer's lock for the
  caller's `deadline_ms`, else 5 seconds, then fails with a fault that names the lock.
- **A re-keyed file.** When the file was re-keyed (a new master key) by someone else, the open instance answers
  `Locked` and drops what it held; the new password opens it again.
- **Faults** name the setting `path`, never a value: unreadable or unwritable file, a file that does not verify,
  a file that is not a sealed file this provider opens, or a payload that is not this provider's items.

## Actions

Each takes a Guatiao map, described by the action's form. An action with an item is a bad value.

| Action | Offered | Input | Answers |
| --- | --- | --- | --- |
| `set_up` | the file is not there and `create` is set | `password` | done, and the instance is open, the file's directory made too where it alone was missing; `Conflict` when the file is there |
| `add_password` | open | `label`, `password` | done; `Conflict` when a slot has the label |
| `change_password` | open | `current`, `password` | done; `Refused` when `current` opens no password slot |
| `remove_password` | open | `label` | done; `Missing` for an unknown label; `Refused` for the last password |

An empty password or label is a bad value. Adding, changing and removing a password rewrite only the file's header.
Key slots are not offered as actions; `guacara-sealed` adds them.

## The file

The file is a `guacara-sealed` file: one random master key encrypts the payload, each slot wraps it. The payload is
one Guatiao map in Guatiao's wire encoding: `revisions` (the counter), `made` (the id counter) and `items`, a map
by id of `title`, `kind`, `hosts`, `fields` (each `name`, `value`, `kind`, `public`, `encoding`), `revision` and
`places` (each a map of `segments`; absent in a file written before items had places, which reads as the top). It
is decoded and encoded in wiped memory, into a buffer sized once.

## Gotchas

- Removing or changing a password does not lock out a copy of the file kept from before: the old password still
  opens that copy and learns the master key the file still uses. Only a re-key (`guacara-sealed`'s `rekey`) ends
  that.
- A whole older copy of the file put back in its place before the instance opened it opens as it is. While the
  instance is open, a call that finds an older copy of the file (a lower write counter) is a fault that says an older
  copy was put in its place, never a value, until `lock` and `unlock` open it again.
- Only the master key is held while open; the items are decoded per call and wiped when the call ends. Guatiao
  exposes no count of wiped allocations, so the tests check what the instance holds, not the allocator.
- Every call pays one file read and one payload decryption; a write pays one write and an fsync.

## Run on

The suite, the plugin test and the concurrency test `instances_writing_at_once_on_one_file_lose_no_update` (30 runs in
a row on each system, none failed) passed on Windows, Linux (aarch64 and x86-64) and macOS 15 (x86-64). By hand with the
`guacara` command, on Linux and on macOS: `act <instance> set_up` with the password on standard input made the file
(0600, beside a 0600 lock); `set`, `list`, `places`, `get` and `copy` worked through an instance whose `unlock_with`
reads the password from another instance, and a wrong password there answered refused (status 6); a file behind a
symbolic link stayed a link while its target changed; no secret text was in the file.
