# `coqui-route` — API header

Header-file-style reference for the `coqui-route` crate: every public item with its signature, contract and gotchas, so the crate can
be used without reading its source. It ships inside the package and is self-contained. Development documentation lives with the source
at <https://github.com/Boriken-Dev/coqui-route>.

| Feature | Adds | Needed for | Default |
| --- | --- | --- | --- |
| `std` | the standard library | `SharedMemory` | on |

MSRV Rust 1.89. No dependencies. `#![no_std]` with `alloc`, no `unsafe` code (`#![forbid(unsafe_code)]`), no I/O, no clock (every `now` is
Unix seconds, passed in), no process-wide state. Everything is at the crate root. Version `0.0.0-alpha.0`, not published; the API may
change in any release before 1.0.

## Routes and what is known of them

```rust
pub trait Route { fn id(&self) -> &str; fn group(&self) -> &str { "" } fn priority(&self) -> i32 { 0 } fn weight(&self) -> u32 { 1 } }   // also for &R
#[non_exhaustive] pub struct Plain<T = ()> { pub id: String, pub group: String, pub priority: i32, pub weight: u32, pub payload: T }     // Plain::new(id, payload); .group .priority .weight
pub trait Judge<R> { type Reason; fn judge(&self, at: usize, route: &R) -> Result<Standing, Self::Reason>; }                              // also for Fn(usize, &R) -> Result<Standing, N>
#[non_exhaustive] pub struct Standing { pub closeness: u32, pub used: u16 /*thousandths*/, pub active: u32, pub last_used: Option<i64> }  // Copy, Default; new() and setters of the same names
```

- `id` is unique in a table and the key of what `Memory` remembers. A higher `priority` goes first; a metric is its negative. A `weight` of 0 counts as 1.
- `Judge` answers `Err(reason)` for a route that cannot serve this request now. It is asked once for each route and decision.
- `closeness` goes before every strategy (the prefix length of a network; 1 for an exact name beside 0 for a pattern).

## Deciding

```rust
#[non_exhaustive] pub struct Table<'a, R> { pub name: &'a str, pub routes: &'a [R], pub strategies: &'a [Strategy] }   // Copy; Table::new(name, routes).strategies(&[..]); empty is priority
#[non_exhaustive] pub struct Ask<'a> { pub now: i64, pub current: Option<&'a str>, pub keep: bool /*true*/ }           // Copy; Ask::new(now).current(Option<&str>).keep(bool)
pub fn decide<R: Route, J: Judge<R>>(table: &Table<'_, R>, memory: &mut Memory, judge: &J, ask: &Ask<'_>) -> Result<Chosen<J::Reason>, NoneLeft<J::Reason>>;
pub fn rank<R: Route, J: Judge<R>>(table: &Table<'_, R>, memory: &Memory, judge: &J, ask: &Ask<'_>) -> Ranking<J::Reason>;    // the whole order; remembers nothing
#[non_exhaustive] pub struct Chosen<N> { pub id: String, pub index: usize, pub from: Option<usize>, pub why: Why, pub same_group: bool, pub skipped: Vec<Skipped<N>> }   // moved() -> bool
#[non_exhaustive] pub enum Why { Start, Kept, InTurn, Exhausted }                                                       // name(): "start" "kept" "in_turn" "exhausted"
#[non_exhaustive] pub struct Skipped<N> { pub id: String, pub index: usize, pub reason: N }
#[non_exhaustive] pub struct NoneLeft<N> { pub table: String, pub skipped: Vec<Skipped<N>> }                            // Display and Error when N is Display
#[non_exhaustive] pub struct Ranking<N> { pub order: Vec<usize>, pub skipped: Vec<Skipped<N>> }
```

The order: what runs on a route (`current`) stays there while the route can serve, unless `keep` is false (`rank` leaves this rule out); else the closest
fit, then the current route's group, then the strategies, then the listed order. A `current` that is not in the table counts as something that begins.

## Taking one, and the next

```rust
pub fn attempt<R: Route, J: Judge<R>, T, E>(table: &Table<'_, R>, memory: &dyn Keeper, judge: &J, ask: &Ask<'_>,
    take: impl FnMut(&R) -> Result<T, Failed<E>>) -> Attempted<T, J::Reason, E>;
pub type Attempted<T, N, E> = Result<Served<T, N, E>, Unserved<N, E>>;
#[non_exhaustive] pub enum Failed<E> { Next(E) /*this route's fault*/, Stop(E) /*the same everywhere, or not to be done twice*/ }
#[non_exhaustive] pub struct Served<T, N, E> { pub value: T, pub chosen: Chosen<N>, pub tried: Vec<Tried<E>> }
#[non_exhaustive] pub struct Unserved<N, E> { pub table: String, pub tried: Vec<Tried<E>>, pub stopped: bool, pub skipped: Vec<Skipped<N>> }   // Display and Error when N and E are Display
#[non_exhaustive] pub struct Tried<E> { pub id: String, pub index: usize, pub error: E }
```

Each route is taken at most once, and `judge` is asked again before each. The memory is lent for each decision and never while `take` runs. A route
is remembered as taken before `take` is called, whether or not it serves.

## Strategies

```rust
#[non_exhaustive] pub enum Strategy { Priority /*default*/, Headroom, RoundRobin, LeastRecent }   // name() / Display / FromStr: "priority" "headroom" "round_robin" "least_recent"
pub struct Strategies(..);      // a list as a configuration writes it: from_names(names), FromStr ("priority,headroom"; blank is empty), as_slice(), into_vec(), From<Strategy>, FromIterator, IntoIterator; Display writes the comma form
#[non_exhaustive] pub struct UnknownStrategy { pub word: String }
pub fn check(strategies: &[Strategy]) -> Result<(), ListIssue>;   #[non_exhaustive] pub enum ListIssue { NamedTwice(Strategy), RoundRobinNotLast }
```

`headroom` is the lowest `used`; when it is the last of the list its ties go to the fewest `active`, the least recently used, the highest priority.
`least_recent` is the oldest last use, none first; as the last its ties go to the highest priority. `round_robin` is the route after the last one taken, one of weight
`n` being taken `n` times in a row; its cursor may stand on a route that cannot serve now, and with no cursor it begins after `current`.
`decide` does not call `check`: a `round_robin` before another strategy leaves that one nothing to settle.

## What is remembered

```rust
pub struct Memory;   // Default, Clone, Eq; last(table) -> Option<&str>, turns(table) -> u32, last_used(table, route) -> Option<i64>, took(table, route, at), touch(..) /*no turn*/, forget(table), export() -> Vec<Remembered>, restore(iter)
#[non_exhaustive] pub struct Remembered { pub pool: String /*the table*/, pub last: Option<String>, pub turns: u32, pub used: Vec<(String, i64)> }   // Remembered::new(table)
pub trait Keeper { fn keep(&self, with: &mut dyn FnMut(&mut Memory)); }   // implemented for RefCell<Memory> and, with `std`, SharedMemory (a mutex; also with(|memory| ..))
```

A `Remembered` with a `last` and `turns` 0 counts as one turn. It grows with every route name a table has had; `forget` a table that is gone.
