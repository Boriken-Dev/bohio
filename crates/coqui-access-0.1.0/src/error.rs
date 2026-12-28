//! The refusals providers and hosts agree on, as [`ProviderError`]s.
//!
//! The status is what the host acts on; the message is for a person and never contains a
//! credential.

use guatiao::Status;
use guatiao::library::ProviderError;

/// What a directory answers when one lookup finds more than one account (a filter that
/// matches two): a matcher refuses the sign-in rather than choose. A `bad_value` carrying
/// [`AMBIGUOUS`], so no kind has to change for it.
pub fn ambiguous() -> ProviderError {
    ProviderError::new(Status::GUATIAO_ERR_BAD_VALUE, AMBIGUOUS)
}

/// What a provider answers when it will not take another pending ceremony from a source: a
/// `bad_value` carrying [`BUSY`], so no kind has to change for it. The caller may try again
/// later.
pub fn busy() -> ProviderError {
    ProviderError::new(Status::GUATIAO_ERR_BAD_VALUE, BUSY)
}

/// The message of [`busy`].
pub const BUSY: &str = "BUSY";

/// Whether `error` is [`busy`].
pub fn is_busy(error: &ProviderError) -> bool {
    error.status == Status::GUATIAO_ERR_BAD_VALUE && error.message() == BUSY
}

/// The message of [`ambiguous`].
pub const AMBIGUOUS: &str = "the lookup finds more than one account";

/// Whether `error` is [`ambiguous`].
pub fn is_ambiguous(error: &ProviderError) -> bool {
    error.status == Status::GUATIAO_ERR_BAD_VALUE && error.message() == AMBIGUOUS
}

/// What a provider answers when a put meant to make an account ([`PutIntent::Create`]) names
/// one that is already there: a `bad_value` carrying [`TAKEN`], so no kind has to change for
/// it. Nothing of the account that holds the name is changed.
///
/// [`PutIntent::Create`]: crate::PutIntent::Create
pub fn taken() -> ProviderError {
    ProviderError::new(Status::GUATIAO_ERR_BAD_VALUE, TAKEN)
}

/// The message of [`taken`].
pub const TAKEN: &str = "the name is taken";

/// Whether `error` is [`taken`].
pub fn is_taken(error: &ProviderError) -> bool {
    error.status == Status::GUATIAO_ERR_BAD_VALUE && error.message() == TAKEN
}

/// What a provider answers when another account already holds the credential, or a `claim`
/// names a record owned by someone else: a `bad_value` carrying [`OTHERS`].
pub fn others() -> ProviderError {
    ProviderError::new(Status::GUATIAO_ERR_BAD_VALUE, OTHERS)
}

/// The message of [`others`].
pub const OTHERS: &str = "somebody else holds that";

/// Whether `error` is [`others`].
pub fn is_others(error: &ProviderError) -> bool {
    error.status == Status::GUATIAO_ERR_BAD_VALUE && error.message() == OTHERS
}

/// What a provider answers when an account already holds as many credentials as it allows:
/// a `bad_value` carrying [`FULL`].
pub fn full() -> ProviderError {
    ProviderError::new(Status::GUATIAO_ERR_BAD_VALUE, FULL)
}

/// The message of [`full`].
pub const FULL: &str = "the account holds as many credentials as allowed";

/// Whether `error` is [`full`].
pub fn is_full(error: &ProviderError) -> bool {
    error.status == Status::GUATIAO_ERR_BAD_VALUE && error.message() == FULL
}

/// What a provider answers when an administrator disabled the record and an enrolment of the
/// same owner (or without an owner) tries to add or replace a credential: a `bad_value`
/// carrying [`DISABLED`].
pub fn disabled() -> ProviderError {
    ProviderError::new(Status::GUATIAO_ERR_BAD_VALUE, DISABLED)
}

/// The message of [`disabled`].
pub const DISABLED: &str = "the account is disabled";

/// Whether `error` is [`disabled`].
pub fn is_disabled(error: &ProviderError) -> bool {
    error.status == Status::GUATIAO_ERR_BAD_VALUE && error.message() == DISABLED
}

/// What a provider answers when enrolling with an `owner` meets a record that names none, or
/// enrolling without an `owner` meets a record that has one: a `bad_value` carrying
/// [`UNOWNED`].
pub fn unowned() -> ProviderError {
    ProviderError::new(Status::GUATIAO_ERR_BAD_VALUE, UNOWNED)
}

/// The message of [`unowned`].
pub const UNOWNED: &str = "the record's ownership does not match";

/// Whether `error` is [`unowned`].
pub fn is_unowned(error: &ProviderError) -> bool {
    error.status == Status::GUATIAO_ERR_BAD_VALUE && error.message() == UNOWNED
}

/// What a provider answers when a kept record cannot be read and may hold the credential or
/// account asked for: an internal error carrying [`UNREADABLE`].
pub fn unreadable() -> ProviderError {
    ProviderError::new(Status::GUATIAO_ERR_INTERNAL, UNREADABLE)
}

/// The message of [`unreadable`].
pub const UNREADABLE: &str = "a record cannot be read";

/// Whether `error` is [`unreadable`].
pub fn is_unreadable(error: &ProviderError) -> bool {
    error.status == Status::GUATIAO_ERR_INTERNAL && error.message() == UNREADABLE
}
