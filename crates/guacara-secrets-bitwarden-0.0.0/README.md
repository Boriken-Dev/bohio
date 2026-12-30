# guacara-secrets-bitwarden

[![Version](https://img.shields.io/badge/version-planned-lightgrey.svg)](https://github.com/Boriken-Dev/guacara/blob/main/CHANGELOG.md#unreleased)
[![Rust version](https://img.shields.io/badge/rust-1.89%2B-blue.svg)](https://github.com/Boriken-Dev/guacara/blob/main/Cargo.toml)
[![License: MPL-2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/Boriken-Dev/guacara/blob/main/LICENSE)
[![CI](https://img.shields.io/github/actions/workflow/status/Boriken-Dev/guacara/test.yml)](https://github.com/Boriken-Dev/guacara/actions/workflows/test.yml)

A Guácara provider over **a Bitwarden or Vaultwarden vault**. It speaks the server's API itself, through the host's
network, and decrypts the vault on this host: no Bitwarden program is needed. Keys live in memory only.

## Features

- Lists, looks at and reads items. An item's id is Bitwarden's own id. Fields: `username`, `password` (the main
  field), `totp` (the current code, with the seconds it lasts), `totp_seed`, `uri`, `notes` and every custom field by
  its name. A note with no password reads its `notes` as the main field.
- `list` takes a `query` (loose over id, title, user name and hosts) and a `host` (equal to one host of the item's addresses,
  without regard to case); the hosts come from the item's URIs.
- Logs in with the master password (two-step login by authenticator app, YubiKey OTP or e-mail code, and the
  server's new-device check, answered through `unlock`) or with a personal API key. Either way the master password
  unlocks: it derives the key that opens the vault (PBKDF2-SHA256 or Argon2id, as the account says).
- SSH keys: the public half is said in a listing, the private one read only by name, so Guácara's SSH agent can sign with
  them.
- Personal items, organisations' items (through the account's RSA key) and items with a key of their own.
- Every exchange goes through the `Host` the caller passes (`fetch`): the host applies its proxy and certificates.
  `https` only, unless `allow_http` is set.
- Only what a call needs is decrypted: a listing decrypts titles, addresses and field names; a value is decrypted
  only when a read names it. Every value is authenticated (its HMAC, compared in constant time) before it is
  decrypted.
- What the server says is never quoted in an answer, a `why` or an error.

## Installation

```bash
cargo add guacara-secrets-bitwarden --git https://github.com/Boriken-Dev/guacara
```

The `guacara` command and the desktop app have it built in (`guacara-providers`, feature `bitwarden`). A host of your
own turns on `guacara`'s `http` for the network. A host that loads providers from files loads the plugin crate `guacara-secrets-bitwarden-plugin`.
Either way the provider's id is `bitwarden`, and the host must offer `fetch`: one that does not makes every call
`unavailable`, saying the host offers no network.

## Quick start

```toml
[instances.vault]
provider = "bitwarden"
[instances.vault.settings]
server = "https://vault.example"            # absent: Bitwarden's US cloud
email = "me@example.com"
device_id = "3f0c2a5e-8d1b-4c7e-9a62-5b0e7d41c9aa"
client_id = "user.0000..."                  # optional: logs in without two-step login
```

```bash
guacara unlock vault
guacara get --show secret:vault/6b1e4f2a-...#password
```

## Configuration

| field | default | what |
| --- | --- | --- |
| `server` | `https://vault.bitwarden.com` | the vault's address; `https://vault.bitwarden.eu` for the EU cloud, or a self-hosted server's or a Vaultwarden's |
| `identity_url`, `api_url` | from `server` | the identity service and the API, for a server that keeps them apart; `<server>/identity` and `<server>/api` when absent (Bitwarden's clouds have their own built in) |
| `allow_http` | `false` | accept `http` addresses: the vault stays encrypted, but the API key, the proof of the master password and the access token cross the network in the clear |
| `email` | none | the account's e-mail address; needed: the master key is salted with it |
| `password` | none | the master password the instance unlocks with when first needed, a secret |
| `client_id`, `client_secret` | none | a personal API key, to log in without two-step login; set together; the master password still unlocks |
| `device_id` | made per instance | the UUID the instance gives the server as its device; not a secret. The command and the app keep one for you (`guacara.installation`); a program that uses the library does with `Builder::installation`. Without either each instance is a new device to the server, which may ask to confirm it by e-mail |
| `timeout_secs` | `60` | how long one exchange with the server may take |
| `ttl_secs` | none | how long the encrypted vault is kept in memory before it is fetched again, and how long a host may keep what it read (`ask_again_in`); a code's own end wins when sooner. Absent: the vault is fetched for every call |

An unknown key is refused.

## Behaviour worth knowing

- **Login and unlock.** The first unlock logs in (an API key when one is set, else the master password) and keeps the
  access and refresh tokens in memory; an access token that ended is renewed with the refresh token, then by a new
  login. `lock` forgets the keys and the kept vault and keeps the vault locked for this instance until a caller
  unlocks it; the login is kept, so the next unlock asks only for the master password, checked on this host.
- **Two-step login.** An `unlock` that needs a code answers `needs_input` with a form (`code`) and a token; the next
  `unlock` carries the token and the code. A configured password with two-step login and no API key answers `locked`
  until a caller gives the code. Duo and WebAuthn cannot be answered: log in with an API key.
- **Reads see the vault as the server has it**, or as it was when last fetched within `ttl_secs`.
- **No write.** `can_write` is false: `write` and `remove` are unsupported. Items are made in a Bitwarden client.
- **Ids.** A name is not an id: a read of anything but a Bitwarden id (8-4-4-4-12 hexadecimal digits) is `missing`
  and the server is not asked.
- **Listing.** Ordered by id, a page of 100 by default and 1000 at most. Items in the trash are left out.
- **Servers.** Run against Vaultwarden 1.38.0. Bitwarden's own server (self-hosted or its clouds) follows the same
  API and has not been run against yet. A server limits logins from one address (Vaultwarden allows ten, then one a
  minute); its refusal answers `unreachable`.
- **Not done.** Writing, attachments, Sends, passkeys, and the fields of cards and identities (they list; only
  their notes and custom fields read). An account whose key predates EncString type 2 is refused: opening it once
  in a Bitwarden client brings it up to date.

## API overview

| Item | Purpose |
| --- | --- |
| `Bitwarden` | the provider, `SecretProvider` and a Guatiao provider with the id `bitwarden` |
| `BitwardenSettings` | its settings |

## Development

```bash
cargo test -p guacara-secrets-bitwarden
```

The contract suite and the behaviour tests run against a stand-in server behind a test host's `fetch`, whose vault
is encrypted in the test with the same primitives; no network is used. The cryptography is checked against published
vectors (RFC 7914 PBKDF2-SHA256, RFC 9106 Argon2id, RFC 5869 HKDF, RFC 4231 HMAC, NIST SP 800-38A
AES, RFC 4226 and RFC 6238 one-time codes). A test against a real server, through the `guacara` library's default
host, is ignored unless asked for: see `tests/live.rs`. Given a server that takes sign-ups (a Vaultwarden container
will do), it registers throwaway accounts, makes their items, an organisation and two-step login itself, runs every
slot against them and deletes them.

### Releasing

Nothing is published yet.

## License

[MPL-2.0](https://github.com/Boriken-Dev/guacara/blob/main/LICENSE).
