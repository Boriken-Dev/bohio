# batey

[![Version](https://img.shields.io/crates/v/batey.svg)](https://crates.io/crates/batey)
[![Rust version](https://img.shields.io/crates/msrv/batey.svg)](https://crates.io/crates/batey)
[![License: MPL-2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/Boriken-Dev/batey/blob/main/LICENSE)
[![Docs](https://img.shields.io/docsrs/batey)](https://docs.rs/batey)
[![CI](https://img.shields.io/github/actions/workflow/status/Boriken-Dev/batey/test.yml)](https://github.com/Boriken-Dev/batey/actions/workflows/test.yml)

**What a program needs to share a store with other programs and machines, whatever the store holds.** The application says what a row
is and what may be done with one. This crate says who may do it, when a person may be asked, and what has changed in a list. See the
[documentation](https://docs.rs/batey).

> **Status: alpha.** `0.0.0-alpha.0` is a pre-release: the API may change in any release before 1.0.

The app that was called Batey is Bohío's now: [Boriken-Dev/bohio](https://github.com/Boriken-Dev/bohio), under `app/`.

## Features

- **Acts and roles** (`acts`): the application names its acts and the roles over them. A list allows or denies them to a person or a
  group; a deny wins over an allow beside it, and what nobody named is not allowed.
- **Asking a person** (`rests`): one question at a time about somebody, and a longer rest after each no, so nobody is worn into a yes.
- **Announcing and finding** (`near`, a feature): a program says on the local network where it listens, and hears who else does (mDNS).
  What is heard is a place to try and proves nothing.
- **A place on this computer** (`place`, a feature): a named pipe or a socket that only this user can open, for the programs of one
  user to find each other: a place chosen, else one an environment variable names, as SSH agents do, else the usual one.
- **A list that changes** (`rows`): told once and then change by change, bounded in rows and bytes on both sides.

## Also here

- [`batey-net`](crates/batey-net): the way to the network a program lends its providers (requests, routes, the system's proxy and
  certificates). It needs nothing of `batey`, nor `batey` of it.

## Installation

Nothing is published yet:

```sh
cargo add batey --git https://github.com/Boriken-Dev/batey
```

| Feature | Default | What |
| --- | --- | --- |
| `near` | off | announcing on the local network and hearing who does, over `mdns-sd` |
| `place` | off | finding another program of this user on this computer, over `coqui-transport-pipe` |

## Quick start

Who may do what:

```rust
use batey::acts::{Acts, Entry, Person, Principal, list};

let acts = Acts::builder()
    .act("see")
    .act("borrow")
    .role("reader", ["see", "borrow"])
    .build()?;
let list = list()
    .entry(Entry::allow("group:town".parse::<Principal>()?, ["reader"]))
    .entry(Entry::deny("person:bob".parse::<Principal>()?, ["borrow"]));

let bob = Person { id: "bob".into(), groups: vec!["town".into()], ..Person::default() };
let allowed = acts.allowed(&list, &bob)?;
assert!(allowed.holds("see") && !allowed.holds("borrow"));
# Ok::<(), Box<dyn std::error::Error>>(())
```

When a person may be asked:

```rust
use batey::rests::{RestLimits, Resting, Rests};

let rests = Rests::new(RestLimits::default());
for _ in 0..3 {
    let question = rests.ask("eve").expect("may be asked about");
    question.answered(false);
}
// The third no brings a rest: until it is over nobody is asked about eve.
assert!(matches!(rests.ask("eve"), Err(Resting(Some(_)))));
assert!(rests.ask("ann").is_ok());
```

What there is to tell about a list:

```rust
use batey::rows::{Heard, ListLimits, Row, Told};

#[derive(Clone, PartialEq)]
struct Book {
    id: String,
    lent: bool,
}

impl Row for Book {
    fn id(&self) -> &str {
        &self.id
    }
    fn size(&self) -> usize {
        self.id.len() + 1
    }
}

let limits = ListLimits::default();
let (mut told, mut heard) = (Told::new(limits), Heard::new(limits));
for lent in [false, true, true] {
    let step = told.look([Book { id: "atlas".into(), lent }]);
    // The application sends each part in a message of its own, in this order.
    for left in &step.left {
        heard.left(&left.id);
    }
    for rows in step.changed {
        heard.changed(rows)?;
    }
    if let Some(untold) = step.complete {
        heard.complete(untold);
    }
}
assert!(heard.get("atlas").is_some_and(|book| book.lent));
assert!(told.look([Book { id: "atlas".into(), lent: true }]).is_empty());
# Ok::<(), batey::rows::TooMuch>(())
```

## API overview

| Module | Purpose |
| --- | --- |
| `acts` | the application's acts and roles, lists that allow and deny them, and what somebody may do with a row |
| `near` | announcing this program on the local network, and what is heard there (feature `near`) |
| `place` | where a program shares with the others of its user on this computer (feature `place`) |
| `rests` | whether a person may be asked about somebody now, and how long that one rests after a no |
| `rows` | what to tell of a list after each look at it, and what was heard of one |

## Development

```sh
cargo fmt --all --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-features
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features
```

### Releasing

Nothing is released yet: `publish = false` stays until a release is chosen.

## License

MPL-2.0; see [LICENSE](https://github.com/Boriken-Dev/batey/blob/main/LICENSE).
