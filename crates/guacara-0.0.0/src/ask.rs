//! The host's callback for a person. The library never prompts: with no [`Asker`], or a caller nobody sits behind, a
//! locked instance answers `Locked` with `needs_person` and the call returns at once.

use guacara_api::guatiao::Value;

/// What the library wants from a person.
#[derive(Debug)]
#[non_exhaustive]
pub struct Ask {
    /// A line for the person: what is being unlocked. What an item, a provider or another program says in it and in
    /// `why` has no control or format character and is cut when long ([`guacara_api::question`]).
    pub title: String,
    /// A Guatiao schema of what is wanted: a sensitive string for a secret, an object for a form, a boolean for a yes
    /// or no.
    pub wants: Value,
    /// The instance it is for.
    pub instance: String,
    /// The id of the item it is for, when it is for one: as it is stored, not made fit to be shown.
    pub item: Option<String>,
    /// Why the provider says it is locked, when it said.
    pub why: Option<String>,
}

/// What the person did.
#[derive(Debug)]
#[non_exhaustive]
pub enum Asked {
    /// They answered. The value is sensitive: text for a secret, an object for a form. To a yes or no, only `true` is
    /// a yes.
    Answered(Value),
    /// They chose not to answer.
    Declined,
    /// They closed the question.
    Cancelled,
    /// They did not answer in time.
    TimedOut,
    /// They were not asked: whoever this is for has a question waiting already.
    Busy,
    /// Nobody could be asked.
    Nobody,
}

/// The host's way to ask a person. Called from the thread that called the library, which waits for the answer.
pub trait Asker: Send + Sync {
    /// Asks, and answers one of [`Asked`]. Never to be called for a caller that is not attended.
    fn ask(&self, ask: Ask) -> Asked;
}
