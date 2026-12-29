# guacara-providers

[![Version](https://img.shields.io/badge/version-planned-lightgrey.svg)](https://github.com/Boriken-Dev/guacara/blob/main/CHANGELOG.md#unreleased)
[![Rust version](https://img.shields.io/badge/rust-1.89%2B-blue.svg)](https://github.com/Boriken-Dev/guacara/blob/main/Cargo.toml)
[![License: MPL-2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/Boriken-Dev/guacara/blob/main/LICENSE)
[![CI](https://img.shields.io/github/actions/workflow/status/Boriken-Dev/guacara/test.yml)](https://github.com/Boriken-Dev/guacara/actions/workflows/test.yml)

**The providers that ship built into Guácara's own programs, one feature each.** The library `guacara` names no provider;
this crate is the one list of those the command and the desktop app bring.

## Installation

```bash
cargo add guacara-providers --git https://github.com/Boriken-Dev/guacara --features file,system
```

| Feature | Adds | Its id | Default |
| --- | --- | --- | --- |
| `file` | items in a sealed file, opened by a password or a key | `file` | off |
| `system` | the system's own store (Credential Manager, Keychain, Secret Service) | `system` | off |
| `bitwarden` | a Bitwarden or Vaultwarden vault through the server's API; the host must offer `fetch` (`guacara/http`) | `bitwarden` | off |
| `remote` | another Guácara, of another machine or shared on this computer | `remote` | off |
| `memory` | items in memory, for demonstrations and tests | `guacara_secrets_memory` | off |

## Quick start

```rust,ignore
let guacara = guacara::Guacara::builder()
    .libraries(guacara_providers::all())
    .settings(settings)
    .build()?;
```

Nothing else is needed for a provider to be built in: add its crate here. One that is not here is loaded from a library
in a directory the configuration names (`libraries`), and no host treats it apart.

## API overview

| Item | Purpose |
| --- | --- |
| `all()` | each provider's library, in the order a person is offered them |
| `Linked` | a library's name in a report, and the function that says what providers it has |

## Development

```bash
cargo test -p guacara-providers --all-features
```

One test reads the sources of the contract, the library, the command, the app and the browser's extension, and fails
when one of them names a provider.

### Releasing

Nothing is published yet.

## License

[MPL-2.0](https://github.com/Boriken-Dev/guacara/blob/main/LICENSE).
