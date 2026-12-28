//! Which of several routes to take. A route is any one of several ways to the same end: a gateway to a network, an account with a
//! model, a server among equals.
//!
//! - [`Route`] is what a decision reads of one: its name, group, priority and weight. [`Plain`] is one ready to use.
//! - [`Judge`] says of each whether it can serve the request at hand, why not in the caller's own terms, and how it stands
//!   ([`Standing`]: how closely it fits, how much of it is used, what runs on it). Each kind of routing has its rules there.
//! - [`Strategy`] orders those that can: `priority`, `headroom`, `round_robin`, `least_recent`, in a list where each settles the
//!   ties of the ones before it.
//! - [`decide`] answers the one to take, [`rank`] all of them in order, and [`attempt`] takes one and goes on to the next when it
//!   does not work.
//! - [`Memory`] is what is remembered between two decisions.
//!
//! It does no I/O and has no clock: every time is an argument, in Unix seconds.
//!
//! ```
//! use coqui_route::{Ask, Memory, Plain, Standing, Strategy, Table, decide};
//!
//! let routes = [
//!     Plain::new("fibre", true).priority(10),
//!     Plain::new("cable", true).priority(10),
//!     Plain::new("phone", true),
//! ];
//! let table = Table::new("internet", &routes)
//!     .strategies(&[Strategy::Priority, Strategy::RoundRobin]);
//! let is_up = |_: usize, route: &Plain<bool>| {
//!     if route.payload { Ok(Standing::new()) } else { Err("it is down") }
//! };
//! let mut memory = Memory::new();
//! let mut next = || decide(&table, &mut memory, &is_up, &Ask::new(1_800_000_000));
//! assert_eq!(next()?.id, "fibre");
//! assert_eq!(next()?.id, "cable");
//! assert_eq!(next()?.id, "fibre");
//! # Ok::<(), coqui_route::NoneLeft<&str>>(())
//! ```

#![forbid(unsafe_code)]
#![no_std]
#![cfg_attr(docsrs, feature(doc_cfg))]

extern crate alloc;
#[cfg(feature = "std")]
extern crate std;

mod attempt;
mod decide;
mod memory;
mod route;
mod strategy;

pub use attempt::{Attempted, Failed, Served, Tried, Unserved, attempt};
pub use decide::{Ask, Chosen, NoneLeft, Ranking, Skipped, Table, Why, decide, rank};
#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
pub use memory::SharedMemory;
pub use memory::{Keeper, Memory, Remembered};
pub use route::{Judge, Plain, Route, Standing};
pub use strategy::{ListIssue, Strategies, Strategy, UnknownStrategy, check};
