# `guacara-secrets-bitwarden` — API header

Header-file-style reference for the `guacara-secrets-bitwarden` crate: every public item with its signature, contract
and gotchas, so the crate can be used without reading its source. It ships inside the package and is self-contained.
Development documentation lives with the source at <https://github.com/Boriken-Dev/guacara>.

No Cargo features. MSRV 1.89, edition 2024. Depends on `guacara-api`, `guatiao-serde` (to read the server's JSON) and
RustCrypto crates (AES-256-CBC, HMAC-SHA256, PBKDF2, HKDF, Argon2id, RSA-OAEP, SHA-1/256/512). The crate forbids
`unsafe`, opens no socket and starts no process: every exchange with the server goes through the `Host` the caller
passes (`fetch`, the `guacara_host` kind's generation 1).

```rust
#[derive(Provider)]   // id "bitwarden", name "Bitwarden", config = BitwardenSettings
pub struct Bitwarden { /* private */ }          // SecretProvider; Debug (shows the server only)
impl TryFrom<BitwardenSettings> for Bitwarden { type Error = ProviderError; }

pub struct BitwardenSettings {                  // Default; ToValue, FromValue, Schema, Debug, Clone
    pub server: Option<String>,                 // https://vault.bitwarden.com; https unless allow_http
    pub identity_url: Option<String>,           // <server>/identity (Bitwarden's clouds: their own)
    pub api_url: Option<String>,                // <server>/api
    pub allow_http: bool,                       // false
    pub email: Option<String>,                  // needed to unlock
    pub password: Option<Secret<String>>,
    pub client_id: Option<String>,              // with client_secret: a personal API key
    pub client_secret: Option<Secret<String>>,
    pub device_id: Option<String>,              // a UUID; made per instance when absent
    pub timeout_secs: u64,                      // 60
    pub ttl_secs: Option<u64>,                  // keep the encrypted vault; ask_again_in
}
```

Settings refuse an unknown key. `TryFrom` is a bad value for a zero `timeout_secs` or `ttl_secs`, a `server`,
`identity_url` or `api_url` that is not `https` (or `http` with `allow_http`) or names no host, an `email` with no
`@`, `client_id` without `client_secret` (or the reverse), and a `device_id` that is not a UUID. Building an instance
sends nothing; with no `device_id` it makes one from the system's randomness.

## Slots

| Slot | Answer |
| --- | --- |
| `describe` | title `Bitwarden`; `can_list`, `can_look`, `can_lock` and `can_place` true; `can_write`, `can_act` and `can_write_places` false |
| `state` | `Unlocked`; `Locked` with `takes_secret: true` when there is no password to unlock with or a caller locked it; with a configured password, unlocks first. A password or an API key the server refused, or a login that needs a second step, is `Locked` with a why; any other failure `Unavailable` |
| `unlock` | the master password in `secret`: logs in when there is no login, then opens the vault. `Refused` for a wrong password (or code); `Locked` for none. Two-step login or the new-device check: `NeedsInput` with `form` (`code`) and `token`; the next `unlock` carries `token` and the code in `input` (or `secret`) |
| `lock` | forgets the keys, the kept vault and a pending second step; keeps the login; the instance stays locked until a caller unlocks it |
| `read` | fields by name; none named reads `password`, else `notes`; an SSH key item (kind `key`) has `private_key` (kind `key`, only by name) and `public_key` (public); `totp` is the current code with `expires_in`; `totp_seed` only by name; `unless_revision` answers `unchanged`; `Missing` for a non-id (the server is not asked), an item not there or in the trash |
| `vaults` | one, as `state` stands (so with a configured password it unlocks first), to read and use; once open its `id` is a digest of the API address and the account, and its `revision` the fixed word `live` |
| `look`, `list` | as `read` for the item, never a value, with its places; `list` pages by id (default 100, most 1000), `query` loose over id, title, user name and hosts, `host` equal to one host of the item's URIs without regard to case, `under` and `deep` by place |
| `places` | the account's folders (`folder`), its organisations (`organisation`) and the collections it can see (`collection`), an empty one included, each with the count of items directly in it; none writable |
| `write`, `remove`, `act` | unsupported |

Every slot answers a failure as data: `Locked`, `Unavailable` (host offers no network, refused address, no `email`,
an `unlock` whose API key is refused, a key derivation weaker than Bitwarden's clients accept, a two-step method that takes no code),
`Unreachable` (time limit, no connection, server busy or failing) or `Refused`. An answer the provider cannot read,
one past the size limit, or an item that fails its MAC is a fault (`internal`) that quotes none of it. A `why`
never quotes the server.

## Places

From the vault sync gives. A folder's name, decrypted with the account's key, nests with `/` (Bitwarden's own
convention), so `Work/Servers` is `[Work, Servers]` and `[Work]` is a place even when no folder has that name. An
organisation is one segment, its name (sync does not encrypt it); a collection's name, decrypted with its
organisation's key, nests with `/` beneath it: `[Org, Team, Servers]`. An item of the account sits in its folder; an
organisation's item sits in each collection it is in that the account can see, in the item's order, or in the
organisation itself when it is in none, and then in the account's folder it is filed in. A collection of an
organisation whose key the account does not hold is left out. Places cannot be written.

## Gotchas

- `device_id` is marked `installation_id` (`SettingUse`): a host that keeps an id for its installation fills it in. Without one
  each new instance is a new device to the server, which may ask for an e-mailed code.
- A configured password or API key that was refused, or a password that met a second step, is not sent again until a caller unlocks the vault or the
  instance is built anew: each try may count against the account or mail a code. A server that could not be reached is tried
  again with the next call.
- Key derivation runs on every unlock and every login: PBKDF2 with the account's iterations or Argon2id with its
  memory (up to 1 GiB).
- With no `ttl_secs` the whole encrypted vault is fetched for every call.
- An unlock that needs a second step holds it for ten minutes.
- A folder named as an organisation shares its place, which is described as the organisation.
- The plugin library offers one provider; build instances from a configuration.
- A server limits logins from one address (Vaultwarden: ten, then one a minute; a refresh does not count). Its
  `429` answers `Unreachable`; a fresh instance per call logs in each time, so keep one instance.
- Run against: Vaultwarden 1.38.0 (Windows and Linux), every slot and both KDFs, an authenticator code as the second
  step, folders (one nested by name) and collections (one nested by name); it asks no new-device confirmation. Not run: Bitwarden's own server and its clouds (their hosts, client
  version checks, the new-device code), e-mail and YubiKey codes, RSA-OAEP-SHA-256 organisation keys.
