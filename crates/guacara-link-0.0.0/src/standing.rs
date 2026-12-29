//! Who has a seat and who has a place: how many connections may wait until their key is proven, how many links stand, and which
//! one ends when another needs the room.

use core::net::IpAddr;

use cabuya::places::{Lobby, PlaceLimits, Places, SeatLimits};
use coqui_peer::PeerId;

use crate::{
    IDLE_AT_A_DOOR, MAX_LINKS, MAX_LINKS_OF_A_PROGRAM, MAX_STRANGERS, MAX_STRANGERS_OF_A_PROCESS,
    MAX_UNPROVEN, MAX_UNPROVEN_OF_A_SOURCE,
};

/// Whom a connection is counted for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Source {
    /// An address, or of IPv6 the network of 64 bits, which is the least anyone is given.
    Machine(IpAddr),
    /// A process of this computer, where the system says which.
    Program(Option<u32>),
}

pub(crate) type Seats = Lobby<Source>;
pub(crate) type Links = Places<PeerId, Source>;
pub(crate) type Place = cabuya::places::Place<PeerId, Source>;

pub(crate) fn seats() -> Seats {
    let mut limits = SeatLimits::default();
    limits.total = MAX_UNPROVEN;
    limits.of_a_source = MAX_UNPROVEN_OF_A_SOURCE;
    Lobby::new(limits)
}

fn limits(total: usize, of_a_peer: usize) -> PlaceLimits {
    let mut limits = PlaceLimits::default();
    limits.total = total;
    limits.of_a_peer = of_a_peer;
    limits.strangers = MAX_STRANGERS;
    limits.strangers_of_a_source = MAX_STRANGERS_OF_A_PROCESS;
    limits
}

/// Between machines: a link stands until it ends, and one too many is refused.
pub(crate) fn of_machines((total, of_a_peer): (usize, usize)) -> Links {
    Places::new(limits(total, of_a_peer))
}

/// At a door, where every program of the user has a place or can take an unused one.
pub(crate) fn of_programs() -> Links {
    let mut limits = limits(MAX_LINKS, MAX_LINKS_OF_A_PROGRAM);
    limits.idle = Some(IDLE_AT_A_DOOR);
    Places::new(limits)
}
