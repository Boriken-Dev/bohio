# coqui-route

[![License: MPL-2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/Boriken-Dev/coqui-route/blob/main/LICENSE)
[![CI](https://img.shields.io/github/actions/workflow/status/Boriken-Dev/coqui-route/test.yml)](https://github.com/Boriken-Dev/coqui-route/actions/workflows/test.yml)

**Which of several routes to take.** A route is any one of several ways to the same end: a gateway to a network, an account with
a model, a server among equals. The crate decides; what a route is and when it can serve is yours to say. It does no I/O and has
no clock. See the [documentation](https://boriken-dev.github.io/coqui-route/).

> **Status: alpha.** `0.0.0-alpha.0` is a pre-release: the API may change in any release before 1.0.

## Features

- **Two traits make a kind of routing**: `Route` (a name, a group, a priority, a weight) and `Judge` (can it serve this request, why
  not, how closely does it fit, how much of it is used).
- **Strategies in a list**, each settling the ties of the ones before it: `priority`, `headroom` (the least used), `round_robin` (with
  weights) and `least_recent`.
- **Staying and moving**: what runs keeps its route while that can serve, and moves within its group first.
- **Failover**: `attempt` takes a route and goes on to the next when it does not work, or stops when the answer would be the same
  everywhere.
- **Every route passed over is told with its reason**, in your own type.
- No dependencies, no `unsafe` code, `no_std` with `alloc`.

## Installation

Not published yet: depend on it by git revision.

| Feature | Adds | Needed for | Default |
| --- | --- | --- | --- |
| `std` | the standard library | `SharedMemory` | on |

Rust 1.89 or later.

## Quick start

```rust
use coqui_route::{Ask, Memory, Plain, Standing, Strategy, Table, decide};

let routes = [
    Plain::new("fibre", true).priority(10),
    Plain::new("cable", true).priority(10),
    Plain::new("phone", true),
];
let table = Table::new("internet", &routes).strategies(&[Strategy::Priority, Strategy::RoundRobin]);
let is_up = |_: usize, route: &Plain<bool>| {
    if route.payload { Ok(Standing::new()) } else { Err("it is down") }
};
let mut memory = Memory::new();
let chosen = decide(&table, &mut memory, &is_up, &Ask::new(1_800_000_000))?;
assert_eq!(chosen.id, "fibre");
# Ok::<(), coqui_route::NoneLeft<&str>>(())
```

[`tests/network.rs`](tests/network.rs) routes to networks by longest prefix and metric; [`tests/models.rs`](tests/models.rs) routes
requests to accounts by model and what is left.

## Development

See [`CONTRIBUTING.md`](CONTRIBUTING.md). [`AGENTS.md`](AGENTS.md) is the whole public API on one page.

## Licence

MPL-2.0. See [`LICENSE`](LICENSE).
