//! A provider's faults, by status. What is not a fault (missing, locked, waiting) is an
//! [`Outcome`](crate::Outcome), never one of these. A message names a field or a setting and never holds a value.

use guatiao::Status;
use guatiao::library::ProviderError;

/// The provider does not do what was asked.
#[must_use]
pub fn unsupported(why: impl AsRef<str>) -> ProviderError {
    ProviderError::new(Status::GUATIAO_ERR_UNSUPPORTED, why.as_ref())
}

/// A name, a field or a setting the provider cannot use.
#[must_use]
pub fn bad_value(why: impl AsRef<str>) -> ProviderError {
    ProviderError::new(Status::GUATIAO_ERR_BAD_VALUE, why.as_ref())
}

/// Something failed that the provider did not expect: a program that crashed, an answer it could not read.
#[must_use]
pub fn internal(why: impl AsRef<str>) -> ProviderError {
    ProviderError::new(Status::GUATIAO_ERR_INTERNAL, why.as_ref())
}

/// Whether `error` says the provider does not do what was asked.
#[must_use]
pub fn is_unsupported(error: &ProviderError) -> bool {
    error.status == Status::GUATIAO_ERR_UNSUPPORTED
}

/// A host's fault for [`Host::fetch`](crate::Host::fetch): the server could not be reached (no route, no name, a
/// refused connection, a certificate the host does not trust). Its status is `GUATIAO_ERR_GONE`. A provider may show
/// `why` to a person after words of its own: it says which of these it was, and quotes nothing the server sent.
#[must_use]
pub fn unreachable(why: impl AsRef<str>) -> ProviderError {
    ProviderError::new(Status::GUATIAO_ERR_GONE, why.as_ref())
}

/// A host's fault for [`Host::fetch`](crate::Host::fetch): the exchange passed `Fetch::timeout_ms`. Its status is
/// `GUATIAO_ERR_BUSY`.
#[must_use]
pub fn timed_out(why: impl AsRef<str>) -> ProviderError {
    ProviderError::new(Status::GUATIAO_ERR_BUSY, why.as_ref())
}

/// A host's fault for [`Host::fetch`](crate::Host::fetch): the answer passed `Fetch::max_response_bytes`. Its status
/// is `GUATIAO_ERR_REFUSED`.
#[must_use]
pub fn too_large(why: impl AsRef<str>) -> ProviderError {
    ProviderError::new(Status::GUATIAO_ERR_REFUSED, why.as_ref())
}

/// Whether `error` says the server could not be reached.
#[must_use]
pub fn is_unreachable(error: &ProviderError) -> bool {
    error.status == Status::GUATIAO_ERR_GONE
}

/// Whether `error` says the exchange passed its time limit.
#[must_use]
pub fn is_timed_out(error: &ProviderError) -> bool {
    error.status == Status::GUATIAO_ERR_BUSY
}

/// Whether `error` says the answer passed its size limit.
#[must_use]
pub fn is_too_large(error: &ProviderError) -> bool {
    error.status == Status::GUATIAO_ERR_REFUSED
}
