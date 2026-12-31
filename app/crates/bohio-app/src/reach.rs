//! Whether the machines of what is kept answer, as far as a TCP connection tells.

use std::io::ErrorKind;
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use bohio_app_collection::Shelf;

use crate::address::{self, Place};
use crate::app::Session;
use crate::link::Over;
use crate::model::{Ending, Event, Reach};
use crate::saved;

/// How many are asked at a time.
const AT_ONCE: usize = 4;

/// How long one address of a machine has to answer. Windows takes two seconds to say that a port is closed.
const PATIENCE: Duration = Duration::from_secs(3);

/// How long all the addresses of one name have together.
const PATIENCE_FOR_ALL: Duration = Duration::from_secs(8);

/// The connections to look at, those that lead to one place together.
pub(crate) struct Check {
    places: Vec<(Place, Vec<String>)>,
    /// Those that cannot be looked at, and why.
    unchecked: Vec<(String, String)>,
}

impl Check {
    pub(crate) fn new(shelf: &Shelf, ids: Vec<String>) -> Self {
        let mut check = Self {
            places: Vec::new(),
            unchecked: Vec::new(),
        };
        for id in ids {
            let resolved = shelf.connection(&id).ok_or("it is not kept any more");
            let place = resolved
                .map_err(str::to_owned)
                .and_then(|resolved| match saved::through(&resolved) {
                    Some(_) => Err("it goes through a relay: only opening it tells".to_owned()),
                    None => saved::request(&resolved),
                })
                .and_then(|open| address::place(&open.address));
            match place {
                Err(why) => check.unchecked.push((id, why)),
                Ok(place) => match check.places.iter_mut().find(|(known, _)| *known == place) {
                    Some((_, ids)) => ids.push(id),
                    None => check.places.push((place, vec![id])),
                },
            }
        }
        check
    }

    /// Looks at each, and tells through `asking` how it is.
    pub(crate) fn run(self, asking: &Arc<Session>) -> Over {
        let session = asking.id();
        let tell = |id: &str, reach, words: &str| {
            let (id, words) = (id.to_owned(), words.to_owned());
            asking.tell(|queue| {
                queue.push(Event::Checked {
                    session,
                    id,
                    reach,
                    words,
                });
            });
        };
        for (id, why) in &self.unchecked {
            tell(id, Reach::Unchecked, why);
        }
        let next = AtomicUsize::new(0);
        let work = || {
            while !asking.closing()
                && let Some((place, ids)) = self.places.get(next.fetch_add(1, Ordering::Relaxed))
            {
                let (reach, words) = look(place);
                for id in ids {
                    tell(id, reach, &words);
                }
            }
        };
        thread::scope(|scope| {
            for _ in 1..AT_ONCE.min(self.places.len()) {
                // This thread does it all when there is no other.
                let _ = thread::Builder::new()
                    .name("app-check".to_owned())
                    .spawn_scoped(scope, work);
            }
            work();
        });
        Over::new(Ending::Exited, "")
    }
}

/// Connects to `place` and lets go of it at once.
fn look(place: &Place) -> (Reach, String) {
    let addresses = match (place.host.as_str(), place.port).to_socket_addrs() {
        Ok(addresses) => addresses,
        Err(error) => return (Reach::NotFound, error.to_string()),
    };
    let until = Instant::now() + PATIENCE_FOR_ALL;
    let mut worst = (Reach::NotFound, String::new());
    for address in addresses {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        let Err(error) = TcpStream::connect_timeout(&address, PATIENCE.min(left)) else {
            return (Reach::Answers, String::new());
        };
        let reach = match error.kind() {
            ErrorKind::ConnectionRefused => Reach::Refused,
            ErrorKind::TimedOut | ErrorKind::WouldBlock => Reach::Silent,
            _ => Reach::Unusable,
        };
        // A refusal says the most: there is a machine.
        if rank(reach) > rank(worst.0) {
            worst = (reach, error.to_string());
        }
    }
    worst
}

fn rank(reach: Reach) -> u8 {
    match reach {
        Reach::Refused => 3,
        Reach::Silent => 2,
        Reach::Unusable => 1,
        _ => 0,
    }
}
