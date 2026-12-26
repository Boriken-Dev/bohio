//! A value the protocol carries and does not read.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::{Error, decode, encode};

/// A CBOR document inside a message, as a byte string: what it holds is agreed between those who write and read it, and
/// the protocol only passes it on. Its `Debug` says how long it is and nothing of what it holds.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Document(#[serde(with = "crate::codec::bytes")] Vec<u8>);

impl Document {
    /// The document that holds `value`.
    ///
    /// # Errors
    ///
    /// [`Error::Encode`] when the value cannot be written.
    pub fn of<T: Serialize>(value: &T) -> Result<Self, Error> {
        encode(value).map(Self)
    }

    /// What it holds, as a `T`.
    ///
    /// # Errors
    ///
    /// [`Error::Decode`] when it is not a `T`.
    pub fn read<T: DeserializeOwned>(&self) -> Result<T, Error> {
        decode(&self.0)
    }
}

impl core::fmt::Debug for Document {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "Document({} bytes)", self.0.len())
    }
}
