#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

extern crate alloc;

mod address;
mod client;
mod dialer;
pub mod door;
mod error;
mod identity;
mod message;
mod pair;
mod server;
mod standing;
mod wire;

pub use address::{Listener, Listening, Route};
pub use client::Link;
pub use dialer::Dialer;
pub use error::Error;
pub use identity::Identity;
pub use message::Asking;
pub use pair::{Shown, pair_answer, pair_join};
pub use server::{Serving, serve, serve_door, serve_link};
pub use wire::{Wire, pipe};

pub use coqui_peer::PeerId;

use core::fmt;
use core::time::Duration;

/// The longest request taken, of either protocol; an SSH agent's own limit.
pub const MAX_REQUEST: usize = 256 * 1024;
/// The longest answer given.
pub const MAX_ANSWER: usize = 1 << 20;
/// The most requests one link holds at once.
pub const MAX_STREAMS: usize = 8;
/// The most links of proven peers served at once.
pub const MAX_LINKS: usize = 32;
/// The most machines and programs a request may have come through before the one that asks, unless
/// [`Serving::most_through`] says otherwise.
pub const MOST_THROUGH: usize = 3;
/// The most connections nothing is proven on yet, beside the links. One more ends the one that waited longest.
pub const MAX_UNPROVEN: usize = 16;
/// The most of those from one address (of IPv6, one network of 64 bits). One more ends that address's own oldest.
pub const MAX_UNPROVEN_OF_A_SOURCE: usize = 4;
/// The most links of one peer served at once.
pub const MAX_LINKS_OF_A_PEER: usize = 4;
/// The most PINs one pairing shows, each good for one guess: a wrong one spends it.
pub const MAX_PINS: u32 = 3;
/// The most links of one program at a door. One more ends the one unused the longest.
pub const MAX_LINKS_OF_A_PROGRAM: usize = 16;
/// The most links at a door of keys that [`Serving::knows`] says no to.
pub const MAX_STRANGERS: usize = 8;
/// The most of those that one process opened.
pub const MAX_STRANGERS_OF_A_PROCESS: usize = 2;
/// How long a link at a door may stand with no request before it is ended.
pub const IDLE_AT_A_DOOR: Duration = Duration::from_secs(60);
/// How long an answer may take: a person may have to be asked at the other end.
pub const ANSWER_WITHIN: Duration = Duration::from_secs(150);

/// What a link carries. Each request is a stream of its own, opened under the protocol's name: one message, one answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Protocol {
    /// `ssh-agent/1`: a message of the SSH agent protocol without its length, answered with one.
    SshAgent,
    /// `guacara-secrets/1`: an [`Asking`] in Guatiao's wire format, answered with the `Listed`, `Looked` or `Read` of
    /// what it asked.
    Secrets,
}

impl Protocol {
    /// Every protocol a link carries.
    pub const ALL: [Self; 2] = [Self::SshAgent, Self::Secrets];

    /// The name a stream is opened under.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::SshAgent => "ssh-agent/1",
            Self::Secrets => "guacara-secrets/1",
        }
    }
}

impl fmt::Display for Protocol {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}
