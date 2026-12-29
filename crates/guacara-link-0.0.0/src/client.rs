//! The side that connects and asks.

use core::time::Duration;

use cabuya::address::{ConnectError, Proving, connect};
use cabuya::auth::{Proof, Sealed, Trust, prove_out};
use cabuya::mux::{LinkState, Mux, Side, StreamEnd};
use coqui_peer::PeerId;
use coqui_transport::{Channel as _, Failure};
use guacara_api::guatiao::FromValue;
use guacara_api::{
    Listed, Listing, Looked, Looking, Read, Reading, Removing, Vaulted, Vaulting, Writing, Written,
};
use zeroize::Zeroizing;

use crate::door;
use crate::message::{read, written};
use crate::wire::{PROOF_MESSAGE, PROOF_WITHIN, Wire, before_proof, limits, unreachable, within};
use crate::{ANSWER_WITHIN, Asking, Error, Identity, MAX_REQUEST, Protocol, Route};

/// A link to one peer whose key was proven. Dropping it closes the connection; one that ended does not come back, so
/// make another.
pub struct Link {
    mux: Mux<'static, Sealed<'static, Wire>>,
    peer: PeerId,
}

impl core::fmt::Debug for Link {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Link")
            .field("peer", &self.peer)
            .field("up", &self.is_up())
            .finish()
    }
}

impl Link {
    /// Connects to `peer` where `route` says, proving `identity` to it and taking only its own key.
    ///
    /// # Errors
    ///
    /// [`Error::Address`], [`Error::Unreachable`] and [`Error::NotProven`].
    pub fn dial(route: impl Into<Route>, identity: &Identity, peer: PeerId) -> Result<Self, Error> {
        let (address, opening) = route.into().opening()?;
        let not_proven = |why: String| Error::NotProven { why };
        let proof = Proof::builder(identity.0.clone())
            .responders(Trust::pinned([peer]))
            .build()
            .map_err(|error| not_proven(error.to_string()))?;
        let mut proving = Proving::new(PROOF_MESSAGE);
        proving.within = PROOF_WITHIN;
        let connected =
            connect(&address, &opening, &proof, &proving).map_err(|error| match error {
                ConnectError::Open(error) => unreachable(error.to_string()),
                ConnectError::Proof(error) => not_proven(before_proof(&error)),
                error => not_proven(error.to_string()),
            })?;
        Ok(Self::on(
            Sealed::owning(connected.channel, connected.session),
            connected.peer,
        ))
    }

    /// The same at a [`door`] of this computer, to `peer`, or with none to whoever has the door: the system says that it is this
    /// user's, and [`Link::peer`] which key it proved. What listens there and is not this user's is sent nothing.
    ///
    /// # Errors
    ///
    /// [`Error::Unreachable`] and [`Error::NotProven`].
    pub fn knock(
        name: &door::PipeName,
        identity: &Identity,
        peer: impl Into<Option<PeerId>>,
    ) -> Result<Self, Error> {
        let stream = door::knock(name).map_err(|error| match error {
            door::DoorError::NotOurs => Error::NotProven {
                why: error.to_string(),
            },
            error => unreachable(error.to_string()),
        })?;
        let trust = match peer.into() {
            Some(peer) => Trust::pinned([peer]),
            None => Trust::asked(|_, _, _| true),
        };
        Self::proven(within(stream)?, identity, trust)
    }

    /// The same over a connection already made.
    ///
    /// # Errors
    ///
    /// [`Error::NotProven`].
    pub fn over(wire: Wire, identity: &Identity, peer: PeerId) -> Result<Self, Error> {
        Self::proven(wire, identity, Trust::pinned([peer]))
    }

    fn proven(wire: Wire, identity: &Identity, trust: Trust) -> Result<Self, Error> {
        let proven = Proof::builder(identity.0.clone())
            .responders(trust)
            .build()
            .and_then(|proof| prove_out(&proof, &wire, PROOF_WITHIN, PROOF_MESSAGE));
        let proven = match proven {
            Ok(proven) => proven,
            Err(error) => {
                wire.close();
                return Err(Error::NotProven {
                    why: before_proof(&error),
                });
            }
        };
        Ok(Self::on(Sealed::owning(wire, proven.session), proven.peer))
    }

    fn on(sealed: Sealed<'static, Wire>, peer: PeerId) -> Self {
        Self {
            mux: Mux::start(sealed, Side::Dialed, limits(), None),
            peer,
        }
    }

    /// The id of the key the other end proved.
    #[must_use]
    pub const fn peer(&self) -> PeerId {
        self.peer
    }

    /// Whether the link still stands.
    #[must_use]
    pub fn is_up(&self) -> bool {
        matches!(self.mux.link_state(), LinkState::Up)
    }

    /// Sends one message of `protocol` and waits for its answer, at most [`ANSWER_WITHIN`], or `within` when that is
    /// sooner.
    ///
    /// # Errors
    ///
    /// [`Error::Message`] for an empty one or one past [`MAX_REQUEST`]; [`Error::Refused`] when the peer grants nothing
    /// of `protocol`; [`Error::TimedOut`]; [`Error::Unreachable`] when the link ends first.
    pub fn request(
        &self,
        protocol: Protocol,
        message: &[u8],
        within: Option<Duration>,
    ) -> Result<Zeroizing<Vec<u8>>, Error> {
        if message.is_empty() || message.len() > MAX_REQUEST {
            return Err(Error::Message {
                why: "it is empty or too long".to_owned(),
            });
        }
        let within = within.map_or(ANSWER_WITHIN, |within| within.min(ANSWER_WITHIN));
        let ended = |failure: &Failure| match failure {
            Failure::NoProgress => unreachable("it is answering too many requests"),
            _ => unreachable("the link ended before an answer"),
        };
        let stream = self
            .mux
            .open(protocol.name())
            .map_err(|failure| ended(&failure))?;
        let answer = stream
            .send(message)
            .and_then(|()| stream.finish())
            .and_then(|()| stream.receive(Some(within)));
        match answer {
            Ok(Some(answer)) => Ok(Zeroizing::new(answer)),
            Err(Failure::Timeout) => Err(Error::TimedOut),
            Ok(None) => Err(self.why(&stream.end(), &Failure::PathLost)),
            Err(failure) => Err(self.why(&stream.end(), &failure)),
        }
    }

    fn why(&self, end: &Option<StreamEnd>, failure: &Failure) -> Error {
        match (end, failure) {
            (Some(StreamEnd::Refused(why) | StreamEnd::Revoked(why)), _) => {
                Error::Refused { why: why.clone() }
            }
            (_, Failure::NoProgress) => unreachable("it takes nothing now"),
            (Some(StreamEnd::PeerClosed), _) if self.is_up() => Error::Refused {
                why: "it ended the request without an answer".to_owned(),
            },
            _ => unreachable("the link ended before an answer"),
        }
    }

    fn ask<T: FromValue>(&self, asking: &Asking, within: Option<Duration>) -> Result<T, Error> {
        read(&self.request(Protocol::Secrets, &written(asking)?, within)?)
    }

    /// The items the peer lets this machine see.
    ///
    /// # Errors
    ///
    /// As [`Link::request`].
    pub fn list(&self, listing: Listing, within: Option<Duration>) -> Result<Listed, Error> {
        self.ask(&Asking::list(listing), within)
    }

    /// One item, without its values.
    ///
    /// # Errors
    ///
    /// As [`Link::request`].
    pub fn look(&self, looking: Looking, within: Option<Duration>) -> Result<Looked, Error> {
        self.ask(&Asking::look(looking), within)
    }

    /// Fields of one item.
    ///
    /// # Errors
    ///
    /// As [`Link::request`].
    pub fn read(&self, reading: Reading, within: Option<Duration>) -> Result<Read, Error> {
        self.ask(&Asking::read(reading), within)
    }

    /// Adds or changes an item. When the link ends before the answer, it may have been done.
    ///
    /// # Errors
    ///
    /// As [`Link::request`].
    pub fn write(&self, writing: Writing, within: Option<Duration>) -> Result<Written, Error> {
        self.ask(&Asking::write(writing), within)
    }

    /// The vaults the peer lets this machine know of. A peer of an earlier build answers refused.
    ///
    /// # Errors
    ///
    /// As [`Link::request`].
    pub fn vaults(&self, vaulting: Vaulting, within: Option<Duration>) -> Result<Vaulted, Error> {
        self.ask(&Asking::vaults(vaulting), within)
    }

    /// Removes an item. When the link ends before the answer, it may have been done.
    ///
    /// # Errors
    ///
    /// As [`Link::request`].
    pub fn remove(&self, removing: Removing, within: Option<Duration>) -> Result<Written, Error> {
        self.ask(&Asking::remove(removing), within)
    }
}
