//! The decision: which route serves a request.

use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::cmp::{Ordering, Reverse};
use core::fmt;

use crate::memory::Memory;
use crate::route::{Judge, Route, Standing};
use crate::strategy::Strategy;

/// The routes to choose from and how to order them.
#[derive(Debug)]
#[non_exhaustive]
pub struct Table<'a, R> {
    /// Its name: the key of what [`Memory`] remembers of it.
    pub name: &'a str,
    /// The routes, in their listed order.
    pub routes: &'a [R],
    /// The strategies, in order: each settles the ties the ones before it left. Empty is [`Strategy::Priority`].
    pub strategies: &'a [Strategy],
}

impl<R> Clone for Table<'_, R> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<R> Copy for Table<'_, R> {}

impl<'a, R> Table<'a, R> {
    /// The table `name` of `routes`, by priority.
    #[must_use]
    pub const fn new(name: &'a str, routes: &'a [R]) -> Self {
        Self {
            name,
            routes,
            strategies: &[],
        }
    }

    /// Sets the strategies.
    #[must_use]
    pub const fn strategies(mut self, strategies: &'a [Strategy]) -> Self {
        self.strategies = strategies;
        self
    }
}

/// Who asks: something that begins, or something that runs on a route already.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Ask<'a> {
    /// The time, in Unix seconds.
    pub now: i64,
    /// The route it runs on now.
    pub current: Option<&'a str>,
    /// Whether it stays on that route while the route can serve, whatever the strategies prefer by now. Default true.
    pub keep: bool,
}

impl<'a> Ask<'a> {
    /// Something that begins, at `now`.
    #[must_use]
    pub const fn new(now: i64) -> Self {
        Self {
            now,
            current: None,
            keep: true,
        }
    }

    /// Sets the route it runs on.
    #[must_use]
    pub const fn current(mut self, route: Option<&'a str>) -> Self {
        self.current = route;
        self
    }

    /// Sets whether it stays there while it can.
    #[must_use]
    pub const fn keep(mut self, keep: bool) -> Self {
        self.keep = keep;
        self
    }
}

/// How a route came to be chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Why {
    /// It is the first one.
    Start,
    /// It is the one it ran on.
    Kept,
    /// It is the strategies' choice again, though the one before could still serve.
    InTurn,
    /// The one before cannot serve now.
    Exhausted,
}

impl Why {
    /// `start`, `kept`, `in_turn`, `exhausted`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Kept => "kept",
            Self::InTurn => "in_turn",
            Self::Exhausted => "exhausted",
        }
    }
}

/// A route that was passed over.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Skipped<N> {
    /// Its name.
    pub id: String,
    /// Its position in the table.
    pub index: usize,
    /// Why.
    pub reason: N,
}

/// The route a request is given.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Chosen<N> {
    /// Its name.
    pub id: String,
    /// Its position in the table.
    pub index: usize,
    /// The position of the route it ran on, when that is in the table.
    pub from: Option<usize>,
    /// How it came to be chosen.
    pub why: Why,
    /// Whether it is in the group of the one before; true for something that begins.
    pub same_group: bool,
    /// Every route that cannot serve, in the listed order.
    pub skipped: Vec<Skipped<N>>,
}

impl<N> Chosen<N> {
    /// Whether it is another route than the one before; true for something that begins.
    #[must_use]
    pub fn moved(&self) -> bool {
        self.from != Some(self.index)
    }
}

/// No route can serve.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct NoneLeft<N> {
    /// The table.
    pub table: String,
    /// Why each route cannot, in the listed order; empty for a table with none.
    pub skipped: Vec<Skipped<N>>,
}

impl<N: fmt::Display> fmt::Display for NoneLeft<N> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(out, "no route of {} can serve", self.table)?;
        told(
            out,
            self.skipped.iter().map(|each| (&*each.id, &each.reason)),
        )
    }
}

impl<N: fmt::Debug + fmt::Display> core::error::Error for NoneLeft<N> {}

/// Writes `: a: reason; b: reason`.
pub(crate) fn told<'a, N: fmt::Display + 'a>(
    out: &mut fmt::Formatter<'_>,
    each: impl Iterator<Item = (&'a str, &'a N)>,
) -> fmt::Result {
    for (at, (id, reason)) in each.enumerate() {
        write!(out, "{} {id}: {reason}", if at == 0 { ":" } else { ";" })?;
    }
    Ok(())
}

/// Every route, those that can serve best first.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Ranking<N> {
    /// The positions of the routes that can serve, best first: the order [`decide`] takes its first from.
    pub order: Vec<usize>,
    /// Those that cannot, in the listed order.
    pub skipped: Vec<Skipped<N>>,
}

/// The route of `table` that serves what `ask` describes, among those `judge` says can. [`Memory`] is told that it was taken.
///
/// Something that runs on a route stays there while the route can serve, unless [`Ask::keep`] is false. Any other takes the first
/// in this order: the closest fit, then the group it is in, then the strategies.
///
/// # Errors
///
/// [`NoneLeft`] when none can serve.
pub fn decide<R: Route, J: Judge<R>>(
    table: &Table<'_, R>,
    memory: &mut Memory,
    judge: &J,
    ask: &Ask<'_>,
) -> Result<Chosen<J::Reason>, NoneLeft<J::Reason>> {
    decide_without(table, memory, judge, ask, &[])
}

/// [`decide`] among the routes whose positions are not in `without`; those are in no answer.
pub(crate) fn decide_without<R: Route, J: Judge<R>>(
    table: &Table<'_, R>,
    memory: &mut Memory,
    judge: &J,
    ask: &Ask<'_>,
    without: &[usize],
) -> Result<Chosen<J::Reason>, NoneLeft<J::Reason>> {
    let judged = Judged::of(table, judge, ask, without);
    let current = judged.current;
    let stays = current.is_some_and(|at| judged.standings[at].is_some());
    let (index, why) = match current {
        Some(at) if stays && ask.keep => (Some(at), Why::Kept),
        Some(_) if stays => (judged.order(table, memory).first().copied(), Why::InTurn),
        Some(_) => (judged.order(table, memory).first().copied(), Why::Exhausted),
        None => (judged.order(table, memory).first().copied(), Why::Start),
    };
    let Some(index) = index else {
        return Err(NoneLeft {
            table: table.name.to_string(),
            skipped: judged.skipped,
        });
    };
    let route = &table.routes[index];
    if why == Why::Kept {
        memory.touch(table.name, route.id(), ask.now);
    } else {
        memory.took(table.name, route.id(), ask.now);
    }
    Ok(Chosen {
        id: route.id().to_string(),
        index,
        from: current,
        why,
        same_group: current.is_none_or(|at| table.routes[at].group() == route.group()),
        skipped: judged.skipped,
    })
}

/// The whole order `ask` would take the routes in. For something that begins, the first is the one [`decide`] takes; that
/// something stays on its route is `decide`'s own rule and not in the order. Nothing is remembered.
#[must_use]
pub fn rank<R: Route, J: Judge<R>>(
    table: &Table<'_, R>,
    memory: &Memory,
    judge: &J,
    ask: &Ask<'_>,
) -> Ranking<J::Reason> {
    let judged = Judged::of(table, judge, ask, &[]);
    Ranking {
        order: judged.order(table, memory),
        skipped: judged.skipped,
    }
}

/// How each route stands, `None` for one that cannot serve or is left out.
struct Judged<N> {
    standings: Vec<Option<Standing>>,
    skipped: Vec<Skipped<N>>,
    current: Option<usize>,
}

impl<N> Judged<N> {
    fn of<R: Route, J: Judge<R, Reason = N>>(
        table: &Table<'_, R>,
        judge: &J,
        ask: &Ask<'_>,
        without: &[usize],
    ) -> Self {
        let mut skipped = Vec::new();
        let standings = table
            .routes
            .iter()
            .enumerate()
            .map(|(index, route)| {
                if without.contains(&index) {
                    return None;
                }
                judge
                    .judge(index, route)
                    .map_err(|reason| {
                        skipped.push(Skipped {
                            id: route.id().to_string(),
                            index,
                            reason,
                        });
                    })
                    .ok()
            })
            .collect();
        Self {
            standings,
            skipped,
            current: ask
                .current
                .and_then(|id| table.routes.iter().position(|each| each.id() == id)),
        }
    }

    /// The positions of the routes that can serve, best first.
    fn order<R: Route>(&self, table: &Table<'_, R>, memory: &Memory) -> Vec<usize> {
        let strategies = if table.strategies.is_empty() {
            &[Strategy::Priority]
        } else {
            table.strategies
        };
        let mut order: Vec<Entry> = self
            .standings
            .iter()
            .enumerate()
            .filter_map(|(at, standing)| {
                let standing = (*standing)?;
                let route = &table.routes[at];
                Some(Entry {
                    at,
                    standing,
                    priority: Reverse(route.priority()),
                    // Never used is less than any time.
                    last_used: standing
                        .last_used
                        .max(memory.last_used(table.name, route.id())),
                    turn: 0,
                    other_group: self
                        .current
                        .is_some_and(|current| table.routes[current].group() != route.group()),
                })
            })
            .collect();
        if strategies.contains(&Strategy::RoundRobin) {
            let next = next_turn(table, memory, self.current);
            let count = table.routes.len();
            for entry in &mut order {
                entry.turn = (entry.at + count - next) % count;
            }
        }
        order.sort_by(|a, b| {
            b.standing
                .closeness
                .cmp(&a.standing.closeness)
                .then(a.other_group.cmp(&b.other_group))
                .then_with(|| a.by(b, strategies))
        });
        order.into_iter().map(|entry| entry.at).collect()
    }
}

/// The position whose turn it is: after the last one taken, or that one again while its weight allows. Without a last one, after
/// `current`. The cursor may stand on a route that cannot serve now.
fn next_turn<R: Route>(table: &Table<'_, R>, memory: &Memory, current: Option<usize>) -> usize {
    let last = memory
        .last(table.name)
        .and_then(|id| table.routes.iter().position(|each| each.id() == id));
    match (last, current) {
        (Some(at), _) if memory.turns(table.name) < table.routes[at].weight() => at,
        (Some(at), _) | (None, Some(at)) => (at + 1) % table.routes.len(),
        (None, None) => 0,
    }
}

/// What the strategies compare of one route.
struct Entry {
    at: usize,
    standing: Standing,
    priority: Reverse<i32>,
    last_used: Option<i64>,
    /// How many turns away its own is.
    turn: usize,
    other_group: bool,
}

impl Entry {
    /// Each strategy settles the ties the ones before it left; what is still tied goes as the last one alone settles its ties.
    fn by(&self, other: &Self, strategies: &[Strategy]) -> Ordering {
        for strategy in strategies {
            let found = match strategy {
                Strategy::Priority => self.priority.cmp(&other.priority),
                Strategy::Headroom => self.standing.used.cmp(&other.standing.used),
                Strategy::RoundRobin => self.turn.cmp(&other.turn),
                Strategy::LeastRecent => self.last_used.cmp(&other.last_used),
            };
            if found.is_ne() {
                return found;
            }
        }
        let goes_on = match strategies.last() {
            Some(Strategy::Headroom) => (self.standing.active, self.last_used, self.priority)
                .cmp(&(other.standing.active, other.last_used, other.priority)),
            Some(Strategy::LeastRecent) => self.priority.cmp(&other.priority),
            _ => Ordering::Equal,
        };
        goes_on.then(self.at.cmp(&other.at))
    }
}
