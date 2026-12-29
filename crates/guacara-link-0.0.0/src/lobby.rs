//! Where a connection waits until its key is proved: few seats, fewer for one source (an address, or at a door a process),
//! and never a seat a proven peer needs. A connection costs whoever makes it nothing, so a newcomer takes the place of one
//! that waited, of the source that holds the most.

use alloc::sync::Arc;
use core::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::net::{Shutdown, TcpStream};
use std::sync::{Mutex, PoisonError};

use crate::{MAX_UNPROVEN, MAX_UNPROVEN_OF_A_SOURCE};

struct Seat<S> {
    number: u64,
    source: S,
    close: Box<dyn Fn() + Send>,
}

struct Seats<S> {
    last: u64,
    /// The one that waited longest first.
    taken: Vec<Seat<S>>,
}

/// The connections nothing is proven on yet.
pub(crate) struct Lobby<S>(Mutex<Seats<S>>);

impl<S> Default for Lobby<S> {
    fn default() -> Self {
        Self(Mutex::new(Seats {
            last: 0,
            taken: Vec::new(),
        }))
    }
}

/// A connection's seat, given up when this is dropped.
pub(crate) struct Seated<S> {
    lobby: Arc<Lobby<S>>,
    number: u64,
}

/// Whom a seat is counted for: an IPv4 address, or an IPv6 network of 64 bits, which is the least anyone is given.
fn counted(address: IpAddr) -> IpAddr {
    match address.to_canonical() {
        IpAddr::V6(v6) => {
            let [a, b, c, d, ..] = v6.segments();
            IpAddr::V6(Ipv6Addr::new(a, b, c, d, 0, 0, 0, 0))
        }
        v4 @ IpAddr::V4(_) => v4,
    }
}

impl<S: Copy + Eq> Lobby<S> {
    /// Seats a connection from `source`, which `close` ends without blocking. When its source has all the seats it may
    /// have, the one of them that waited longest is ended for it; when every seat is taken, the one that waited longest of
    /// a source that holds the most, so that a few sources do not push out one that holds a single seat.
    pub(crate) fn enter(self: &Arc<Self>, source: S, close: Box<dyn Fn() + Send>) -> Seated<S> {
        let mut seats = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let held_by = |of: S| seats.taken.iter().filter(|s| s.source == of).count();
        let leaves = if held_by(source) >= MAX_UNPROVEN_OF_A_SOURCE {
            seats.taken.iter().position(|s| s.source == source)
        } else if seats.taken.len() >= MAX_UNPROVEN {
            let most = seats.taken.iter().map(|s| held_by(s.source)).max();
            seats
                .taken
                .iter()
                .position(|s| Some(held_by(s.source)) == most)
        } else {
            None
        };
        if let Some(at) = leaves {
            let dropped = seats.taken.remove(at);
            tracing::debug!("a connection that proved nothing made room for another");
            (dropped.close)();
        }
        seats.last += 1;
        let number = seats.last;
        seats.taken.push(Seat {
            number,
            source,
            close,
        });
        Seated {
            lobby: Arc::clone(self),
            number,
        }
    }
}

impl Lobby<IpAddr> {
    /// [`Lobby::enter`] for a connection over TCP. One that cannot be ended from here is not taken.
    pub(crate) fn enter_tcp(
        self: &Arc<Self>,
        stream: &TcpStream,
        source: SocketAddr,
    ) -> Option<Seated<IpAddr>> {
        let other = stream.try_clone().ok()?;
        let close = Box::new(move || {
            let _ = other.shutdown(Shutdown::Both);
        });
        Some(self.enter(counted(source.ip()), close))
    }
}

impl<S> Drop for Seated<S> {
    fn drop(&mut self) {
        let mut seats = self.lobby.0.lock().unwrap_or_else(PoisonError::into_inner);
        seats.taken.retain(|seat| seat.number != self.number);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Ended = Arc<Mutex<Vec<String>>>;

    fn enter(lobby: &Arc<Lobby<IpAddr>>, ended: &Ended, source: &str) -> Seated<IpAddr> {
        let (ended, name) = (Arc::clone(ended), source.to_owned());
        let close = Box::new(move || ended.lock().unwrap().push(name.clone()));
        lobby.enter(counted(source.parse().unwrap()), close)
    }

    #[test]
    fn one_address_ends_its_own_oldest_and_nobody_elses() {
        let (lobby, ended) = (Arc::<Lobby<IpAddr>>::default(), Ended::default());
        let other = enter(&lobby, &ended, "192.0.2.1");
        let mut held: Vec<_> = (0..MAX_UNPROVEN_OF_A_SOURCE)
            .map(|n| enter(&lobby, &ended, &format!("2001:db8:0:1::{n}")))
            .collect();
        assert!(ended.lock().unwrap().is_empty());
        held.push(enter(&lobby, &ended, "2001:db8:0:1:ffff::1"));
        held.push(enter(&lobby, &ended, "2001:db8:0:1:ffff::2"));
        assert_eq!(
            *ended.lock().unwrap(),
            ["2001:db8:0:1::0", "2001:db8:0:1::1"]
        );
        // A network beside it is another, and IPv4 written as IPv6 is the same.
        held.push(enter(&lobby, &ended, "2001:db8:0:2::1"));
        for _ in 1..MAX_UNPROVEN_OF_A_SOURCE {
            held.push(enter(&lobby, &ended, "::ffff:192.0.2.1"));
        }
        assert_eq!(ended.lock().unwrap().len(), 2);
        held.push(enter(&lobby, &ended, "192.0.2.1"));
        assert_eq!(ended.lock().unwrap().last().unwrap(), "192.0.2.1");
        drop(other);
    }

    #[test]
    fn a_few_addresses_that_fill_every_seat_do_not_push_out_a_newcomer() {
        let (lobby, ended) = (Arc::<Lobby<IpAddr>>::default(), Ended::default());
        let strangers: Vec<String> = (0..MAX_UNPROVEN / MAX_UNPROVEN_OF_A_SOURCE)
            .map(|n| format!("2001:db8:0:{n}::1"))
            .collect();
        let mut held = Vec::new();
        for _ in 0..MAX_UNPROVEN_OF_A_SOURCE {
            held.extend(strangers.iter().map(|s| enter(&lobby, &ended, s)));
        }
        held.push(enter(&lobby, &ended, "192.0.2.1"));
        for more in 0..200 {
            held.push(enter(&lobby, &ended, &strangers[more % strangers.len()]));
        }
        let ended = ended.lock().unwrap();
        assert!(ended.len() > 100 && !ended.iter().any(|s| s == "192.0.2.1"));
    }

    #[test]
    fn when_every_seat_is_taken_the_oldest_leaves_and_a_free_seat_is_used_again() {
        let (lobby, ended) = (Arc::<Lobby<IpAddr>>::default(), Ended::default());
        let mut held: Vec<_> = (0..MAX_UNPROVEN)
            .map(|n| enter(&lobby, &ended, &format!("192.0.2.{n}")))
            .collect();
        held.push(enter(&lobby, &ended, "198.51.100.1"));
        assert_eq!(*ended.lock().unwrap(), ["192.0.2.0"]);
        held.pop();
        held.push(enter(&lobby, &ended, "198.51.100.2"));
        assert_eq!(ended.lock().unwrap().len(), 1);
        drop(held);
        assert!(lobby.0.lock().unwrap().taken.is_empty());
    }
}
