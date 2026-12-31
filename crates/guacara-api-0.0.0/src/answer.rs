//! The answers that cross a sensitive slot as a [`Value`]: written by the provider, read back by the host.
//!
//! A request is its model, passed as it is. An answer that may hold a secret ([`Read`], [`Written`], [`Acted`],
//! [`Held`], [`Unlocked`], [`Ran`], [`Fetched`], [`Carried`], [`Filed`]) is a [`Value`] built in memory that is wiped, so the model and its text are one
//! call each way.

use guatiao::library::ProviderError;
use guatiao::{Alloc, FromValue, ToValue, Value};

use crate::error::bad_value;
use crate::hold::Held;
use crate::model::{Acted, Carried, Fetched, Filed, Ran, Read, Unlocked, Written};

/// A model that crosses a slot as a [`Value`].
pub trait Answer: ToValue + FromValue + Sized {
    /// The answer as the slot returns it: built in memory that is wiped when it is freed.
    ///
    /// # Errors
    ///
    /// When the model cannot be written as a value.
    fn to_answer(&self) -> Result<Value, ProviderError> {
        Ok(self.to_value_in(Alloc::wiping())?)
    }

    /// The model an answer holds.
    ///
    /// # Errors
    ///
    /// A bad value when the answer is not this model. The message never quotes the answer.
    fn from_answer(answer: &Value) -> Result<Self, ProviderError> {
        Self::from_value(answer)
            .map_err(|_| bad_value("the answer is not the model the slot returns"))
    }
}

impl Answer for Read {}
impl Answer for Unlocked {}
impl Answer for Written {}
impl Answer for Acted {}
impl Answer for Held {}
impl Answer for Ran {}
impl Answer for Fetched {}
impl Answer for Carried {}
impl Answer for Filed {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Field, Outcome};
    use alloc::vec;

    #[test]
    fn a_read_goes_through_a_value_and_back() {
        let read = Read::of(vec![Field::new("password", "hunter2")]);
        let answer = read.to_answer().expect("written");
        assert!(answer.is_sensitive());
        let back = Read::from_answer(&answer).expect("read");
        assert_eq!(back.outcome, Outcome::Done);
        assert_eq!(back.fields[0].name, "password");
        assert_eq!(back.fields[0].value.expose(), "hunter2");
    }

    #[test]
    fn what_is_not_the_model_is_a_bad_value_that_quotes_nothing() {
        let error = Read::from_answer(&Value::from("hunter2")).expect_err("not a read");
        assert!(error.is_bad_value());
        assert!(!error.message().contains("hunter2"));
    }
}
