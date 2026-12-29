//! What can go wrong.

/// Why something did not work. None of them names the controller or repeats a secret.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The controller sent what it should not have, or nothing where it had to.
    #[error("the controller broke the protocol: {0}")]
    Protocol(String),
    /// The controller let nobody in.
    #[error("the login failed: {0}")]
    Auth(String),
    /// A request to its web pages failed.
    #[error("the web request failed: {0}")]
    Http(String),
    /// An answer of its web pages could not be read.
    #[error("the answer cannot be read: {0}")]
    Parse(String),
    /// There is no connection to somebody who is trusted.
    #[error("the encryption failed: {0}")]
    Tls(String),
    /// Every web session, console or virtual medium is taken. One that was left without a goodbye may stay so until it is
    /// ended, as [`Session::reclaim_oem_sessions`](crate::Session::reclaim_oem_sessions) does.
    #[error("the controller has no free session: {0}")]
    SessionsExhausted(String),
    /// The controller closed the connection.
    #[error("the controller closed the connection")]
    Closed,
    /// The desktop in the console failed.
    #[error("the desktop failed: {0}")]
    Vnc(#[from] coqui_vnc::Error),
    /// The connection failed.
    #[error("the connection failed: {0}")]
    Io(#[from] std::io::Error),
}

/// What this crate's functions return.
pub type Result<T> = std::result::Result<T, Error>;

impl From<reqwest::Error> for Error {
    fn from(why: reqwest::Error) -> Self {
        let path = why.url().map(|url| url.path().to_owned());
        // The innermost reason says what happened; the others say that sending failed.
        let why = why.without_url();
        let mut reason: &dyn std::error::Error = &why;
        while let Some(inner) = reason.source() {
            reason = inner;
        }
        Self::Http(match path {
            Some(path) => format!("{reason} at {path}"),
            None => reason.to_string(),
        })
    }
}
