//! A git repository of the host on a `bohio-git/1` stream.
//!
//! The open's metadata is a CBOR [`GitRequest`]. The host starts its own git with that service on that repository; from there
//! on the frames are those of `bohio-exec/1` ([`crate::exec`]), and what they carry is git's own pack protocol.

use serde::{Deserialize, Serialize};

use crate::error::Error;
use crate::{decode, encode};

/// The newest version of git's wire protocol a request may ask for.
pub const MAX_VERSION: u8 = 2;

/// Which side of a transfer the host is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum Service {
    /// The host sends: a clone or a fetch.
    UploadPack,
    /// The host receives: a push.
    ReceivePack,
}

impl Service {
    /// The name git has for it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::UploadPack => "upload-pack",
            Self::ReceivePack => "receive-pack",
        }
    }

    /// The service git calls `name`, with or without `git-` before it.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        match name.strip_prefix("git-").unwrap_or(name) {
            "upload-pack" => Some(Self::UploadPack),
            "receive-pack" => Some(Self::ReceivePack),
            _ => None,
        }
    }
}

/// The open's metadata of `bohio-git/1`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitRequest {
    /// What the host does.
    pub service: Service,
    /// The repository, in the host's own path text. A relative one is taken from the folders the peer's grant names.
    pub path: String,
    /// The version of git's protocol the client speaks, `0` to [`MAX_VERSION`]; git's own choice when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<u8>,
}

impl GitRequest {
    /// A request for `service` on the repository at `path`.
    pub fn new(service: Service, path: impl Into<String>) -> Self {
        Self {
            service,
            path: path.into(),
            version: None,
        }
    }

    /// The open's metadata.
    ///
    /// # Errors
    ///
    /// [`Error::Encode`] when the request cannot be written.
    pub fn to_metadata(&self) -> Result<Vec<u8>, Error> {
        encode(self)
    }

    /// Reads a request from an open's metadata.
    ///
    /// # Errors
    ///
    /// [`Error::Decode`] when the bytes are not a request.
    pub fn from_metadata(metadata: &[u8]) -> Result<Self, Error> {
        decode(metadata)
    }
}
