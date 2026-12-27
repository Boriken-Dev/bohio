# `guacara-providers` — API header

Header-file-style reference for the `guacara-providers` crate. It ships inside the package and is self-contained.
Development documentation lives with the source at <https://github.com/Boriken-Dev/guacara>.

| Feature | Adds the provider | Default |
| --- | --- | --- |
| `file` | `file` | off |
| `system` | `system` | off |
| `bitwarden` | `bitwarden` (needs a host that offers `fetch`) | off |
| `remote` | `remote` | off |
| `memory` | `guacara_secrets_memory` | off |

```rust
pub type Linked = (&'static str, fn(guatiao::library::Host) -> Option<guatiao::library::kind::LibraryParts>);
pub fn all() -> Vec<Linked>;   // for guacara::Builder::libraries
```

- The order is the order a person is offered them: `Guacara::providers` keeps it, and what is loaded from files follows.
- With no feature `all` is empty. The crate depends on `guacara-api` and the providers, never on `guacara`.
- To build a provider in, add it to `Cargo.toml` and `all`. Nothing else in the workspace may name it
  (`tests/names.rs`): what a host must know of a provider, the provider says (`SettingUse`, `ProviderInfo`).
