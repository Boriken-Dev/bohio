// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Why a request to the server failed, and what the host is told of it.

use bohio_api::guatiao::Status;
use bohio_api::guatiao::library::ProviderError;
use bohio_api::unavailable;
use psrp_rs::PsrpError;

#[derive(Debug, Clone, thiserror::Error)]
pub(crate) enum Failure {
    /// Nothing was reached, or the connection broke.
    #[error("{0}")]
    Unreachable(String),
    /// The server did not answer in time.
    #[error("{0}")]
    Late(String),
    /// The account was turned down: never tried again.
    #[error("{0}")]
    Refused(String),
    /// The domain controller turned down the password or the account.
    #[error("{0}")]
    Credentials(String),
    /// The server refused what proves the password, and said no more.
    #[error("{0}")]
    TurnedDown(String),
    /// The server said something that is not WinRM as it is written down.
    #[error("{0}")]
    Protocol(String),
    /// A SOAP fault of the server.
    #[error("the server answered {code}: {reason}")]
    Fault { code: String, reason: String },
}

impl Failure {
    /// The fault of a wait that brought nothing: it is asked again.
    pub(crate) fn timed_out(&self) -> bool {
        matches!(self, Self::Fault { code, .. } if code.ends_with("TimedOut"))
    }

    pub(crate) fn provider(&self) -> ProviderError {
        let text = self.to_string();
        match self {
            Self::Unreachable(_) | Self::Late(_) => unavailable(&text),
            Self::Refused(_) | Self::Credentials(_) | Self::TurnedDown(_) => {
                ProviderError::new(Status::GUATIAO_ERR_REFUSED, &text)
            }
            Self::Fault { code, .. } if code.ends_with("AccessDenied") => {
                ProviderError::new(Status::GUATIAO_ERR_REFUSED, &text)
            }
            Self::Protocol(_) | Self::Fault { .. } => {
                ProviderError::new(Status::GUATIAO_ERR_INTERNAL, &text)
            }
        }
    }
}

impl From<Failure> for PsrpError {
    fn from(failure: Failure) -> Self {
        PsrpError::Protocol(failure.to_string())
    }
}
