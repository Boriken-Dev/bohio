//! Asking a person about somebody without wearing them out: one question at a time, and longer and longer rests after each no.

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// When somebody who was refused may ask again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct RestLimits {
    /// How many refusals in a row cost nothing. Default 2: the third brings the first rest.
    pub free: u32,
    /// The first rest. Default 10 seconds.
    pub first: Duration,
    /// How many times longer each rest is than the one before. Default 2.
    pub times: u32,
    /// The longest rest. Default 10 minutes.
    pub longest: Duration,
    /// Whether several questions of one of them may wait together, for a host that shows how many there are. Default `false`: a
    /// second one is refused unasked.
    pub together: bool,
    /// How many of them a person may be asked about at once. Default 16.
    pub at_once: usize,
    /// How many of those that were refused are remembered; past it the one that may ask again soonest is forgotten. Default 256.
    pub remembered: usize,
}

impl Default for RestLimits {
    fn default() -> Self {
        Self {
            free: 2,
            first: Duration::from_secs(10),
            longest: Duration::from_secs(600),
            together: false,
            times: 2,
            at_once: 16,
            remembered: 256,
        }
    }
}

/// How the questions of each of them, by its key `K`, have gone. A clone is the same memory.
#[derive(Debug)]
pub struct Rests<K> {
    limits: RestLimits,
    each: Arc<Mutex<HashMap<K, Turns>>>,
}

impl<K> Clone for Rests<K> {
    fn clone(&self) -> Self {
        Self {
            limits: self.limits,
            each: Arc::clone(&self.each),
        }
    }
}

#[derive(Debug, Default)]
struct Turns {
    waiting: usize,
    /// Refusals since the last yes. Those that waited together and were refused together are one.
    noes: u32,
    last_no: Option<Instant>,
    not_before: Option<Instant>,
}

impl<K: Eq + Hash + Clone> Rests<K> {
    /// Nobody asked yet.
    #[must_use]
    pub fn new(limits: RestLimits) -> Self {
        Self {
            limits,
            each: Arc::default(),
        }
    }

    /// Lets one question about `who` be put, until the [`Question`] is answered or dropped.
    ///
    /// # Errors
    ///
    /// [`Resting`]: another question of it waits, too many others are asked about, or it was refused too lately. Nobody is asked
    /// then.
    pub fn ask(&self, who: K) -> Result<Question<K>, Resting> {
        self.ask_at(who, Instant::now())
    }

    fn ask_at(&self, who: K, now: Instant) -> Result<Question<K>, Resting> {
        let mut each = self.lock();
        let (waiting, left) = each.get(&who).map_or((0, None), |turns| {
            let left = turns
                .not_before
                .and_then(|then| then.checked_duration_since(now));
            (turns.waiting, left.filter(|left| !left.is_zero()))
        });
        if left.is_some() {
            return Err(Resting(left));
        }
        let asked = || each.values().filter(|turns| turns.waiting > 0).count();
        if (waiting > 0 && !self.limits.together)
            || (waiting == 0 && asked() >= self.limits.at_once.max(1))
        {
            return Err(Resting(None));
        }
        each.entry(who.clone()).or_default().waiting += 1;
        drop(each);
        Ok(Question {
            rests: self.clone(),
            who,
            begun: now,
            open: true,
        })
    }

    /// Forgets how it went with `who`, such as when a person lets it in by hand.
    pub fn forget(&self, who: &K) {
        if let Some(turns) = self.lock().get_mut(who) {
            turns.noes = 0;
            turns.last_no = None;
            turns.not_before = None;
        }
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<K, Turns>> {
        self.each.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A question put at `begun` ends at `now`. `None` is one nobody answered because it was taken back: it counts for nothing.
    fn ends(&self, who: &K, begun: Instant, yes: Option<bool>, now: Instant) {
        let mut each = self.lock();
        let Some(turns) = each.get_mut(who) else {
            return;
        };
        turns.waiting = turns.waiting.saturating_sub(1);
        match yes {
            Some(true) => {
                turns.noes = 0;
                turns.last_no = None;
                turns.not_before = None;
            }
            Some(false) if turns.last_no.is_none_or(|last| last <= begun) => {
                turns.noes = turns.noes.saturating_add(1);
                turns.last_no = Some(now);
                if let Some(more) = turns.noes.checked_sub(self.limits.free + 1) {
                    let rest = self
                        .limits
                        .first
                        .saturating_mul(self.limits.times.max(1).saturating_pow(more))
                        .min(self.limits.longest);
                    turns.not_before = Some(now + rest);
                }
            }
            _ => {}
        }
        // Whoever never was refused is not remembered, or strangers would fill it.
        if turns.waiting == 0 && turns.noes == 0 {
            each.remove(who);
        }
        while each.len() > self.limits.remembered.max(1) {
            let soonest = each
                .iter()
                .filter(|(_, turns)| turns.waiting == 0)
                .min_by_key(|(_, turns)| turns.not_before)
                .map(|(who, _)| who.clone());
            let Some(soonest) = soonest else {
                break;
            };
            each.remove(&soonest);
        }
    }
}

/// Why nobody is asked: how long it rests still, or `None` while a question that was put before it waits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Resting(pub Option<Duration>);

/// A question that is put to a person. Dropped unanswered it was taken back, which counts for nothing.
#[derive(Debug)]
#[must_use]
pub struct Question<K: Eq + Hash + Clone> {
    rests: Rests<K>,
    who: K,
    begun: Instant,
    open: bool,
}

impl<K: Eq + Hash + Clone> Question<K> {
    /// What came of it: `true` for a yes; a no, and nothing said within the time, are both `false`.
    pub fn answered(self, yes: bool) {
        self.answered_at(yes, Instant::now());
    }

    fn answered_at(mut self, yes: bool, now: Instant) {
        self.open = false;
        self.rests.ends(&self.who, self.begun, Some(yes), now);
    }
}

impl<K: Eq + Hash + Clone> Drop for Question<K> {
    fn drop(&mut self) {
        if self.open {
            self.rests.ends(&self.who, self.begun, None, Instant::now());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seconds(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    #[test]
    fn the_third_no_brings_a_rest_that_doubles_and_a_yes_ends_it() {
        let rests = Rests::new(RestLimits::default());
        let mut now = Instant::now();
        let mut rested = Vec::new();
        for _ in 0..10 {
            rests.ask_at("eve", now).unwrap().answered_at(false, now);
            match rests.ask_at("eve", now) {
                Ok(question) => drop(question),
                Err(Resting(left)) => {
                    let left = left.unwrap();
                    rested.push(left.as_secs());
                    now += left;
                }
            }
            // Nobody else waits for it.
            assert!(rests.ask_at("ann", now).is_ok());
        }
        assert_eq!(rested, [10, 20, 40, 80, 160, 320, 600, 600]);
        rests.ask_at("eve", now).unwrap().answered_at(true, now);
        rests.ask_at("eve", now).unwrap().answered_at(false, now);
        assert!(rests.ask_at("eve", now).is_ok());
    }

    #[test]
    fn one_question_at_a_time_unless_the_host_shows_several() {
        let rests = Rests::new(RestLimits::default());
        let first = rests.ask("eve").unwrap();
        assert_eq!(rests.clone().ask("eve").unwrap_err(), Resting(None));
        drop(first);
        assert!(rests.ask("eve").is_ok(), "one that was taken back is over");

        let limits = RestLimits {
            together: true,
            ..RestLimits::default()
        };
        let rests = Rests::new(limits);
        let now = Instant::now();
        let waiting: Vec<_> = (0..5).map(|_| rests.ask_at("eve", now).unwrap()).collect();
        // Refused together, they are one refusal.
        for question in waiting {
            question.answered_at(false, now + seconds(1));
        }
        assert!(rests.ask_at("eve", now + seconds(2)).is_ok());
    }

    #[test]
    fn many_strangers_neither_flood_a_person_nor_the_memory() {
        let limits = RestLimits {
            free: 0,
            at_once: 2,
            remembered: 3,
            ..RestLimits::default()
        };
        let rests = Rests::new(limits);
        let now = Instant::now();
        let first = rests.ask_at(1, now).unwrap();
        let _second = rests.ask_at(2, now).unwrap();
        assert_eq!(rests.ask_at(3, now).unwrap_err(), Resting(None));
        first.answered_at(false, now);
        for who in 3..10 {
            rests
                .ask_at(who, now + seconds(who))
                .unwrap()
                .answered_at(false, now + seconds(who));
        }
        let each = rests.lock();
        let mut kept: Vec<_> = each.keys().copied().collect();
        kept.sort_unstable();
        // The one that is asked about is never forgotten.
        assert_eq!(kept, [2, 8, 9]);
    }

    #[test]
    fn only_who_was_refused_is_remembered_and_can_be_forgotten() {
        let rests = Rests::new(RestLimits::default());
        for stranger in 0..100 {
            drop(rests.ask(stranger).unwrap());
        }
        assert!(rests.lock().is_empty());
        let now = Instant::now();
        for _ in 0..3 {
            rests.ask_at(7, now).unwrap().answered_at(false, now);
        }
        assert!(rests.ask_at(7, now).is_err());
        rests.forget(&7);
        assert!(rests.ask_at(7, now).is_ok());
    }
}
