//! Taking a route, and the next when it does not work.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use crate::decide::{Ask, Chosen, Skipped, Table, decide_without, told};
use crate::memory::Keeper;
use crate::route::{Judge, Route};

/// Why a route that was taken did not serve, and what that means for the others.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Failed<E> {
    /// It is this route's fault (it is away, it is full): the next one is tried.
    Next(E),
    /// Every route leads to the same answer (the request is refused at the far end), or something was already done that must not
    /// be done twice: none is tried after it.
    Stop(E),
}

/// A route that was taken and did not serve.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Tried<E> {
    /// Its name.
    pub id: String,
    /// Its position in the table.
    pub index: usize,
    /// What went wrong.
    pub error: E,
}

/// What a route gave.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Served<T, N, E> {
    /// What it gave.
    pub value: T,
    /// The route.
    pub chosen: Chosen<N>,
    /// Those that were tried before it, in order.
    pub tried: Vec<Tried<E>>,
}

/// No route served.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Unserved<N, E> {
    /// The table.
    pub table: String,
    /// Those that were tried, in order.
    pub tried: Vec<Tried<E>>,
    /// Whether the last of them ended the search ([`Failed::Stop`]).
    pub stopped: bool,
    /// Those that could not serve, in the listed order.
    pub skipped: Vec<Skipped<N>>,
}

impl<N: fmt::Display, E: fmt::Display> fmt::Display for Unserved<N, E> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(out, "no route of {} served", self.table)?;
        told(out, self.tried.iter().map(|each| (&*each.id, &each.error)))?;
        if !self.skipped.is_empty() {
            out.write_str("; not tried")?;
            told(
                out,
                self.skipped.iter().map(|each| (&*each.id, &each.reason)),
            )?;
        }
        Ok(())
    }
}

impl<N, E> core::error::Error for Unserved<N, E>
where
    N: fmt::Debug + fmt::Display,
    E: fmt::Debug + fmt::Display,
{
}

/// What [`attempt`] answers: `N` is why a route cannot serve, `E` why one that was taken did not.
pub type Attempted<T, N, E> = Result<Served<T, N, E>, Unserved<N, E>>;

/// Decides as [`decide`](crate::decide) does and calls `take` with the route, and with the next one when that answers
/// [`Failed::Next`], each at most once. `judge` is asked again before each. The memory is lent for each decision and never while
/// `take` runs, so callers side by side are spread over equals. A route that did not serve gives its turn back: the equals behind
/// a route that is always tried first and always fails still take turns.
///
/// # Errors
///
/// [`Unserved`] when no route is left, or one answered [`Failed::Stop`].
pub fn attempt<R: Route, J: Judge<R>, T, E>(
    table: &Table<'_, R>,
    memory: &dyn Keeper,
    judge: &J,
    ask: &Ask<'_>,
    mut take: impl FnMut(&R) -> Result<T, Failed<E>>,
) -> Attempted<T, J::Reason, E> {
    let mut tried: Vec<Tried<E>> = Vec::new();
    let mut without: Vec<usize> = Vec::new();
    loop {
        let mut decided = None;
        let mut before = (None, 0);
        memory.keep(&mut |memory| {
            before = memory.turn(table.name);
            decided = Some(decide_without(table, memory, judge, ask, &without));
        });
        let unserved = |tried, stopped, skipped| Unserved {
            table: table.name.into(),
            tried,
            stopped,
            skipped,
        };
        let chosen = match decided {
            Some(Ok(chosen)) => chosen,
            Some(Err(none)) => return Err(unserved(tried, false, none.skipped)),
            // A keeper that lent no memory decided nothing.
            None => return Err(unserved(tried, false, Vec::new())),
        };
        let index = chosen.index;
        let (error, stops) = match take(&table.routes[index]) {
            Ok(value) => {
                return Ok(Served {
                    value,
                    chosen,
                    tried,
                });
            }
            Err(Failed::Next(error)) => (error, false),
            Err(Failed::Stop(error)) => (error, true),
        };
        memory.keep(&mut |memory| {
            memory.give_back(table.name, &chosen.id, core::mem::take(&mut before));
        });
        without.push(index);
        tried.push(Tried {
            id: chosen.id,
            index,
            error,
        });
        if stops {
            return Err(unserved(tried, true, chosen.skipped));
        }
    }
}
