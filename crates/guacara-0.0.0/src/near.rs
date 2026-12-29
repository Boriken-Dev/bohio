//! Telling the local network that this machine shares vaults, and hearing which others do (mDNS), to pair with one or to reach it
//! again where it is now.
//!
//! What is announced is a name, a port and the version of these words: no vault, no item, no id. What is heard proves nothing: a
//! machine is known by the key that pairing gave, whatever its address.

use alloc::collections::BTreeMap;
use core::net::SocketAddr;

pub use batey::near::{Announced, Change, Error, Look, MOST, Near, Network};
use sysinfo::System;

/// Why an address over another carrier is not told.
#[doc(hidden)]
pub const ONLY_TCP: &str = "the local network can be told of an address over TCP only";

/// The service that machines which share vaults announce.
pub const SERVICE: &str = "_guacara._tcp";

/// Announces that this machine shares vaults at `at`, where it listens, until what it answers is dropped. It is called by this
/// computer's own name.
///
/// # Errors
///
/// [`Error::OnlyHere`] when it listens for this computer alone; [`Error::Network`].
pub fn announce(at: SocketAddr, network: &Network) -> Result<Announced, Error> {
    let host = System::host_name().unwrap_or_default();
    batey::near::Announce {
        service: SERVICE.to_owned(),
        name: host.split('.').next().unwrap_or_default().to_owned(),
        host,
        at,
        words: BTreeMap::from([("v".to_owned(), "1".to_owned())]),
    }
    .start(network)
}

/// Listens for the machines that announce so.
///
/// # Errors
///
/// [`Error::Network`].
pub fn look(network: &Network) -> Result<Look, Error> {
    Look::start(SERVICE, network)
}
