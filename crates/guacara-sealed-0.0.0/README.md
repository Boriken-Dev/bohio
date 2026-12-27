# guacara-sealed

[![Version](https://img.shields.io/badge/version-planned-lightgrey.svg)](https://github.com/Boriken-Dev/guacara/blob/main/CHANGELOG.md#unreleased)
[![Rust version](https://img.shields.io/badge/rust-1.89%2B-blue.svg)](https://github.com/Boriken-Dev/guacara/blob/main/Cargo.toml)
[![License: MPL-2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/Boriken-Dev/guacara/blob/main/LICENSE)
[![CI](https://img.shields.io/github/actions/workflow/status/Boriken-Dev/guacara/test.yml)](https://github.com/Boriken-Dev/guacara/actions/workflows/test.yml)

An encrypted file that works like LUKS: **one random master key encrypts the payload, and each key slot wraps that
master key** under a password (Argon2id) or a 32-byte key. Any one slot opens the file; adding, changing or removing
a slot rewrites only the header. The payload is opaque bytes; the crate knows nothing of what is in it.

## Features

- Slots of two kinds: `password` (Argon2id, at least 64 MiB, 3 passes, 1 lane by default) and `key` (a 32-byte key
  another store holds, through HKDF-SHA256), each with a label that is not secret.
- XChaCha20-Poly1305 for the payload and every slot, a fresh payload key (HKDF under a new random salt) and a fresh
  192-bit random nonce on every write.
- The header's slots are bound by a code under a key derived from the master key: a slot added, removed, altered or
  spliced in from another file without the master key is found as soon as a slot opens.
- Argon2id costs a file may ask for are bounded on both sides before anything is derived, and so is the sum a
  password unlock may spend over all a file's password slots (`MAX_UNLOCK_WORK`); `Locked::unlock_password_slot`
  tries one slot by its id. Every length and count is checked before memory is taken for it.
- Writes are whole and one at a time: a temporary file in the same directory, flushed and renamed over the file,
  under a lock file beside it, waited for within a time limit (`Error::Busy` after it); a write over a file another
  writer changed since it was read answers `Error::Changed` (another counter or another header code), and one over an
  older copy put back answers `Error::RolledBack`. A symbolic link at the path is followed: its target is replaced.
- The master key, derived keys and the opened payload live in memory that is wiped when dropped; no `Debug`,
  `Display` or error holds any of them.

## Installation

```bash
cargo add guacara-sealed --git https://github.com/Boriken-Dev/guacara
```

No Cargo features. It depends on RustCrypto's `argon2`, `chacha20poly1305`, `hkdf`, `hmac` and `sha2`, on
`getrandom` and on `zeroize`.

## Quick start

```rust
# fn main() -> Result<(), guacara_sealed::Error> {
# let dir = std::env::temp_dir().join(format!("guacara-sealed-readme-{}", std::process::id()));
# std::fs::create_dir_all(&dir).map_err(guacara_sealed::Error::Io)?;
let path = dir.join("store.sealed");
let mut sealed = guacara_sealed::create(&path, guacara_sealed::NewSlot::password("passphrase", b"correct horse"))?;
sealed.write(b"what the payload holds")?;
let recovery = [7u8; 32];
sealed.add_key("recovery", &recovery)?;
drop(sealed);

let locked = guacara_sealed::open(&path)?;
assert_eq!(locked.slots().len(), 2);
assert!(matches!(locked.unlock_password(b"wrong"), Err(guacara_sealed::Error::Refused)));
let mut opened = locked.unlock_key(&recovery)?;
assert_eq!(opened.read()?.as_slice(), b"what the payload holds");
# drop(opened);
# std::fs::remove_dir_all(&dir).map_err(guacara_sealed::Error::Io)?;
# Ok(())
# }
```

## API overview

| Item | Purpose |
| --- | --- |
| `create`, `create_within`, `open` | make a file with its first slot (waiting for its lock within a limit); read one and check its header's shape |
| `Locked` | a file before a slot opened: `slots`, `counter`, `unlock_password`, `unlock_password_slot`, `unlock_key`, `set_lock_timeout` |
| `Sealed` | a file open: `read`, `write`, `add_password`, `add_key`, `remove_slot`, `change_password`, `rekey`, `counter`, `opened_by` |
| `NewSlot`, `SlotInfo`, `SlotKind` | a slot to make, and a slot as anyone may see it |
| `Cost`, `DEFAULT_COST`, `FLOOR`, `CEILING` | Argon2id's cost and its bounds |
| `Error` | why an operation did not happen; never holds a secret |

## What it protects, and what it does not

- **Removing or changing a password does not lock out an old copy.** Whoever kept a copy of the file and its old
  password still opens that copy and learns the master key, which the file goes on using. `Sealed::rekey` gives the
  file a new master key and file id, which ends that for every write after it.
- **A whole older file put back before the file is opened is not detected by the file alone.** `Sealed::counter`
  grows by one on every write and is verified once a slot opens: while the file is open, a read or a write that finds
  a valid file with a lower counter answers `Error::RolledBack`. A caller that keeps the counter elsewhere can also
  compare across opens.
- **Access to the file is the system's.** On Unix the file and its lock are made readable by their owner only
  (0600). On Windows they take the default access list of their directory, which in a user's own profile is that
  user's.
- A process that can read this process's memory while the file is open can read the master key.

## The file

Little-endian throughout. The format is the crate's own, versioned by its second field.

| Offset | Size | Field |
| --- | --- | --- |
| 0 | 8 | magic `SEALFILE` |
| 8 | 2 | format version, 1 |
| 10 | 2 | cipher id, 1 = XChaCha20-Poly1305 |
| 12 | 16 | file id, random, new on every re-key |
| 28 | 4 | header length `H`, from offset 0 through the header code (at most 8192) |
| 32 | 8 | write counter, one more on every write |
| 40 | 2 | slot count (1 to 32) |
| 42 | ... | slots, each a 2-byte length then that many bytes (below) |
| `H - 32` | 32 | header code: HMAC-SHA256 over bytes 0 to `H - 32` and the payload's first 60 bytes |
| `H` | 32 | payload salt, new on every write |
| `H + 32` | 24 | payload nonce, new on every write |
| `H + 56` | 4 | cipher text length `N`, tag included (16 to 64 MiB + 16) |
| `H + 60` | `N` | cipher text, then its 16-byte tag; the file ends here |

A slot, after its length:

| Size | Field |
| --- | --- |
| 2 | id, unique in the file |
| 1 | kind: 1 password, 2 key; another is kept as it is and never opens |
| 1 | label length (at most 64) |
| ... | label, UTF-8, not secret |
| 16 | salt |
| 12 | password only: Argon2id memory in KiB, passes, lanes (three 4-byte numbers) |
| 24 | nonce |
| 48 | the master key, wrapped: XChaCha20-Poly1305 cipher text and tag |

Keys, all 32 bytes:

- a password slot's key is Argon2id (version 0x13) of the password under the slot's salt and cost; a key slot's is
  HKDF-SHA256 of the key under the slot's salt, info `sealed-file v1 key slot`;
- the wrapping's associated data is bytes 0 to 28 (magic, version, cipher, file id) then the slot from its id through
  its cost: a slot's cost or label cannot be changed, nor the slot moved to another file, without its unwrapping
  failing;
- the header code's key is HKDF-SHA256 of the master key with no salt, info `sealed-file v1 header mac` and the file
  id;
- the payload's key is HKDF-SHA256 of the master key under the payload salt, info `sealed-file v1 payload` and the
  file id; the payload's associated data is bytes 0 to 28.

Opening refuses a slot whose cost is under 19 MiB, 2 passes or 1 lane, or over 1 GiB, 32 passes or 16 lanes, or
whose memory is less than 8 KiB per lane, before deriving anything. XChaCha20-Poly1305 was chosen over AES-256-GCM
for its 192-bit nonce, which may be drawn at random for every write without counting, and because it runs in constant
time without hardware support.

## Development

```bash
cargo test -p guacara-sealed
```

The tests include a known-answer file whose bytes are written in the test, every single-byte change of a small file,
and Argon2id against published test vectors.

### Releasing

Nothing is published yet.

## License

[MPL-2.0](https://github.com/Boriken-Dev/guacara/blob/main/LICENSE).
