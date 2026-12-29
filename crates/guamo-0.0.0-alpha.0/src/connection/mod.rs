// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A connection string: what to connect to, with its user, options and secrets.

mod builder;
mod show;

use alloc::borrow::Cow;
use alloc::collections::BTreeSet;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;
use core::hash::{Hash, Hasher};
use core::str::FromStr;

pub use builder::Builder;
pub use show::{HIDDEN, Place, Saved, Taken};

use crate::dialect::{
    Dialect, HostRule, KeyCase, OptionKind, Repeated, Resolver, RestValue, Standard, Undeclared,
};
use crate::error::{Error, Problem, at};
use crate::percent;
use crate::split::{self, Authority, Hier, HostSpan};

/// A connection string, read by the rules of its kind's [`Dialect`].
///
/// The text is kept as it came: nothing is decoded, lower-cased or reordered in it, and
/// [`as_str_with_secrets`](Self::as_str_with_secrets) gives it back whole. The accessors decode.
///
/// `Display` and `Debug` hide the password and every option value the dialect does not declare
/// safe, each behind [`HIDDEN`]; [`shown`](Self::shown) does the same for the keys a caller
/// vouches for, and [`saved`](Self::saved) takes the secrets out to be kept apart.
#[derive(Clone)]
pub struct ConnectionString {
    text: String,
    scheme_end: usize,
    shape: Shape,
    lower_keys: bool,
    plus: bool,
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum Shape {
    /// The rest is the dialect's own; the values it names hidden.
    Rest { hidden: Vec<RestValue> },
    Hier {
        hier: Hier,
        authority: Option<Authority>,
        hosts: Vec<HostSpan>,
        options: Vec<Opt>,
    },
}

/// One `key[=value]` of the query, as byte ranges of the text.
#[derive(Clone, PartialEq, Eq, Hash)]
struct Opt {
    pair: core::ops::Range<usize>,
    key: core::ops::Range<usize>,
    value: Option<core::ops::Range<usize>>,
    kind: OptionKind,
}

impl ConnectionString {
    /// Reads `text` by the rules of `dialect`.
    ///
    /// The scheme comes first (rule: `[a-z][a-z0-9+.-]*`, 2 to 32 characters). If the dialect
    /// owns the rest, nothing after `scheme:` is cut or decoded. Otherwise the fragment is cut at
    /// the first `#`, the query at the first `?` before it, the authority after `//`, and every
    /// part that is decoded is checked to decode to UTF-8.
    ///
    /// # Errors
    ///
    /// [`Error::NoScheme`] (with no schemes named), [`Error::NoHost`] where the dialect needs a
    /// host, and [`Error::At`] for a malformed escape, port or IP literal, an option the dialect
    /// refuses, or the [`HIDDEN`] marker where a password or an option value would be.
    pub fn parse(text: &str, dialect: &dyn Dialect) -> Result<Self, Error> {
        let scheme = split::scheme_of(text).ok_or(Error::NoScheme { known: Vec::new() })?;
        let scheme_end = scheme.len();
        let start = scheme_end + 1;
        let lower_keys = dialect.key_case() == KeyCase::Lower;
        let plus = dialect.plus_is_space();
        let rest = &text[start..];
        let shape = if dialect.owns_rest(rest) {
            let hidden: Vec<RestValue> = dialect
                .hidden_in_rest(rest)
                .into_iter()
                .filter(|value| rest.get(value.range()).is_some())
                .collect();
            if let Some(marked) = hidden.iter().find(|value| &rest[value.range()] == HIDDEN) {
                return Err(at(start + marked.range().start, Problem::Marker));
            }
            Shape::Rest { hidden }
        } else {
            hier_shape(text, start, dialect, plus, lower_keys)?
        };
        Ok(Self {
            text: text.to_string(),
            scheme_end,
            shape,
            lower_keys,
            plus,
        })
    }

    /// Reads `text` by the dialect `resolver` gives its scheme.
    ///
    /// # Errors
    ///
    /// [`Error::NoScheme`] or [`Error::UnknownScheme`], each naming the schemes `resolver`
    /// knows, then whatever [`parse`](Self::parse) refuses.
    pub fn parse_with(text: &str, resolver: &(impl Resolver + ?Sized)) -> Result<Self, Error> {
        let Some(scheme) = split::scheme_of(text) else {
            return Err(Error::NoScheme {
                known: resolver.schemes(),
            });
        };
        let dialect = resolver
            .dialect(&scheme.to_ascii_lowercase())
            .ok_or_else(|| Error::UnknownScheme {
                known: resolver.schemes(),
            })?;
        Self::parse(text, dialect)
    }

    /// A builder of a connection string of `scheme`, from its parts.
    pub fn builder(scheme: &str) -> Builder {
        Builder::new(scheme)
    }

    /// The scheme as written. Compare it without case.
    #[must_use]
    pub fn scheme(&self) -> &str {
        &self.text[..self.scheme_end]
    }

    /// Everything after `scheme:`, as written, with any password in it.
    #[must_use]
    pub fn rest(&self) -> &str {
        &self.text[self.scheme_end + 1..]
    }

    /// Whether the dialect owns the rest: then no part below is read and all of it is
    /// [`rest`](Self::rest).
    #[must_use]
    pub fn is_opaque(&self) -> bool {
        matches!(self.shape, Shape::Rest { .. })
    }

    /// Whether the address has an authority (`scheme://…`), even an empty one.
    #[must_use]
    pub fn has_authority(&self) -> bool {
        matches!(&self.shape, Shape::Hier { hier, .. } if hier.authority.is_some())
    }

    /// The user name, decoded; `None` when the address has no `@`.
    #[must_use]
    pub fn user(&self) -> Option<Cow<'_, str>> {
        let range = self.authority()?.user.clone()?;
        Some(percent::decoded(&self.text[range], false))
    }

    /// The password, decoded; `None` when the user information has no `:`.
    #[must_use]
    pub fn password(&self) -> Option<Cow<'_, str>> {
        let range = self.authority()?.password.clone()?;
        Some(percent::decoded(&self.text[range], false))
    }

    /// The hosts, in order: none, one, or several where the dialect allows.
    pub fn hosts(&self) -> impl ExactSizeIterator<Item = Host<'_>> + '_ {
        let spans: &[HostSpan] = match &self.shape {
            Shape::Hier { hosts, .. } => hosts,
            Shape::Rest { .. } => &[],
        };
        spans.iter().map(|span| Host {
            written: &self.text[span.written.clone()],
            name: &self.text[span.name.clone()],
            port: span.port,
        })
    }

    /// The first host, or `None`.
    #[must_use]
    pub fn host(&self) -> Option<Host<'_>> {
        self.hosts().next()
    }

    /// The path, decoded; empty when there is none or the dialect owns the rest.
    #[must_use]
    pub fn path(&self) -> Cow<'_, str> {
        percent::decoded(self.path_as_written(), false)
    }

    /// The path as written.
    #[must_use]
    pub fn path_as_written(&self) -> &str {
        match &self.shape {
            Shape::Hier { hier, .. } => &self.text[hier.path.clone()],
            Shape::Rest { .. } => "",
        }
    }

    /// The query as written, without its `?`; `None` when there is no `?`.
    #[must_use]
    pub fn query(&self) -> Option<&str> {
        match &self.shape {
            Shape::Hier { hier, .. } => hier.query.clone().map(|range| &self.text[range]),
            Shape::Rest { .. } => None,
        }
    }

    /// The options, in the order written, every occurrence of a repeated key included.
    pub fn options(&self) -> impl Iterator<Item = Pair<'_>> + '_ {
        let options: &[Opt] = match &self.shape {
            Shape::Hier { options, .. } => options,
            Shape::Rest { .. } => &[],
        };
        options.iter().map(|option| self.pair(option))
    }

    /// The value of the option `key`, when it is written once: `""` for a key with no `=`.
    /// `None` when it is absent or repeated; [`option_values`](Self::option_values) reads a
    /// repeated one. Under [`KeyCase::Lower`], `key` is matched without case.
    #[must_use]
    pub fn option(&self, key: &str) -> Option<Cow<'_, str>> {
        let mut found = self.options().filter(|pair| self.key_is(pair, key));
        let first = found.next()?;
        if found.next().is_some() {
            return None;
        }
        Some(first.value.unwrap_or(Cow::Borrowed("")))
    }

    /// Every value of the option `key`, in order; `""` for an occurrence with no `=`.
    #[must_use]
    pub fn option_values(&self, key: &str) -> Vec<Cow<'_, str>> {
        self.options()
            .filter(|pair| self.key_is(pair, key))
            .map(|pair| pair.value.unwrap_or(Cow::Borrowed("")))
            .collect()
    }

    /// The fragment, decoded; `None` when there is no `#`, `Some("")` for a `#` alone.
    #[must_use]
    pub fn fragment(&self) -> Option<Cow<'_, str>> {
        match &self.shape {
            Shape::Hier { hier, .. } => hier
                .fragment
                .clone()
                .map(|range| percent::decoded(&self.text[range], false)),
            Shape::Rest { .. } => None,
        }
    }

    /// The whole text as it was given, secrets included. Never log it.
    #[must_use]
    pub fn as_str_with_secrets(&self) -> &str {
        &self.text
    }

    fn authority(&self) -> Option<&Authority> {
        match &self.shape {
            Shape::Hier { authority, .. } => authority.as_ref(),
            Shape::Rest { .. } => None,
        }
    }

    fn pair(&self, option: &Opt) -> Pair<'_> {
        let key = percent::decoded(&self.text[option.key.clone()], self.plus);
        let key = if self.lower_keys && key.bytes().any(|byte| byte.is_ascii_uppercase()) {
            Cow::Owned(key.to_ascii_lowercase())
        } else {
            key
        };
        Pair {
            key,
            value: option
                .value
                .clone()
                .map(|range| percent::decoded(&self.text[range], self.plus)),
            written: &self.text[option.pair.clone()],
            kind: option.kind,
        }
    }

    fn key_is(&self, pair: &Pair<'_>, key: &str) -> bool {
        if self.lower_keys {
            pair.key.eq_ignore_ascii_case(key)
        } else {
            pair.key == key
        }
    }
}

/// Reads the hierarchical form after `scheme:`, which starts at `start`.
fn hier_shape(
    text: &str,
    start: usize,
    dialect: &dyn Dialect,
    plus: bool,
    lower_keys: bool,
) -> Result<Shape, Error> {
    let hier = split::hier(text, start);
    let mut hosts = Vec::new();
    let authority = match hier.authority.clone() {
        None => None,
        Some(range) => {
            let authority = split::authority(text, range);
            for part in [&authority.user, &authority.password].into_iter().flatten() {
                percent::decode_text(&text[part.clone()], false, part.start)?;
            }
            if let Some(password) = &authority.password {
                if &text[password.clone()] == HIDDEN {
                    return Err(at(password.start, Problem::Marker));
                }
            }
            let written = authority.hosts.clone();
            if !written.is_empty() {
                let pieces: Vec<core::ops::Range<usize>> = if dialect.several_hosts() {
                    let mut from = written.start;
                    text[written.clone()]
                        .split(',')
                        .map(|piece| {
                            let range = from..from + piece.len();
                            from = range.end + 1;
                            range
                        })
                        .collect()
                } else {
                    alloc::vec![written]
                };
                let several = pieces.len() > 1;
                for piece in pieces {
                    if several && piece.is_empty() {
                        return Err(Error::NoHost);
                    }
                    let span = split::host(text, piece)?;
                    percent::decode_text(&text[span.name.clone()], false, span.name.start)?;
                    hosts.push(span);
                }
            }
            Some(authority)
        }
    };
    let named = hosts.iter().any(|span| !span.name.is_empty());
    let needs = match dialect.host() {
        HostRule::Required => true,
        HostRule::UnlessPath => hier.path.is_empty(),
        _ => false,
    };
    if needs && !named {
        return Err(Error::NoHost);
    }
    percent::decode_text(&text[hier.path.clone()], false, hier.path.start)?;
    if let Some(fragment) = &hier.fragment {
        percent::decode_text(&text[fragment.clone()], false, fragment.start)?;
    }
    let options = match &hier.query {
        Some(query) => options(text, query.clone(), dialect, plus, lower_keys)?,
        None => Vec::new(),
    };
    Ok(Shape::Hier {
        hier,
        authority,
        hosts,
        options,
    })
}

/// Reads the query in `range` into its options, refusing what the dialect refuses.
fn options(
    text: &str,
    range: core::ops::Range<usize>,
    dialect: &dyn Dialect,
    plus: bool,
    lower_keys: bool,
) -> Result<Vec<Opt>, Error> {
    let mut options = Vec::new();
    let mut seen = BTreeSet::new();
    let mut from = range.start;
    for written in text[range].split('&') {
        let pair = from..from + written.len();
        from = pair.end + 1;
        if written.is_empty() {
            continue;
        }
        let (key, value) = match written.find('=') {
            Some(equals) => (
                pair.start..pair.start + equals,
                Some(pair.start + equals + 1..pair.end),
            ),
            None => (pair.clone(), None),
        };
        let mut name = percent::decode_text(&text[key.clone()], plus, key.start)?.into_owned();
        if lower_keys {
            name.make_ascii_lowercase();
        }
        if let Some(value) = &value {
            percent::decode_text(&text[value.clone()], plus, value.start)?;
            if &text[value.clone()] == HIDDEN {
                return Err(at(value.start, Problem::Marker));
            }
        }
        let kind = dialect.option(&name);
        if kind == OptionKind::Undeclared && dialect.undeclared() == Undeclared::Refuse {
            return Err(at(key.start, Problem::Undeclared));
        }
        if dialect.repeated() == Repeated::Refuse && !seen.insert(name) {
            return Err(at(key.start, Problem::Repeated));
        }
        options.push(Opt {
            pair,
            key,
            value,
            kind,
        });
    }
    Ok(options)
}

/// One host of a connection string.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Host<'a> {
    written: &'a str,
    name: &'a str,
    port: Option<u16>,
}

impl<'a> Host<'a> {
    /// The name, decoded, without the brackets of an IP literal: `::1` for `[::1]:5900`,
    /// `/run/ldapi` for `%2frun%2fldapi`. It keeps its letter case.
    #[must_use]
    pub fn name(&self) -> Cow<'a, str> {
        percent::decoded(self.name, false)
    }

    /// The port, when one is written.
    #[must_use]
    pub fn port(&self) -> Option<u16> {
        self.port
    }

    /// Whether the name is an IP literal in brackets (`[::1]`).
    #[must_use]
    pub fn is_ip_literal(&self) -> bool {
        self.written.starts_with('[')
    }

    /// The host as written, brackets and port included.
    #[must_use]
    pub fn as_written(&self) -> &'a str {
        self.written
    }
}

/// One option of a connection string's query.
#[derive(Clone, PartialEq, Eq)]
pub struct Pair<'a> {
    key: Cow<'a, str>,
    value: Option<Cow<'a, str>>,
    written: &'a str,
    kind: OptionKind,
}

impl<'a> Pair<'a> {
    /// The key, decoded, lower-cased under [`KeyCase::Lower`].
    #[must_use]
    pub fn key(&self) -> &str {
        &self.key
    }

    /// The value, decoded; `None` for a key written with no `=`.
    #[must_use]
    pub fn value(&self) -> Option<&str> {
        self.value.as_deref()
    }

    /// What the dialect declares about the key.
    #[must_use]
    pub fn kind(&self) -> OptionKind {
        self.kind
    }

    /// The pair as written, `=` included.
    #[must_use]
    pub fn as_written(&self) -> &'a str {
        self.written
    }
}

/// Shows the key; the value only when the dialect declares it safe.
impl fmt::Debug for Pair<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut pair = formatter.debug_struct("Pair");
        pair.field("key", &self.key);
        match (&self.value, self.kind) {
            (Some(value), OptionKind::Plain) if !show::is_password(&self.key) => {
                pair.field("value", value)
            }
            (Some(_), _) => pair.field("value", &HIDDEN),
            (None, _) => pair.field("value", &None::<&str>),
        };
        pair.field("kind", &self.kind).finish()
    }
}

/// Reads with the [`Standard`] dialect.
impl FromStr for ConnectionString {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self, Error> {
        Self::parse(text, &Standard)
    }
}

/// Equal when the scheme is equal without case and everything after it is written alike.
impl PartialEq for ConnectionString {
    fn eq(&self, other: &Self) -> bool {
        self.scheme().eq_ignore_ascii_case(other.scheme())
            && self.rest() == other.rest()
            && self.lower_keys == other.lower_keys
            && self.plus == other.plus
            && self.shape == other.shape
    }
}

impl Eq for ConnectionString {}

impl Hash for ConnectionString {
    fn hash<H: Hasher>(&self, state: &mut H) {
        for byte in self.scheme().bytes() {
            state.write_u8(byte.to_ascii_lowercase());
        }
        self.rest().hash(state);
        self.lower_keys.hash(state);
        self.plus.hash(state);
        self.shape.hash(state);
    }
}
