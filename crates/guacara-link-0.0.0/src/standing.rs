//! The links of proven peers: how many stand, and which one ends when another needs its place.

use alloc::sync::Arc;
use core::sync::atomic::{AtomicBool, Ordering};
use core::time::Duration;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use coqui_peer::PeerId;

use crate::{
    IDLE_AT_A_DOOR, MAX_LINKS, MAX_LINKS_OF_A_PEER, MAX_LINKS_OF_A_PROGRAM, MAX_STRANGERS,
    MAX_STRANGERS_OF_A_PROCESS,
};

/// How many links there may be, and whether an unused one gives way.
#[derive(Clone, Copy)]
pub(crate) struct Rules {
    of_a_peer: usize,
    /// How long a link may stand unused. With one, the link unused the longest also ends when another needs its place.
    idle: Option<Duration>,
}

impl Rules {
    /// Between machines: a link stands until it ends, and one too many is refused.
    pub(crate) const MACHINES: Self = Self {
        of_a_peer: MAX_LINKS_OF_A_PEER,
        idle: None,
    };
    /// At a door, where every program of the user has a place or can take an unused one.
    pub(crate) const DOOR: Self = Self {
        of_a_peer: MAX_LINKS_OF_A_PROGRAM,
        idle: Some(IDLE_AT_A_DOOR),
    };
}

struct Held {
    number: u64,
    peer: PeerId,
    /// Whether it was known when the link was last used.
    known: bool,
    process: Option<u32>,
    /// The requests that run.
    busy: usize,
    used: Instant,
    ended: Arc<AtomicBool>,
}

#[derive(Default)]
struct Links {
    last: u64,
    held: Vec<Held>,
}

impl Links {
    /// Whether there is room for one more where `counts` may be `most`, once an unused one was ended for it.
    fn room(&mut self, gives_way: bool, most: usize, counts: impl Fn(&Held) -> bool) -> bool {
        if self.held.iter().filter(|held| counts(held)).count() < most {
            return true;
        }
        let unused = self
            .held
            .iter()
            .enumerate()
            .filter(|(_, held)| gives_way && held.busy == 0 && counts(held))
            .min_by_key(|(_, held)| held.used)
            .map(|(at, _)| at);
        let Some(at) = unused else {
            return false;
        };
        self.held.remove(at).ended.store(true, Ordering::SeqCst);
        true
    }
}

pub(crate) struct Standing {
    rules: Rules,
    links: Mutex<Links>,
}

/// A link's place, given up when this is dropped.
pub(crate) struct Place {
    standing: Arc<Standing>,
    number: u64,
    ended: Arc<AtomicBool>,
}

/// A request that runs over a link, until this is dropped.
pub(crate) struct Running<'a>(&'a Place);

impl Standing {
    pub(crate) fn new(rules: Rules) -> Arc<Self> {
        Arc::new(Self {
            rules,
            links: Mutex::default(),
        })
    }

    fn links(&self) -> MutexGuard<'_, Links> {
        self.links.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A place for a link of `peer`, opened by `process`; `None` where there is none. One that is not `known` has few,
    /// so that keys made for the purpose take nobody else's.
    pub(crate) fn enter(
        self: &Arc<Self>,
        peer: PeerId,
        known: bool,
        process: Option<u32>,
    ) -> Option<Place> {
        let mut links = self.links();
        let gives_way = self.rules.idle.is_some();
        let stranger = |held: &Held| !held.known;
        let fits = links.room(gives_way, self.rules.of_a_peer, |held| held.peer == peer)
            && (known
                || links.room(gives_way, MAX_STRANGERS_OF_A_PROCESS, |held| {
                    stranger(held) && held.process == process
                }) && links.room(gives_way, MAX_STRANGERS, stranger))
            && links.room(gives_way, MAX_LINKS, |_| true);
        if !fits {
            return None;
        }
        links.last += 1;
        let (number, ended) = (links.last, Arc::<AtomicBool>::default());
        links.held.push(Held {
            number,
            peer,
            known,
            process,
            busy: 0,
            used: Instant::now(),
            ended: Arc::clone(&ended),
        });
        Some(Place {
            standing: Arc::clone(self),
            number,
            ended,
        })
    }

    /// Ends the links that stood unused for too long.
    pub(crate) fn end_idle(&self) {
        let Some(idle) = self.rules.idle else {
            return;
        };
        self.links().held.retain(|held| {
            let stays = held.busy > 0 || held.used.elapsed() < idle;
            if !stays {
                held.ended.store(true, Ordering::SeqCst);
            }
            stays
        });
    }
}

impl Place {
    /// Whether the link was ended for another, or for standing unused.
    pub(crate) fn is_ended(&self) -> bool {
        self.ended.load(Ordering::SeqCst)
    }

    /// A request begins, of a peer that is `known` by now or not.
    pub(crate) fn run(&self, known: bool) -> Running<'_> {
        self.held(|held| {
            held.busy += 1;
            held.known = known;
        });
        Running(self)
    }

    fn held(&self, change: impl FnOnce(&mut Held)) {
        let mut links = self.standing.links();
        if let Some(held) = links.held.iter_mut().find(|h| h.number == self.number) {
            change(held);
        }
    }
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.held(|held| {
            held.busy -= 1;
            held.used = Instant::now();
        });
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut links = self.standing.links();
        links.held.retain(|held| held.number != self.number);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Identity;

    fn someone() -> PeerId {
        Identity::generate().unwrap().peer_id()
    }

    #[test]
    fn at_a_door_an_unused_link_gives_way_and_a_running_one_does_not() {
        let standing = Standing::new(Rules::DOOR);
        let program = someone();
        let held: Vec<_> = (0..MAX_LINKS_OF_A_PROGRAM)
            .map(|_| standing.enter(program, true, Some(1)).unwrap())
            .collect();
        let running = held[0].run(true);
        let more = standing.enter(program, true, Some(1)).unwrap();
        assert!(!held[0].is_ended() && held[1].is_ended() && !held[2].is_ended());
        let _all: Vec<_> = held[2..].iter().map(|place| place.run(true)).collect();
        let _last = more.run(true);
        assert!(standing.enter(program, true, Some(1)).is_none());
        drop(running);
        assert!(standing.enter(program, true, Some(1)).is_some());
        assert!(held[0].is_ended());
    }

    #[test]
    fn between_machines_one_too_many_is_refused_and_none_ends() {
        let standing = Standing::new(Rules::MACHINES);
        let machine = someone();
        let mut held: Vec<_> = (0..MAX_LINKS_OF_A_PEER)
            .map(|_| standing.enter(machine, true, None).unwrap())
            .collect();
        assert!(standing.enter(machine, true, None).is_none());
        assert!(standing.enter(someone(), true, None).is_some());
        assert!(!held.iter().any(Place::is_ended));
        held.pop();
        assert!(standing.enter(machine, true, None).is_some());
    }

    #[test]
    fn keys_nobody_knows_take_few_places_however_many_a_process_makes() {
        let standing = Standing::new(Rules::DOOR);
        let known: Vec<_> = (0..MAX_LINKS - MAX_STRANGERS)
            .map(|_| standing.enter(someone(), true, Some(1)).unwrap())
            .collect();
        let flood: Vec<_> = (0..100)
            .map(|_| standing.enter(someone(), false, Some(2)).unwrap())
            .collect();
        let stand = flood.iter().filter(|place| !place.is_ended()).count();
        assert_eq!(stand, MAX_STRANGERS_OF_A_PROCESS);
        let _others: Vec<_> = (3..50)
            .map(|process| standing.enter(someone(), false, Some(process)).unwrap())
            .collect();
        assert!(!known.iter().any(Place::is_ended));
        assert_eq!(standing.links().held.len(), MAX_LINKS);
    }

    #[test]
    fn a_link_that_stands_unused_ends_and_one_that_runs_stays() {
        let standing = Standing::new(Rules {
            idle: Some(Duration::ZERO),
            ..Rules::DOOR
        });
        let (used, unused) = (
            standing.enter(someone(), true, None).unwrap(),
            standing.enter(someone(), true, None).unwrap(),
        );
        let running = used.run(true);
        standing.end_idle();
        assert!(!used.is_ended() && unused.is_ended());
        drop(running);
        standing.end_idle();
        assert!(used.is_ended());
        assert!(standing.links().held.is_empty());
    }
}
