//! A reference: the text a configuration file or a record keeps in a secret's place.
//!
//! `secret:<instance>/<item>#<field>`: the instance is a name the host's settings give a provider, the item is
//! that provider's id for it, the field is one of the item's. The field may be left out, which names the item.
//! Each part is percent-encoded, so an item's id may hold any character. A reference holds no secret and is safe
//! to print.

use alloc::borrow::ToOwned;
use alloc::string::String;
use core::fmt;
use core::str::FromStr;

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};

/// The scheme every reference begins with.
pub const SCHEME: &str = "secret";

/// What stays as written in a part: letters, digits and `-._~`.
const PART: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

/// Where one secret is: an instance, an item there, and a field of it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Reference {
    instance: String,
    item: String,
    field: Option<String>,
}

impl Reference {
    /// The item `item` of `instance`.
    ///
    /// # Errors
    ///
    /// When either is empty.
    pub fn new(
        instance: impl Into<String>,
        item: impl Into<String>,
    ) -> Result<Self, ReferenceError> {
        let (instance, item) = (instance.into(), item.into());
        if instance.is_empty() {
            return Err(ReferenceError::NoInstance);
        }
        if item.is_empty() {
            return Err(ReferenceError::NoItem);
        }
        Ok(Self {
            instance,
            item,
            field: None,
        })
    }

    /// This, naming the field `field`.
    ///
    /// # Errors
    ///
    /// When `field` is empty.
    pub fn with_field(mut self, field: impl Into<String>) -> Result<Self, ReferenceError> {
        let field = field.into();
        if field.is_empty() {
            return Err(ReferenceError::EmptyField);
        }
        self.field = Some(field);
        Ok(self)
    }

    /// The instance: a name the host's settings give a provider.
    #[must_use]
    pub fn instance(&self) -> &str {
        &self.instance
    }

    /// The item, as its provider calls it.
    #[must_use]
    pub fn item(&self) -> &str {
        &self.item
    }

    /// The field, when one is named.
    #[must_use]
    pub fn field(&self) -> Option<&str> {
        self.field.as_deref()
    }
}

impl fmt::Display for Reference {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{SCHEME}:{}/{}",
            utf8_percent_encode(&self.instance, PART),
            utf8_percent_encode(&self.item, PART)
        )?;
        match &self.field {
            Some(field) => write!(f, "#{}", utf8_percent_encode(field, PART)),
            None => Ok(()),
        }
    }
}

impl FromStr for Reference {
    type Err = ReferenceError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let rest = text
            .strip_prefix(SCHEME)
            .and_then(|rest| rest.strip_prefix(':'))
            .ok_or(ReferenceError::NoScheme)?;
        let (path, field) = match rest.split_once('#') {
            Some((path, field)) => (path, Some(field)),
            None => (rest, None),
        };
        let (instance, item) = path.split_once('/').ok_or(ReferenceError::NoItem)?;
        let reference = Self::new(decode(instance)?, decode(item)?)?;
        match field {
            Some(field) => reference.with_field(decode(field)?),
            None => Ok(reference),
        }
    }
}

fn decode(part: &str) -> Result<String, ReferenceError> {
    percent_decode_str(part)
        .decode_utf8()
        .map(|text| text.as_ref().to_owned())
        .map_err(|_| ReferenceError::NotText)
}

/// Why text is not a reference. It never quotes the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ReferenceError {
    /// It does not begin with `secret:`.
    NoScheme,
    /// No instance is named before the `/`.
    NoInstance,
    /// No item is named after the `/`.
    NoItem,
    /// A `#` is followed by nothing.
    EmptyField,
    /// A percent-encoded part is not UTF-8.
    NotText,
}

impl fmt::Display for ReferenceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NoScheme => "a reference begins with `secret:`",
            Self::NoInstance => "a reference names an instance before its `/`",
            Self::NoItem => "a reference names an item after its `/`",
            Self::EmptyField => "a reference's `#` is followed by a field",
            Self::NotText => "a part of the reference is not UTF-8 once decoded",
        })
    }
}

impl core::error::Error for ReferenceError {}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;

    #[test]
    fn a_reference_prints_as_it_parses() {
        for text in [
            "secret:work/github",
            "secret:work/github#token",
            "secret:os/Work%3A%20staging%20key#pass%2Fword",
        ] {
            let reference: Reference = text.parse().expect("a reference");
            assert_eq!(reference.to_string(), text);
        }
    }

    #[test]
    fn an_item_may_hold_any_character() {
        let reference = Reference::new("os", "a/b#c d")
            .and_then(|reference| reference.with_field("é"))
            .expect("made");
        let again: Reference = reference.to_string().parse().expect("parsed");
        assert_eq!(again, reference);
        assert_eq!(again.item(), "a/b#c d");
        assert_eq!(again.field(), Some("é"));
    }

    #[test]
    fn what_is_not_a_reference_says_why() {
        let why = |text: &str| text.parse::<Reference>().expect_err("refused");
        assert_eq!(why("work/github"), ReferenceError::NoScheme);
        assert_eq!(why("secret:github"), ReferenceError::NoItem);
        assert_eq!(why("secret:/github"), ReferenceError::NoInstance);
        assert_eq!(why("secret:work/"), ReferenceError::NoItem);
        assert_eq!(why("secret:work/github#"), ReferenceError::EmptyField);
        assert_eq!(why("secret:work/%ff"), ReferenceError::NotText);
    }
}
