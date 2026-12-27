# guacara-api

[![Version](https://img.shields.io/badge/version-planned-lightgrey.svg)](https://github.com/Boriken-Dev/guacara/blob/main/CHANGELOG.md#unreleased)
[![Rust version](https://img.shields.io/badge/rust-1.89%2B-blue.svg)](https://github.com/Boriken-Dev/guacara/blob/main/Cargo.toml)
[![License: MPL-2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/Boriken-Dev/guacara/blob/main/LICENSE)
[![CI](https://img.shields.io/github/actions/workflow/status/Boriken-Dev/guacara/test.yml)](https://github.com/Boriken-Dev/guacara/actions/workflows/test.yml)

The kinds and models of Guácara: what a provider of secrets implements and what a host calls. **It keeps no secret
and every answer that is not a fault is data**: a missing item, a locked store and a request somebody else must
approve are an `Outcome`, so a caller with nobody at the screen can go on instead of waiting, and no answer
defaults how it ended: one without its `outcome` is refused. No model prints a value: `Debug` shows names, states
and revisions.

## Features

- **`SecretProvider`**: the Guatiao kind `guacara_secrets`. One instance is one store or vault; it describes itself,
  says whether it is locked, unlocks and locks (a wrong secret is `Refused`, not a fault), lists items, looks at one,
  reads fields of one item, writes with a revision to compare against, removes, and runs the actions an item
  offers (check out with a lease, check in, request) or the provider itself does.
- **`Host`**: the object kind `guacara_host`, lent to every call, through which a provider runs a program or makes an
  HTTP exchange (`fetch`).
- **Models**: plain data the same in every language. Every value is a `Secret<String>`, which prints as nothing and
  is wiped when dropped; a slot that carries one answers a `Value` built in wiped memory, and `Answer` converts.
- **`Reference`**: the text `secret:<instance>/<item>#<field>` a configuration keeps in a secret's place. It holds
  no secret.
- **`testing`**: `NoHost`, `NoisyHost` and the contract every provider passes.

## Installation

```bash
cargo add guacara-api --git https://github.com/Boriken-Dev/guacara
```

| Feature | Adds | Needed for | Default |
| --- | --- | --- | --- |
| `testing` | `testing::NoHost`, `NoisyHost`, `Setup` and `suite`, the contract every provider passes | testing a provider or a host | off |

The crate is `no_std` with `alloc`, forbids `unsafe`, and depends on `guatiao` and `percent-encoding`.

## Quick start

A reference names a secret without holding it:

```rust
use guacara_api::Reference;

# fn main() -> Result<(), guacara_api::ReferenceError> {
let reference: Reference = "secret:work/github#token".parse()?;
assert_eq!(reference.instance(), "work");
assert_eq!(reference.item(), "github");
assert_eq!(reference.field(), Some("token"));
assert_eq!(reference.to_string(), "secret:work/github#token");
# Ok(())
# }
```

An answer is a model written as a `Value` in wiped memory, and read back:

```rust
use guacara_api::{Answer, Field, Outcome, Read};

# fn main() -> Result<(), guacara_api::guatiao::library::ProviderError> {
let answer = Read::of(vec![Field::new("password", "correct horse")]).to_answer()?;
let read = Read::from_answer(&answer)?;
assert_eq!(read.outcome, Outcome::Done);
assert_eq!(read.fields[0].value.expose(), "correct horse");
assert_eq!(format!("{:?}", read.fields[0]).contains("correct horse"), false);
# Ok(())
# }
```

## API overview

| Module | Purpose |
| --- | --- |
| `kinds` | `SecretProvider` and `Host`, the two kinds |
| `model` | what crosses them: requests, answers, items, lock state, `Outcome` |
| `answer` | `Answer`: a model to and from the `Value` a sensitive slot answers |
| `reference` | `Reference`, the text form of where a secret is |
| `error` | the faults a provider answers: unsupported, bad value, internal |
| `kept` | one item as a provider that is the store keeps it, and the rules of its reads, writes and listings |
| `testing` | (feature `testing`) `NoHost`, `NoisyHost` and the contract suite |

## Development

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --all-features
```

The kinds' tables and the models' required keys are pinned in `tests/contract.rs`. `include/guacara.kinds.json` is
the description other languages generate their kinds from, and `include/guacara.schemas.json` holds each model's
schema by name, for script SDKs. A change to a kind or a model changes them: regenerate both with
`GUACARA_WRITE_KINDS=1 cargo test -p guacara-api --features testing --test contract`.

Generation 0 is frozen: a kind grows only by appending slots with a default body and `#[guatiao(since = N)]`, and a
model only by adding fields that default. Each later generation's hash is pinned beside the floor hash: the host
kind's generation 1 adds `fetch`, an HTTP exchange made by the host.

### Releasing

Nothing is published yet.

## License

[MPL-2.0](https://github.com/Boriken-Dev/guacara/blob/main/LICENSE).
