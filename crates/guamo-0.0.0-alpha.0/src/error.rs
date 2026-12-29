// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What went wrong reading or changing an address. No message quotes the address: any part of
//! it may be a secret, so a message names a byte offset and what was expected there.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

/// Why an address was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// The text starts with no scheme (`[a-z][a-z0-9+.-]*`, 2 to 32 characters, then `:`).
    /// `known` lists the schemes a resolver would take, empty when none was asked.
    NoScheme {
        /// The schemes that would do, lower-case.
        known: Vec<String>,
    },
    /// No dialect reads the scheme. `known` lists the schemes that have one.
    UnknownScheme {
        /// The schemes that would do, lower-case.
        known: Vec<String>,
    },
    /// The dialect needs a host and the address names none.
    NoHost,
    /// The text is wrong at byte `at`.
    At {
        /// The offset in bytes of the part that is wrong.
        at: usize,
        /// What is wrong there.
        problem: Problem,
    },
    /// A path address carries a password, which belongs in a credential.
    Password,
    /// A value to restore has no place in the address: a password where there is no
    /// authority, or a key the dialect does not find in the rest it owns.
    NoPlace,
    /// A name given to [`Uri::child`](crate::Uri::child) is not one path component.
    Component(ComponentError),
    /// A `file:` address and a local path do not convert into each other.
    Local(LocalError),
}

/// What is wrong at an offset of an address.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Problem {
    /// A port that is not a number from 0 to 65535.
    Port,
    /// An IP literal with no brackets, a `[` with no `]`, or text after the `]` that is no port.
    Bracket,
    /// A `%` not followed by two hexadecimal digits.
    Escape,
    /// Percent-decoding gives bytes that are not UTF-8 in a part read as text.
    Utf8,
    /// An option the dialect does not declare, in a dialect that refuses them.
    Undeclared,
    /// An option given a second time, in a dialect that refuses a repeat.
    Repeated,
    /// The marker a shown address puts for a hidden value: a shown address is not read back.
    Marker,
}

/// Why a name is not one path component.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ComponentError {
    /// The name is empty.
    Empty,
    /// The name is `.` or `..`.
    Dot,
    /// The name holds a `/` or a `\`.
    Separator,
    /// The name holds NUL, a tab, a line end or another control character.
    Control,
}

/// Why a `file:` address and a local path do not convert into each other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum LocalError {
    /// The address is not a `file:` address.
    NotFile,
    /// The address names a host other than this computer where the system has no UNC path,
    /// or carries a user or a port.
    OtherHost,
    /// The local path is not absolute: a relative path has no address.
    NotAbsolute,
    /// A Windows address with no drive and no host.
    NoDrive,
    /// A component decodes to a separator of the system (`%2F`, or `%5C` on Windows).
    EncodedSeparator,
    /// A component decodes to a NUL.
    Nul,
    /// The name is not Unicode where the system needs it (Windows).
    NotUnicode,
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoScheme { known } if known.is_empty() => {
                formatter.write_str("the address has no scheme (such as `scheme:` or `scheme://`)")
            }
            Self::NoScheme { known } => {
                formatter.write_str("the address has no scheme; write one of ")?;
                schemes(formatter, known)
            }
            Self::UnknownScheme { known } => {
                formatter
                    .write_str("no dialect reads the address's scheme; the known ones are ")?;
                schemes(formatter, known)
            }
            Self::NoHost => formatter.write_str("the address names no host and its kind needs one"),
            Self::At { at, problem } => write!(formatter, "{problem} at byte {at}"),
            Self::Password => formatter.write_str(
                "a path address carries a password, which belongs in a credential instead",
            ),
            Self::NoPlace => formatter.write_str("a value to restore has no place in the address"),
            Self::Component(why) => write!(formatter, "the name is not one path component: {why}"),
            Self::Local(why) => write!(formatter, "the address and the local path differ: {why}"),
        }
    }
}

fn schemes(formatter: &mut fmt::Formatter<'_>, known: &[String]) -> fmt::Result {
    if known.is_empty() {
        return formatter.write_str("none");
    }
    for (index, scheme) in known.iter().enumerate() {
        if index > 0 {
            formatter.write_str(", ")?;
        }
        write!(formatter, "{scheme}:")?;
    }
    Ok(())
}

impl fmt::Display for Problem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Port => "a port that is not a number from 0 to 65535",
            Self::Bracket => "an IP literal not in `[` and `]`, or followed by what is no port",
            Self::Escape => "a `%` not followed by two hexadecimal digits",
            Self::Utf8 => "an escape that decodes to bytes that are not UTF-8",
            Self::Undeclared => "an option the dialect does not declare",
            Self::Repeated => "an option given twice",
            Self::Marker => "the marker of a hidden value, which a shown address carries",
        })
    }
}

impl fmt::Display for ComponentError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Empty => "it is empty",
            Self::Dot => "it is `.` or `..`",
            Self::Separator => "it holds a `/` or a `\\`",
            Self::Control => "it holds a control character",
        })
    }
}

impl fmt::Display for LocalError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::NotFile => "it is not a `file:` address",
            Self::OtherHost => "it names another computer, a user or a port",
            Self::NotAbsolute => "the path is not absolute",
            Self::NoDrive => "it names neither a drive nor a host",
            Self::EncodedSeparator => "a component decodes to a path separator",
            Self::Nul => "a component decodes to a NUL",
            Self::NotUnicode => "a name is not Unicode",
        })
    }
}

impl core::error::Error for Error {}

impl From<ComponentError> for Error {
    fn from(why: ComponentError) -> Self {
        Self::Component(why)
    }
}

impl From<LocalError> for Error {
    fn from(why: LocalError) -> Self {
        Self::Local(why)
    }
}

/// The error at `at` for `problem`.
pub(crate) fn at(at: usize, problem: Problem) -> Error {
    Error::At { at, problem }
}
