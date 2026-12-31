# `guacara-secrets-remote` — API header

Header-file-style reference for the `guacara-secrets-remote` crate. It ships inside the package and is self-contained.
Development documentation lives with the source at <https://github.com/Boriken-Dev/guacara>.

Cargo features, none by default: `web` (addresses over `ws`, `wss` and `webtransport`), `serial` (over a serial line). MSRV 1.89, edition 2024. Depends on `guacara-api` and `guacara-link`. The crate forbids `unsafe`.

```rust
#[derive(Provider)]   // id "remote", name "Another Guácara", config = RemoteSettings
pub struct Remote;                                   // SecretProvider; Debug
Remote::over(guacara_link::Dialer) -> Remote        // a machine
Remote::over_door(guacara_link::Dialer) -> Remote   // what this computer shares; only the words of an answer differ
impl TryFrom<RemoteSettings> for Remote { type Error = ProviderError; }   // connects to nothing, opens no file
pub struct RemoteSettings { pub address: String, pub peer: String /* sha256:... */, pub certificate: Option<String> /* sha256:... */, pub identity: Option<PathBuf> }
```

- `address`: `tcp://HOST:PORT` (or `HOST:PORT`) is a machine, and `peer` is required; so are `ws://HOST/PATH`, `wss://HOST/PATH` and
  `webtransport://HOST:PORT` with `web`, and `serial://PORT` with `serial`. One that this build cannot use is a wrong setting. `pipe://NAME` or `pipe:///PATH` is a place on this
  computer. Empty is where vaults are shared on this computer: what `GUACARA_SOCK` names, else this user's usual place. At
  such a place `peer` may be left out, since the system says that what listens there is this user's, and nothing is sent
  otherwise. A `GUACARA_SOCK` that names no place, or one where nobody answers, is the answer: nothing else is tried.
- `certificate`: the hash that `wss` or `webtransport` has to find there. Absent, the system's authorities say. `peer` is proven besides.
- `identity`: the file with the key to ask as, made on first use. Absent, `guacara_link::Identity::default_path()` for a machine,
  `Identity::program_path()` on this computer. Whoever shares there asks the person about this key the first time.
- `Caller::through` of a request goes along to the other side.
- `hold` and `watch` ask the other side; unsupported where the vault there does not do it. A `watch` waits 25 seconds at most.
- `describe`: `can_list`, `can_look`, `can_write`, `can_hold`, `can_watch`, `relays`; it writes and removes, and every slot not named here is unsupported.
  Whether this machine may is the other's to say: `Refused`. A write or a removal is asked for once; `Unreachable` then
  says that it may have been done. `state` is always unlocked: the locks are
  the other machine's, and an item behind one answers `Unavailable` ("locked at the other machine").
- `vaults`: the other side's, each `name` what its items' ids begin with, with what this machine may do with all of it. One
  behind a lock there is `Unavailable`; one of which this machine was given single items has no `id` and no act.
- An item's id is `<their instance>/<their item>`, so a reference escapes the slash: `secret:desk/vault%2Fgithub#password`.
- `Refused`: not granted, not confirmed, or the machine at `address` is not `peer`. `Unreachable`: not there, the link
  ended, or no answer within 150 seconds (or the caller's `deadline_ms`).
- One link is held and made again when it ended. The connection is made directly, not through the host.
- Built for `wasm32-unknown-unknown` it is the same provider over `Host::carry`: `address` is `ws://` or `wss://` and never empty, `peer` is
  required, and the key it asks as is the host's own.
