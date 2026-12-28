//! What is remembered between decisions: the route each table took last, how often in a row, and when each was last used. A plain
//! value the caller owns; with the `std` feature, [`SharedMemory`] holds one behind a mutex for a process.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;

/// What one table remembers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Pooled {
    last: Option<String>,
    /// How often in a row `last` was taken.
    turns: u32,
    used: BTreeMap<String, i64>,
}

/// One table's memory, as [`Memory::export`] hands it over and [`Memory::restore`] takes it back, so a program can keep it over a
/// restart.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Remembered {
    /// The table.
    pub pool: String,
    /// The route that was taken last, for round-robin.
    pub last: Option<String>,
    /// How often in a row it did, for a route's weight. With a `last`, 0 counts as 1.
    pub turns: u32,
    /// Each route's last use, in Unix seconds.
    pub used: Vec<(String, i64)>,
}

impl Remembered {
    /// A table's memory with nothing in it.
    #[must_use]
    pub fn new(table: impl Into<String>) -> Self {
        Self {
            pool: table.into(),
            ..Self::default()
        }
    }
}

/// The round-robin cursor and each route's last use, per table.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Memory {
    pools: BTreeMap<String, Pooled>,
}

impl Memory {
    /// An empty memory.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The route that was taken last of `table`.
    #[must_use]
    pub fn last(&self, table: &str) -> Option<&str> {
        self.pools.get(table)?.last.as_deref()
    }

    /// How often in a row it did.
    #[must_use]
    pub fn turns(&self, table: &str) -> u32 {
        self.pools.get(table).map_or(0, |held| held.turns)
    }

    /// When `route` of `table` was last used, in Unix seconds.
    #[must_use]
    pub fn last_used(&self, table: &str, route: &str) -> Option<i64> {
        self.pools.get(table)?.used.get(route).copied()
    }

    /// Notes that `route` of `table` was taken at `at`.
    pub fn took(&mut self, table: &str, route: &str, at: i64) {
        let held = self.pools.entry(table.into()).or_default();
        held.turns = if held.last.as_deref() == Some(route) {
            held.turns.saturating_add(1)
        } else {
            1
        };
        held.last = Some(route.into());
        held.used.insert(route.into(), at);
    }

    /// Whose turn it was last in `table`, and how often in a row.
    pub(crate) fn turn(&self, table: &str) -> (Option<String>, u32) {
        self.pools
            .get(table)
            .map_or((None, 0), |held| (held.last.clone(), held.turns))
    }

    /// Gives back the turn that `route` took when `before` was the turn, unless another was taken since. Its last use stays.
    pub(crate) fn give_back(&mut self, table: &str, route: &str, before: (Option<String>, u32)) {
        let Some(held) = self.pools.get_mut(table) else {
            return;
        };
        let taken = if before.0.as_deref() == Some(route) {
            before.1.saturating_add(1)
        } else {
            1
        };
        if held.last.as_deref() == Some(route) && held.turns == taken {
            (held.last, held.turns) = before;
        }
    }

    /// Notes that `route` of `table` was used again at `at`, which leaves the round-robin cursor where it is.
    pub fn touch(&mut self, table: &str, route: &str, at: i64) {
        self.pools
            .entry(table.into())
            .or_default()
            .used
            .insert(route.into(), at);
    }

    /// Forgets `table`, as when it is removed from the configuration.
    pub fn forget(&mut self, table: &str) {
        self.pools.remove(table);
    }

    /// Everything remembered, to keep.
    #[must_use]
    pub fn export(&self) -> Vec<Remembered> {
        self.pools
            .iter()
            .map(|(pool, held)| Remembered {
                pool: pool.clone(),
                last: held.last.clone(),
                turns: held.turns,
                used: held.used.iter().map(|(k, v)| (k.clone(), *v)).collect(),
            })
            .collect()
    }

    /// A memory made of what [`export`](Self::export) gave.
    #[must_use]
    pub fn restore(items: impl IntoIterator<Item = Remembered>) -> Self {
        let pools = items
            .into_iter()
            .map(|item| {
                (
                    item.pool,
                    Pooled {
                        turns: item.last.as_ref().map_or(0, |_| item.turns.max(1)),
                        last: item.last,
                        used: item.used.into_iter().collect(),
                    },
                )
            })
            .collect();
        Self { pools }
    }
}

/// Something that lends a [`Memory`] for the length of one closure, so a decision holds it only while it runs and never while a
/// route is tried.
pub trait Keeper {
    /// Runs `with` on the memory.
    fn keep(&self, with: &mut dyn FnMut(&mut Memory));
}

impl Keeper for RefCell<Memory> {
    fn keep(&self, with: &mut dyn FnMut(&mut Memory)) {
        with(&mut self.borrow_mut());
    }
}

/// One [`Memory`] behind a mutex, shared by every table of a process.
#[cfg(feature = "std")]
#[derive(Debug, Default)]
pub struct SharedMemory(std::sync::Mutex<Memory>);

#[cfg(feature = "std")]
impl SharedMemory {
    /// An empty shared memory.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Runs `with` on the memory.
    pub fn with<R>(&self, with: impl FnOnce(&mut Memory) -> R) -> R {
        with(
            &mut self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    }
}

#[cfg(feature = "std")]
impl Keeper for SharedMemory {
    fn keep(&self, with: &mut dyn FnMut(&mut Memory)) {
        with(
            &mut self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
    }
}
