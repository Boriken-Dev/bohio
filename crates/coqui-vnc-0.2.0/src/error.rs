use thiserror::Error;

use crate::event::Feature;

/// Why a connection could not go on.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum Error {
    /// The peer sent something the protocol does not allow.
    #[error("malformed data from the server: {0}")]
    Malformed(&'static str),
    /// A message type nobody here knows; its length is unknown too, so nothing after it can be read.
    #[error("unknown server message type {0}")]
    UnknownMessage(u8),
    /// An encoding nobody here knows; its length is unknown too, so nothing after it can be read.
    #[error("unknown encoding {0}")]
    UnknownEncoding(i32),
    /// The peer announced more than this side is willing to hold.
    #[error("{what} is too large: {size}")]
    TooLarge {
        /// What was announced.
        what: &'static str,
        /// The announced size, in the unit natural to it.
        size: u64,
    },
    /// The server wants nothing to do with this client, for this reason if it gave one.
    #[error("the server refused the connection{}", because(.0))]
    Refused(Option<String>),
    /// The login failed, for this reason if the server gave one.
    #[error("the server refused the login{}", because(.0))]
    LoginFailed(Option<String>),
    /// The server has no kind of security that is known and allowed here.
    #[error("the server has no security that can be used, only {offered:?}")]
    NoCommonSecurity {
        /// The numbers of those it has.
        offered: Vec<u32>,
        /// Whether one of them is TLS without a certificate, which is not used here.
        anonymous_tls: bool,
    },
    /// TLS failed.
    #[error("the encrypted connection failed: {0}")]
    Tls(String),
    /// The program did not answer a question of the login.
    #[error("the login was given up")]
    Declined,
    /// The login is not complete.
    #[error("the login is not complete")]
    NotLoggedIn,
    /// The server closed the connection.
    #[error("the server closed the connection")]
    Closed,
    /// The server took too long to answer.
    #[error("the server did not answer in time")]
    TimedOut,
    /// The stream failed.
    #[error("the connection failed: {0}")]
    Io(#[from] std::io::Error),
    /// The server has not said that it can do this.
    #[error("the server cannot do this: {0:?}")]
    Unsupported(Feature),
    /// The session failed earlier; the first error said why.
    #[error("the session has already failed")]
    Ended,
}

fn because(reason: &Option<String>) -> String {
    reason
        .as_ref()
        .map(|reason| format!(": {reason}"))
        .unwrap_or_default()
}
