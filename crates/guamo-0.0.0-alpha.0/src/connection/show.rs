// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Showing and saving: two operations. Shown, a hidden value has a marker and the text is never
//! read back; saved, the secrets are taken out and handed beside the text, by key.

use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;
use core::ops::Range;

use super::{ConnectionString, Opt, Shape};
use crate::dialect::{Dialect, OptionKind};
use crate::error::Error;
use crate::percent;

/// What a shown connection string puts for a hidden value. A string with it where a password
/// or an option value would be does not parse.
pub const HIDDEN: &str = "***";

/// Whether `key` is `password` however it is spelled (its letter case; the escapes are decoded
/// before this is asked).
pub(crate) fn is_password(key: &str) -> bool {
    key.eq_ignore_ascii_case("password")
}

impl ConnectionString {
    /// The text with every secret behind [`HIDDEN`]: the password, an option the dialect
    /// declares secret, `password` however it is written, a value the dialect finds in a rest it
    /// owns, and every option the dialect does not declare unless `vouched` answers `true` for
    /// its key (as [`Pair::key`](super::Pair::key) reads it). The user, the hosts, the path, the
    /// keys and the fragment are shown.
    ///
    /// `Display` is `shown(|_| false)`.
    #[must_use]
    pub fn shown(&self, vouched: impl Fn(&str) -> bool) -> String {
        let mut edits: Vec<(Range<usize>, Cow<'_, str>)> = Vec::new();
        match &self.shape {
            Shape::Rest { hidden } => {
                let start = self.scheme_end + 1;
                for value in hidden {
                    let range = value.range();
                    edits.push((
                        start + range.start..start + range.end,
                        Cow::Borrowed(HIDDEN),
                    ));
                }
            }
            Shape::Hier {
                authority, options, ..
            } => {
                if let Some(password) = authority.as_ref().and_then(|found| found.password.clone())
                {
                    edits.push((password, Cow::Borrowed(HIDDEN)));
                }
                for option in options {
                    if let Some(value) = &option.value {
                        if self.hides(option, &vouched) {
                            edits.push((value.clone(), Cow::Borrowed(HIDDEN)));
                        }
                    }
                }
            }
        }
        splice(&self.text, edits)
    }

    /// The text without its secrets, and beside it each value taken out, by its place.
    ///
    /// What [`shown`](Self::shown) hides is taken: the password (the user stays), each hidden
    /// option with its key (the other options keep their order), each value the dialect finds in
    /// a rest it owns (its key stays, with an empty value). No marker is written, so the saved
    /// text parses, and [`restore`](Self::restore) puts the values back.
    #[must_use]
    pub fn saved(&self, vouched: impl Fn(&str) -> bool) -> Saved {
        let mut edits: Vec<(Range<usize>, Cow<'_, str>)> = Vec::new();
        let mut taken = Vec::new();
        match &self.shape {
            Shape::Rest { hidden } => {
                let start = self.scheme_end + 1;
                for value in hidden {
                    let range = value.range();
                    let range = start + range.start..start + range.end;
                    taken.push(Taken::new(
                        Place::Rest(value.key().into()),
                        &self.text[range.clone()],
                    ));
                    edits.push((range, Cow::Borrowed("")));
                }
            }
            Shape::Hier {
                hier,
                authority,
                options,
                ..
            } => {
                if let Some(found) = authority {
                    if let (Some(user), Some(password)) = (&found.user, &found.password) {
                        taken.push(Taken::new(
                            Place::Password,
                            &percent::decoded(&self.text[password.clone()], false),
                        ));
                        let cut = if user.is_empty() {
                            user.start..found.hosts.start
                        } else {
                            password.start - 1..password.end
                        };
                        edits.push((cut, Cow::Borrowed("")));
                    }
                }
                if let Some(query) = &hier.query {
                    let hidden: Vec<&Opt> = options
                        .iter()
                        .filter(|option| option.value.is_some() && self.hides(option, &vouched))
                        .collect();
                    if !hidden.is_empty() {
                        for option in &hidden {
                            let pair = self.pair(option);
                            let value = pair.value().unwrap_or_default();
                            taken.push(Taken::new(Place::Option(pair.key().into()), value));
                        }
                        let mut kept: Vec<&str> = Vec::new();
                        let mut from = query.start;
                        for written in self.text[query.clone()].split('&') {
                            let pair = from..from + written.len();
                            from = pair.end + 1;
                            if !hidden.iter().any(|option| option.pair == pair) {
                                kept.push(written);
                            }
                        }
                        let kept = kept.join("&");
                        edits.push(if kept.is_empty() {
                            // The `?` goes too, so no empty query is left where options were.
                            (query.start - 1..query.end, Cow::Borrowed(""))
                        } else {
                            (query.clone(), Cow::Owned(kept))
                        });
                    }
                }
            }
        }
        Saved {
            text: splice(&self.text, edits),
            taken,
        }
    }

    /// The connection string `text` (a [`Saved::text`]) with the values `taken` put back:
    /// the password into the user information, each option at the end of the query, each value
    /// of a rest the dialect owns where the dialect finds its key.
    ///
    /// # Errors
    ///
    /// What [`parse`](Self::parse) refuses, of `text` or of the result, and [`Error::NoPlace`]
    /// for a password where the address has no authority or a rest value whose key the dialect
    /// does not find.
    pub fn restore(text: &str, taken: &[Taken], dialect: &dyn Dialect) -> Result<Self, Error> {
        let saved = Self::parse(text, dialect)?;
        let mut edits: Vec<(Range<usize>, Cow<'_, str>)> = Vec::new();
        match &saved.shape {
            Shape::Rest { .. } => {
                let start = saved.scheme_end + 1;
                let mut places = dialect.hidden_in_rest(saved.rest());
                for each in taken {
                    let Place::Rest(key) = &each.place else {
                        return Err(Error::NoPlace);
                    };
                    let found = places
                        .iter()
                        .position(|value| value.key() == key)
                        .ok_or(Error::NoPlace)?;
                    let range = places.remove(found).range();
                    edits.push((
                        start + range.start..start + range.end,
                        Cow::Borrowed(&each.value),
                    ));
                }
            }
            Shape::Hier {
                hier, authority, ..
            } => {
                let mut appended = String::new();
                for each in taken {
                    match &each.place {
                        Place::Password => {
                            let found = authority.as_ref().ok_or(Error::NoPlace)?;
                            let mut written = String::from(":");
                            percent::encode_userinfo(&mut written, &each.value);
                            match (&found.user, &found.password) {
                                (_, Some(password)) => {
                                    edits.push((
                                        password.start - 1..password.end,
                                        Cow::Owned(written),
                                    ));
                                }
                                (Some(user), None) => {
                                    edits.push((user.end..user.end, Cow::Owned(written)))
                                }
                                (None, None) => {
                                    written.push('@');
                                    let at = found.hosts.start;
                                    edits.push((at..at, Cow::Owned(written)));
                                }
                            }
                        }
                        Place::Option(key) => {
                            if !appended.is_empty()
                                || hier.query.as_ref().is_some_and(|query| !query.is_empty())
                            {
                                appended.push('&');
                            }
                            percent::encode_query(&mut appended, key);
                            appended.push('=');
                            percent::encode_query(&mut appended, &each.value);
                        }
                        Place::Rest(_) => return Err(Error::NoPlace),
                    }
                }
                if !appended.is_empty() {
                    let at = hier.query.as_ref().map_or(hier.path.end, |query| query.end);
                    if hier.query.is_none() {
                        appended.insert(0, '?');
                    }
                    edits.push((at..at, Cow::Owned(appended)));
                }
            }
        }
        Self::parse(&splice(&saved.text, edits), dialect)
    }

    pub(super) fn hides(&self, option: &Opt, vouched: &impl Fn(&str) -> bool) -> bool {
        let pair = self.pair(option);
        is_password(pair.key())
            || match option.kind {
                OptionKind::Secret => true,
                OptionKind::Plain => false,
                _ => !vouched(pair.key()),
            }
    }
}

/// `text` with each range replaced. A range that overlaps the one before it adds to what that
/// one replaces: a dialect's ranges may overlap, and nothing of either is shown.
fn splice(text: &str, mut edits: Vec<(Range<usize>, Cow<'_, str>)>) -> String {
    edits.sort_by_key(|(range, _)| (range.start, range.end));
    let mut out = String::with_capacity(text.len());
    let mut from = 0;
    for (range, replacement) in edits {
        if range.start < from {
            from = from.max(range.end);
            continue;
        }
        out.push_str(&text[from..range.start]);
        out.push_str(&replacement);
        from = range.end;
    }
    out.push_str(&text[from..]);
    out
}

/// The text with every value hidden that is not declared safe: [`ConnectionString::shown`] with
/// no key vouched for.
impl fmt::Display for ConnectionString {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.shown(|_| false))
    }
}

/// The shown text, as `ConnectionString("…")`.
impl fmt::Debug for ConnectionString {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("ConnectionString")
            .field(&self.shown(|_| false))
            .finish()
    }
}

/// A connection string saved: its text without secrets, and the values taken out of it.
#[derive(Clone, PartialEq, Eq)]
pub struct Saved {
    text: String,
    taken: Vec<Taken>,
}

impl Saved {
    /// The text without its secrets. It parses, and holds no marker.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The values taken out, in the order of the text.
    #[must_use]
    pub fn taken(&self) -> &[Taken] {
        &self.taken
    }

    /// The text and the values taken out.
    #[must_use]
    pub fn into_parts(self) -> (String, Vec<Taken>) {
        (self.text, self.taken)
    }
}

/// Shows the text and where each value was taken from; no value.
impl fmt::Debug for Saved {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Saved")
            .field("text", &self.text)
            .field("taken", &self.taken)
            .finish()
    }
}

/// One value taken out of a connection string, and its place.
#[derive(Clone, PartialEq, Eq)]
pub struct Taken {
    place: Place,
    value: String,
}

impl Taken {
    /// The value `value` of the place `place`, to give to [`ConnectionString::restore`].
    #[must_use]
    pub fn new(place: Place, value: &str) -> Self {
        Self {
            place,
            value: value.into(),
        }
    }

    /// Where the value was.
    #[must_use]
    pub fn place(&self) -> &Place {
        &self.place
    }

    /// The value: decoded for a password and an option, as written for a rest value.
    #[must_use]
    pub fn value(&self) -> &str {
        &self.value
    }
}

/// Shows the place, never the value.
impl fmt::Debug for Taken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Taken")
            .field("place", &self.place)
            .field("value", &HIDDEN)
            .finish()
    }
}

/// Where a value taken out of a connection string was.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Place {
    /// The password of the user information.
    Password,
    /// The option of this key, as [`Pair::key`](super::Pair::key) reads it.
    Option(String),
    /// The value of this key in a rest the dialect owns.
    Rest(String),
}
