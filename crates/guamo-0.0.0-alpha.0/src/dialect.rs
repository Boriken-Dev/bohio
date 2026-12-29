// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What a kind of connection string says about its own form, and how a scheme finds its kind.

use alloc::string::String;
use alloc::vec::Vec;
use core::ops::Range;

/// The rules of one kind of connection string. Every method has the standard shape's answer, so
/// a dialect overrides only where its kind differs; [`Standard`] overrides nothing.
///
/// A [`ConnectionString`](crate::ConnectionString) asks its dialect once, while parsing, and
/// keeps the answers; a [`Builder`](crate::connection::Builder) asks the same dialect, so a string and its
/// parts follow one rule.
pub trait Dialect {
    /// Whether everything after `scheme:` is the kind's own form, never cut at `#` or `?` nor
    /// decoded. `rest` is that text. Default: `false`.
    ///
    /// SQLite's `sqlite:/data/a#b.db` names that file; libpq's `postgres:host=db1 dbname=app` is
    /// libpq's own text, while `postgres://…` is a URI: such a dialect answers by `rest`.
    fn owns_rest(&self, rest: &str) -> bool {
        let _ = rest;
        false
    }

    /// Whether the address must name a host. Default: [`HostRule::Required`].
    fn host(&self) -> HostRule {
        HostRule::Required
    }

    /// Whether the authority holds several hosts, separated by `,` (`postgres://a,b:5433/db`).
    /// Default: `false`, a `,` being part of the one host's name.
    fn several_hosts(&self) -> bool {
        false
    }

    /// How an option's key is read. Default: [`KeyCase::AsWritten`].
    fn key_case(&self) -> KeyCase {
        KeyCase::AsWritten
    }

    /// Whether `+` in the query means a space, as in an HTML form. Default: `false`.
    fn plus_is_space(&self) -> bool {
        false
    }

    /// What a second occurrence of an option's key is. Default: [`Repeated::List`].
    fn repeated(&self) -> Repeated {
        Repeated::List
    }

    /// What the dialect declares about the option `key` (as [`key_case`](Self::key_case) reads it).
    /// Default: [`OptionKind::Undeclared`] for every key: the dialect has no schema.
    fn option(&self, key: &str) -> OptionKind {
        let _ = key;
        OptionKind::Undeclared
    }

    /// Whether an option the dialect does not declare is read or refused. Default:
    /// [`Undeclared::Pass`].
    fn undeclared(&self) -> Undeclared {
        Undeclared::Pass
    }

    /// The values to hide in a rest the dialect owns, by key: libpq's `password=…` in its
    /// `key=value` form. Ranges are byte offsets in `rest`. Default: none.
    fn hidden_in_rest(&self, rest: &str) -> Vec<RestValue> {
        let _ = rest;
        Vec::new()
    }
}

/// The standard shape: RFC 3986, a host required, keys as written, `+` as itself, a repeated
/// key a list, every option read and none declared.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Standard;

impl Dialect for Standard {}

/// Whether an address must name a host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum HostRule {
    /// A host with a name: `scheme://`, `scheme:///path` and `scheme:path` are refused.
    Required,
    /// A host, unless a path follows: `serial:///COM3` is deliberate, `scheme://` is a host
    /// forgotten.
    UnlessPath,
    /// No host is needed: `shell://`, `unix:/run/a.sock`.
    Optional,
}

/// How an option's key is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum KeyCase {
    /// As written (decoded): `sslMode` and `sslmode` are two keys.
    AsWritten,
    /// Lower-cased (ASCII), so a lookup of any spelling finds it. The text keeps the spelling.
    Lower,
}

/// What a second occurrence of an option's key is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Repeated {
    /// Every occurrence is kept, in order.
    List,
    /// The address is refused.
    Refuse,
}

/// What a dialect declares about one option.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum OptionKind {
    /// Not declared: hidden when shown unless the caller vouches for the key.
    Undeclared,
    /// Declared and safe to show.
    Plain,
    /// Declared secret: always hidden, whatever the caller vouches for.
    Secret,
}

/// Whether an option the dialect does not declare is read or refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Undeclared {
    /// Read and kept.
    Pass,
    /// The address is refused.
    Refuse,
}

/// A value to hide in a rest a dialect owns: its key and where its value is.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RestValue {
    key: String,
    range: Range<usize>,
}

impl RestValue {
    /// The value of `key` at `range`, byte offsets in the rest (after `scheme:`).
    #[must_use]
    pub fn new(key: impl Into<String>, range: Range<usize>) -> Self {
        Self {
            key: key.into(),
            range,
        }
    }

    /// The key the value belongs to.
    #[must_use]
    pub fn key(&self) -> &str {
        &self.key
    }

    /// Where the value is in the rest.
    #[must_use]
    pub fn range(&self) -> Range<usize> {
        self.range.clone()
    }
}

/// Finds the dialect of a scheme, for [`ConnectionString::parse_with`](crate::ConnectionString::parse_with).
pub trait Resolver {
    /// The dialect of `scheme`, given lower-case; `None` when no kind has it.
    fn dialect(&self, scheme: &str) -> Option<&dyn Dialect>;

    /// Every scheme that has a dialect, lower-case, for the error that names them.
    fn schemes(&self) -> Vec<String>;
}

/// A table of schemes, each with its dialect. A scheme is matched without case.
impl Resolver for [(&str, &dyn Dialect)] {
    fn dialect(&self, scheme: &str) -> Option<&dyn Dialect> {
        self.iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(scheme))
            .map(|(_, dialect)| *dialect)
    }

    fn schemes(&self) -> Vec<String> {
        self.iter()
            .map(|(name, _)| name.to_ascii_lowercase())
            .collect()
    }
}
