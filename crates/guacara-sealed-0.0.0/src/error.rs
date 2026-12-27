//! Why a sealed file could not be made, opened, read or written.

use core::fmt;
use std::io;

/// Why an operation on a sealed file did not happen. No variant holds a key, a password or any of the payload.
///
/// Before a slot has opened, a wrong secret and a damaged slot are the same [`Error::Refused`]: telling them apart
/// would need the key. Once a slot has opened, a header or payload that does not verify is [`Error::Damaged`].
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// The file or its lock could not be read or written.
    Io(io::Error),
    /// The file does not begin with the sealed file's magic bytes.
    NotSealed,
    /// The file's format version or cipher is one this build does not read.
    Unsupported,
    /// The header's shape is wrong; `what` names the part.
    Malformed {
        /// The part of the header that is wrong.
        what: &'static str,
    },
    /// A password slot's Argon2id cost is under the floor or over the ceiling this build accepts.
    Cost,
    /// No slot of the kind tried opens with the secret given.
    Refused,
    /// A slot opened, but the header's code or the payload does not verify: the file was altered.
    Damaged,
    /// The file was written by another writer since this one read it: read it again, then write.
    Changed,
    /// The file at the path is another sealed file now (it was re-keyed or replaced): open and unlock it again.
    Replaced,
    /// The file at the path is an older state of this one: its counter is under the one verified here, so an older
    /// copy was put back. It is not accepted; open the file again to take what is there.
    RolledBack,
    /// Another writer held the file's lock for the whole time limit.
    Busy,
    /// Something is already at the path given to [`crate::create`].
    Exists,
    /// The file has no slot with that id, or none of the kind the operation needs.
    NoSlot,
    /// The operation would leave the file with no slot.
    LastSlot,
    /// The file already holds the most slots it may.
    TooManySlots,
    /// The payload is larger than [`crate::MAX_PAYLOAD`].
    TooLarge,
    /// An argument is not one the operation takes; `what` names it.
    Argument {
        /// The argument that is wrong.
        what: &'static str,
    },
    /// The system's random source failed.
    Random,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(_) => f.write_str("the sealed file could not be read or written"),
            Self::NotSealed => f.write_str("the file is not a sealed file"),
            Self::Unsupported => {
                f.write_str("the sealed file's version or cipher is not supported")
            }
            Self::Malformed { what } => write!(f, "the sealed file's header is malformed: {what}"),
            Self::Cost => {
                f.write_str("a slot's key derivation cost is outside the accepted bounds")
            }
            Self::Refused => f.write_str("no slot opens with the secret given"),
            Self::Damaged => f.write_str("the sealed file does not verify"),
            Self::Changed => {
                f.write_str("the sealed file was written by another writer since it was read")
            }
            Self::Replaced => f.write_str("the sealed file at the path is another file now"),
            Self::RolledBack => {
                f.write_str("the sealed file at the path is older than the one opened here")
            }
            Self::Busy => f.write_str("the sealed file is locked by another writer"),
            Self::Exists => f.write_str("something is already at the path"),
            Self::NoSlot => f.write_str("no such slot"),
            Self::LastSlot => f.write_str("the last slot cannot be removed"),
            Self::TooManySlots => f.write_str("the sealed file holds the most slots it may"),
            Self::TooLarge => f.write_str("the payload is larger than a sealed file holds"),
            Self::Argument { what } => write!(f, "{what} is not accepted"),
            Self::Random => f.write_str("the system's random source failed"),
        }
    }
}

impl core::error::Error for Error {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}
