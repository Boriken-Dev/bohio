//! A yes or no of a person's, before something is used for another program or machine.

use guacara_api::Caller;
use guacara_api::guatiao::{Schema, TryAsRef, Value};
use guacara_api::question::plain;

use crate::ask::{Ask, Asked};
use crate::guacara::Guacara;

/// The most characters of a whole question; its parts are bounded where it is put together.
pub(crate) const MAX_QUESTION: usize = 4000;

/// What a person said to a yes or no.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Confirmed {
    Yes,
    No,
    TimedOut,
    Busy,
    Nobody,
}

impl Confirmed {
    /// Why it is not a yes, for a record of the request.
    pub(crate) fn why(self) -> &'static str {
        match self {
            Self::Yes => "",
            Self::No => "the person did not allow it",
            Self::TimedOut => "nobody answered the question in time",
            Self::Busy => "another question for the same machine waits for its answer",
            Self::Nobody => "it needs a person's word and nobody can be asked",
        }
    }
}

impl Guacara {
    /// Asks the person behind `caller` a yes or no about `item` of `instance`. What is not a plain yes is a no.
    pub(crate) fn confirm(
        &self,
        caller: &Caller,
        title: String,
        instance: &str,
        item: &str,
        why: String,
    ) -> Confirmed {
        let Some(asker) = self.asker.as_ref().filter(|_| caller.attended) else {
            return Confirmed::Nobody;
        };
        let asked = asker.ask(Ask {
            title: plain(&title, MAX_QUESTION),
            wants: <bool as Schema>::schema().unwrap_or_else(|_| Value::null()),
            instance: instance.to_owned(),
            item: Some(item.to_owned()),
            why: Some(plain(&why, MAX_QUESTION)),
        });
        match asked {
            Asked::Answered(value) if TryAsRef::<bool>::try_as_ref(&value) == Some(&true) => {
                Confirmed::Yes
            }
            Asked::Nobody => Confirmed::Nobody,
            Asked::TimedOut => Confirmed::TimedOut,
            Asked::Busy => Confirmed::Busy,
            _ => Confirmed::No,
        }
    }
}
