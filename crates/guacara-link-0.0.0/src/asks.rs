//! What is asked of a peer, whatever carries it.

use core::time::Duration;

use guacara_api::guatiao::FromValue;
use guacara_api::{
    Held, Holding, Listed, Listing, Looked, Looking, Read, Reading, Removing, Vaulted, Vaulting,
    Watched, Watching, Writing, Written,
};
use zeroize::Zeroizing;

use crate::message::{read, written};
use crate::{Asking, Error, Protocol};

/// A way to ask one peer. Every other call is a [`request`](Asks::request) of [`Protocol::Secrets`] and fails as it does.
pub trait Asks {
    /// Sends one message of `protocol` and waits for its answer, at most [`ANSWER_WITHIN`](crate::ANSWER_WITHIN), or `within`
    /// when that is sooner.
    ///
    /// # Errors
    ///
    /// [`Error::Message`] for an empty one or one past [`MAX_REQUEST`](crate::MAX_REQUEST); [`Error::Refused`] when the peer
    /// grants nothing of `protocol`; [`Error::TimedOut`]; [`Error::Unreachable`] when the link ends first.
    fn request(
        &self,
        protocol: Protocol,
        message: &[u8],
        within: Option<Duration>,
    ) -> Result<Zeroizing<Vec<u8>>, Error>;

    /// The items the peer lets this machine see.
    ///
    /// # Errors
    ///
    /// As [`Asks::request`].
    fn list(&self, listing: Listing, within: Option<Duration>) -> Result<Listed, Error> {
        ask(self, &Asking::list(listing), within)
    }

    /// One item, without its values.
    ///
    /// # Errors
    ///
    /// As [`Asks::request`].
    fn look(&self, looking: Looking, within: Option<Duration>) -> Result<Looked, Error> {
        ask(self, &Asking::look(looking), within)
    }

    /// Fields of one item.
    ///
    /// # Errors
    ///
    /// As [`Asks::request`].
    fn read(&self, reading: Reading, within: Option<Duration>) -> Result<Read, Error> {
        ask(self, &Asking::read(reading), within)
    }

    /// Adds or changes an item. When no answer came, it may have been done.
    ///
    /// # Errors
    ///
    /// As [`Asks::request`].
    fn write(&self, writing: Writing, within: Option<Duration>) -> Result<Written, Error> {
        ask(self, &Asking::write(writing), within)
    }

    /// The vaults the peer lets this machine know of.
    ///
    /// # Errors
    ///
    /// As [`Asks::request`].
    fn vaults(&self, vaulting: Vaulting, within: Option<Duration>) -> Result<Vaulted, Error> {
        ask(self, &Asking::vaults(vaulting), within)
    }

    /// Removes an item. When no answer came, it may have been done.
    ///
    /// # Errors
    ///
    /// As [`Asks::request`].
    fn remove(&self, removing: Removing, within: Option<Duration>) -> Result<Written, Error> {
        ask(self, &Asking::remove(removing), within)
    }

    /// Takes, extends, gives back or tells the holds on an item. When no answer came, it may have been done.
    ///
    /// # Errors
    ///
    /// As [`Asks::request`].
    fn hold(&self, holding: Holding, within: Option<Duration>) -> Result<Held, Error> {
        ask(self, &Asking::hold(holding), within)
    }

    /// Waits for a change of the items named, at most [`WATCHED_AT_ONCE`](crate::WATCHED_AT_ONCE) whatever `wait_ms` says; done
    /// with no news when none came. `within` is to be longer than the wait.
    ///
    /// # Errors
    ///
    /// As [`Asks::request`].
    fn watch(&self, watching: Watching, within: Option<Duration>) -> Result<Watched, Error> {
        ask(self, &Asking::watch(watching), within)
    }
}

fn ask<T: FromValue>(
    peer: &(impl Asks + ?Sized),
    asking: &Asking,
    within: Option<Duration>,
) -> Result<T, Error> {
    read(&peer.request(Protocol::Secrets, &written(asking)?, within)?)
}
