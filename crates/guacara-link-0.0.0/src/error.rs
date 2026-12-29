//! What stops a link. No message holds a secret, a key or a PIN.

use core::fmt;

/// Why a link was not made or did not answer.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// This machine's identity, or the place it is kept in, could not be used.
    Identity {
        /// What failed.
        why: String,
    },
    /// A text that is no address, or none of a carrier this build has.
    Address {
        /// What is wrong with it.
        why: String,
    },
    /// An address could not be listened on.
    Listen {
        /// The address and what failed.
        why: String,
    },
    /// The peer cannot be reached, or the link ended before it answered.
    Unreachable {
        /// What failed.
        why: String,
    },
    /// The other end did not prove the key it was paired with, or is not a peer that may connect.
    NotProven {
        /// What failed.
        why: String,
    },
    /// The peer refused the request before reading it: it grants nothing of that protocol.
    Refused {
        /// The peer's words.
        why: String,
    },
    /// The peer did not answer in time.
    TimedOut,
    /// A message is too long or is not what its protocol says.
    Message {
        /// What was wrong with it.
        why: String,
    },
    /// Two machines were not paired.
    Pairing {
        /// What failed.
        why: String,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Identity { why } => write!(f, "this machine's identity: {why}"),
            Self::Address { why } => write!(f, "the address: {why}"),
            Self::Listen { why } => write!(f, "cannot listen on {why}"),
            Self::Unreachable { why } => write!(f, "the peer is unreachable: {why}"),
            Self::NotProven { why } => write!(f, "the peer did not prove its key: {why}"),
            Self::Refused { why } => write!(f, "the peer refused: {why}"),
            Self::TimedOut => f.write_str("the peer did not answer in time"),
            Self::Message { why } => write!(f, "a message: {why}"),
            Self::Pairing { why } => write!(f, "not paired: {why}"),
        }
    }
}

impl core::error::Error for Error {}
