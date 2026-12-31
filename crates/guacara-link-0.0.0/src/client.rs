//! The side that connects and asks.

use core::time::Duration;

use cabuya::address::{ConnectError, Proving, connect};
use cabuya::auth::{Proof, Sealed, Trust, prove_out};
use cabuya::mux::{LinkState, Mux, Side, StreamEnd};
use coqui_peer::PeerId;
use coqui_transport::{Channel as _, Failure};
use zeroize::Zeroizing;

use crate::door;
use crate::wire::{PROOF_MESSAGE, PROOF_WITHIN, Wire, before_proof, limits, unreachable, within};
use crate::{ANSWER_WITHIN, Asks, Error, Identity, MAX_REQUEST, Protocol, Route};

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
}

impl Asks for Link {
    fn request(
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
}
