//! The strategies, and a list of them as a configuration writes it.

use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;
use core::str::FromStr;

/// How the routes that can serve are ordered.
///
/// Routes that compare equal on every key of a strategy are taken in the listed order, under every strategy.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Strategy {
    /// Highest priority first; equal priorities in the listed order, so with no priorities it is the listed order.
    #[default]
    Priority,
    /// Least used first ([`Standing::used`](crate::Standing::used)), then fewest active, then least recently used, then priority,
    /// then the listed order.
    Headroom,
    /// The route after the last one taken, in the listed order. One of a [`weight`](crate::Route::weight) of 3 is taken three
    /// times in a row before the next has its turn.
    RoundRobin,
    /// The route used longest ago first: one never used, then the oldest last use (the later of
    /// [`Standing::last_used`](crate::Standing::last_used) and what [`Memory`](crate::Memory) recorded), then priority, then the
    /// listed order. It keeps no cursor, so a route that was out for a while and is back goes first.
    LeastRecent,
}

impl Strategy {
    /// The spelling a configuration uses: `priority`, `headroom`, `round_robin`, `least_recent`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Priority => "priority",
            Self::Headroom => "headroom",
            Self::RoundRobin => "round_robin",
            Self::LeastRecent => "least_recent",
        }
    }
}

impl fmt::Display for Strategy {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(self.name())
    }
}

/// A word that is no strategy.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct UnknownStrategy {
    /// The word that was read.
    pub word: String,
}

impl fmt::Display for UnknownStrategy {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            out,
            "{:?} is not a strategy; the strategies are priority, headroom, round_robin and least_recent",
            self.word
        )
    }
}

impl core::error::Error for UnknownStrategy {}

impl FromStr for Strategy {
    type Err = UnknownStrategy;

    fn from_str(text: &str) -> Result<Self, UnknownStrategy> {
        match text {
            "priority" => Ok(Self::Priority),
            "headroom" => Ok(Self::Headroom),
            "round_robin" => Ok(Self::RoundRobin),
            "least_recent" => Ok(Self::LeastRecent),
            _ => Err(UnknownStrategy {
                word: text.to_string(),
            }),
        }
    }
}

/// An ordered list of strategies, as a configuration or a command line writes it: one name, a list of names, or one text with
/// commas (`priority,headroom`). They apply in order: each settles the ties the ones before it left. An empty list means the
/// default, [`Strategy::Priority`].
///
/// [`Display`](fmt::Display) writes the comma form, which [`FromStr`] reads back.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Strategies(Vec<Strategy>);

impl Strategies {
    /// Reads a list of names, in order.
    ///
    /// # Errors
    ///
    /// The first word that is no strategy.
    pub fn from_names<I, S>(names: I) -> Result<Self, UnknownStrategy>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        names
            .into_iter()
            .map(|name| name.as_ref().trim().parse())
            .collect::<Result<Vec<_>, _>>()
            .map(Self)
    }

    /// The strategies, in order.
    #[must_use]
    pub fn as_slice(&self) -> &[Strategy] {
        &self.0
    }

    /// The strategies, in order.
    #[must_use]
    pub fn into_vec(self) -> Vec<Strategy> {
        self.0
    }
}

impl FromStr for Strategies {
    type Err = UnknownStrategy;

    /// One name or names separated by commas; spaces around a name do not count, and a text with no name is the empty list.
    fn from_str(text: &str) -> Result<Self, UnknownStrategy> {
        if text.trim().is_empty() {
            return Ok(Self::default());
        }
        Self::from_names(text.split(','))
    }
}

impl fmt::Display for Strategies {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (at, strategy) in self.0.iter().enumerate() {
            if at > 0 {
                out.write_str(",")?;
            }
            out.write_str(strategy.name())?;
        }
        Ok(())
    }
}

impl From<Strategy> for Strategies {
    fn from(strategy: Strategy) -> Self {
        Self(alloc::vec![strategy])
    }
}

impl FromIterator<Strategy> for Strategies {
    fn from_iter<I: IntoIterator<Item = Strategy>>(strategies: I) -> Self {
        Self(strategies.into_iter().collect())
    }
}

impl IntoIterator for Strategies {
    type Item = Strategy;
    type IntoIter = alloc::vec::IntoIter<Strategy>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

/// What is wrong with a list of strategies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ListIssue {
    /// A strategy named twice.
    NamedTwice(Strategy),
    /// `round_robin` is neither the only strategy nor the last: it orders every route by its cursor, so a strategy after it
    /// would never decide anything.
    RoundRobinNotLast,
}

impl fmt::Display for ListIssue {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NamedTwice(strategy) => write!(out, "the strategy {strategy} is named twice"),
            Self::RoundRobinNotLast => out.write_str(
                "round_robin orders every route by its cursor, so it stands alone or comes last in the list",
            ),
        }
    }
}

impl core::error::Error for ListIssue {}

/// Checks a list of strategies: none named twice, and `round_robin` only alone or last. The empty list, the default, passes.
///
/// # Errors
///
/// The first thing wrong: a strategy named twice, else `round_robin` before the last.
pub fn check(strategies: &[Strategy]) -> Result<(), ListIssue> {
    for (at, strategy) in strategies.iter().enumerate() {
        if strategies[..at].contains(strategy) {
            return Err(ListIssue::NamedTwice(*strategy));
        }
    }
    if strategies
        .iter()
        .rev()
        .skip(1)
        .any(|strategy| *strategy == Strategy::RoundRobin)
    {
        return Err(ListIssue::RoundRobinNotLast);
    }
    Ok(())
}
