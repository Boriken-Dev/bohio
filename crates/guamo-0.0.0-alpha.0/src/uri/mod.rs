// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A file or a folder by address, with an algebra over its path and no I/O.

mod local;

use alloc::borrow::Cow;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;
use core::hash::{Hash, Hasher};
use core::ops::Range;
use core::str::FromStr;

use crate::error::{ComponentError, Error, Problem, at};
use crate::percent;
use crate::split::{self, Hier};

/// An address of a file or a folder: a scheme, an authority, the path's components, a query and
/// a fragment.
///
/// Building, joining, comparing and printing do no I/O. The text is kept as written; the host
/// keeps its spelling and is compared without case, as the scheme is. A scheme guamo has never
/// heard of parses and prints. A file inside an archive is `zip:<address>!/<member>`, the inner
/// address whole, and the components are the member's. Anywhere else a `!` is part of a name.
///
/// Everything about containment works on decoded components, never on text: see
/// [`is_under`](Self::is_under).
#[derive(Clone)]
pub struct Uri {
    text: String,
    scheme_end: usize,
    hier: Hier,
    host: Option<Range<usize>>,
    /// Where the components start: after the root `/`, after the `!/` of an archive member, or
    /// at the start of a path with no root.
    base_end: usize,
    /// The `!` of `!/` when the address is `scheme:<address>!/<member>`.
    bang: Option<usize>,
}

impl Uri {
    /// Reads `text`, which must start with a scheme.
    ///
    /// # Errors
    ///
    /// [`Error::NoScheme`] for a local path (see [`from_path`](Self::from_path)) and any text
    /// with no scheme, [`Error::Password`] for a password in the user information (the message
    /// shows neither the user nor the query), and [`Error::At`] for a malformed escape in the
    /// path or the authority, or a malformed port.
    pub fn parse(text: &str) -> Result<Self, Error> {
        let scheme = split::scheme_of(text).ok_or(Error::NoScheme { known: Vec::new() })?;
        let scheme_end = scheme.len();
        let start = scheme_end + 1;
        refuse_passwords(text, start)?;
        let rest = &text[start..];
        let (hier, bang) = if rest.starts_with("//") {
            (split::hier(text, start), None)
        } else if let Some(offset) = rest
            .rfind("!/")
            .filter(|&offset| split::scheme_of(&rest[..offset]).is_some())
        {
            // The inner address is whole: only the member is split at `?` and `#`.
            let bang = start + offset;
            let mut member = split::hier_path(text, bang + 2);
            member.path.start = start;
            (member, Some(bang))
        } else {
            (split::hier(text, start), None)
        };
        let host = match hier.authority.clone() {
            Some(range) => {
                let authority = split::authority(text, range);
                let host = split::host(text, authority.hosts)?;
                percent::decode_text(&text[host.name.clone()], false, host.name.start)?;
                Some(host.name)
            }
            None => None,
        };
        let base_end = match bang {
            Some(bang) => bang + 2,
            None if text[hier.path.clone()].starts_with('/') => hier.path.start + 1,
            None => hier.path.start,
        };
        if let Some(bad) = percent::first_bad_escape(&text[base_end..hier.path.end]) {
            return Err(at(base_end + bad, Problem::Escape));
        }
        Ok(Self {
            text: text.to_string(),
            scheme_end,
            hier,
            host,
            base_end,
            bang,
        })
    }

    /// `scheme:<inner>!/`, the root of the members of the archive `inner`: `zip:file:///a.zip!/`.
    ///
    /// # Errors
    ///
    /// What [`parse`](Self::parse) refuses of the result, such as a `scheme` that is none.
    pub fn archive(scheme: &str, inner: &Self) -> Result<Self, Error> {
        Self::parse(&alloc::format!("{scheme}:{}!/", inner.text))
    }

    /// The scheme as written. Compare it without case.
    #[must_use]
    pub fn scheme(&self) -> &str {
        &self.text[..self.scheme_end]
    }

    /// The authority as written (user, host and port), `None` when there is no `//`.
    #[must_use]
    pub fn authority(&self) -> Option<&str> {
        self.hier.authority.clone().map(|range| &self.text[range])
    }

    /// The host as written, brackets of an IP literal excluded, `None` with no authority.
    #[must_use]
    pub fn host(&self) -> Option<&str> {
        self.host.clone().map(|range| &self.text[range])
    }

    /// The path as written; for an archive member, the inner address, `!/` and the member.
    #[must_use]
    pub fn path(&self) -> &str {
        &self.text[self.hier.path.clone()]
    }

    /// The components of the path, as written: below the root, or below the `!/` of an archive.
    /// A final `/` adds no empty component; `a//b` has an empty one between.
    pub fn components(&self) -> impl Iterator<Item = Component<'_>> + '_ {
        self.component_ranges().into_iter().map(|range| Component {
            written: &self.text[range],
        })
    }

    /// The last component, `None` when there is none.
    #[must_use]
    pub fn name(&self) -> Option<Component<'_>> {
        self.components().last()
    }

    /// The query as written, without its `?`.
    #[must_use]
    pub fn query(&self) -> Option<&str> {
        self.hier.query.clone().map(|range| &self.text[range])
    }

    /// The value of the first `key=value` of the query whose key is written `key`, as written
    /// (not decoded); `None` when there is none.
    #[must_use]
    pub fn query_value(&self, key: &str) -> Option<&str> {
        self.query()?
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .find(|(written, _)| *written == key)
            .map(|(_, value)| value)
    }

    /// This address without its query and its fragment.
    #[must_use]
    pub fn without_query(&self) -> Self {
        let end = self.hier.path.end;
        if end == self.text.len() {
            return self.clone();
        }
        Self::parse(&self.text[..end]).unwrap_or_else(|_| self.clone())
    }

    /// The fragment as written, without its `#`.
    #[must_use]
    pub fn fragment(&self) -> Option<&str> {
        self.hier.fragment.clone().map(|range| &self.text[range])
    }

    /// The address an archive member is in: `file:///a.zip` for `zip:file:///a.zip!/b/c`, the
    /// repository for `git+https://h/r.git!/folder`. `None` when there is no `!/`, and for a
    /// `file:` address, where `Yahoo!/a` is a file in a folder.
    #[must_use]
    pub fn inner(&self) -> Option<Self> {
        let inner = match self.bang {
            Some(bang) => &self.text[self.scheme_end + 1..bang],
            None if self.scheme().eq_ignore_ascii_case("file") => return None,
            None => &self.text[..self.hier.path.start + self.path().rfind("!/")?],
        };
        Self::parse(inner).ok()
    }

    /// The text as written.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// This address with one component `name` added, percent-coded, before the query, which is
    /// kept, as is the fragment: a revision in the query holds for what is listed.
    ///
    /// A key of a listing is added this way, never resolved as an RFC 3986 reference: `a:b`
    /// stays a name, and so do `?` and `#`.
    ///
    /// # Errors
    ///
    /// [`Error::Component`] for a name that is empty, `.`, `..`, or holds `/`, `\`, NUL or
    /// another control character: a listing comes from strangers.
    pub fn child(&self, name: &str) -> Result<Self, Error> {
        check_component(name)?;
        let mut added = String::new();
        if self.needs_slash() {
            added.push('/');
        }
        percent::encode_into(&mut added, name.as_bytes(), percent::unreserved);
        Ok(self.with_path_end(self.hier.path.end, &added))
    }

    /// This address with each component of `relative` added by [`child`](Self::child); `/`
    /// separates them, and a final `/` is kept.
    ///
    /// # Errors
    ///
    /// What [`child`](Self::child) refuses, for any component, an empty one included.
    pub fn join(&self, relative: &str) -> Result<Self, Error> {
        let mut added = String::new();
        let pieces: Vec<&str> = relative.split('/').collect();
        let mut slash = self.needs_slash();
        for (index, piece) in pieces.iter().enumerate() {
            if piece.is_empty() && index + 1 == pieces.len() && index > 0 {
                added.push('/');
                break;
            }
            check_component(piece)?;
            if slash {
                added.push('/');
            }
            percent::encode_into(&mut added, piece.as_bytes(), percent::unreserved);
            slash = true;
        }
        Ok(self.with_path_end(self.hier.path.end, &added))
    }

    /// This address without its last component, query and fragment kept; `None` when it has
    /// no component (a root, or an archive's root).
    #[must_use]
    pub fn parent(&self) -> Option<Self> {
        let mut ranges = self.component_ranges();
        let last = ranges.pop()?;
        let cut = if last.start == self.base_end {
            self.base_end
        } else if ranges.last().is_some_and(Range::is_empty) {
            // `a//x`: the parent is `a//`, whose last component is the empty one.
            last.start
        } else {
            last.start - 1
        };
        let mut text = String::with_capacity(self.text.len());
        text.push_str(&self.text[..cut]);
        text.push_str(&self.text[self.hier.path.end..]);
        Self::parse(&text).ok()
    }

    /// Whether this address is `base` or below it.
    ///
    /// The scheme and the host are compared without case and the rest of the authority, and of
    /// any archive's inner address, as written. The components are compared decoded, whole: so
    /// `/a/bc` is not below `/a/b`, and `%61` is `a`. An encoded `/` stays in its component:
    /// `api/org%2Frepo` is below `api/`. Besides, each decoded component of this address is split
    /// at `/` and `\` to look for `..`, and any part that is `..` means "not below", as does a
    /// control character, raw or encoded, anywhere in a component (`.%09.` is `..` to a reader
    /// that drops tabs). The query and the fragment are not compared.
    #[must_use]
    pub fn is_under(&self, base: &Self) -> bool {
        if !self.scheme().eq_ignore_ascii_case(base.scheme()) || !self.same_place(base) {
            return false;
        }
        let mine: Vec<Cow<'_, [u8]>> = self.components().map(|part| part.decode()).collect();
        if mine.iter().any(|part| climbs(part) || has_control(part)) {
            return false;
        }
        let theirs: Vec<Cow<'_, [u8]>> = base.components().map(|part| part.decode()).collect();
        theirs.len() <= mine.len() && theirs.iter().zip(&mine).all(|(a, b)| a == b)
    }

    /// The components of this address below `base`, as written and joined by `/`; `None` when
    /// it is not [under](Self::is_under) `base`. Empty for `base` itself.
    #[must_use]
    pub fn relative_to(&self, base: &Self) -> Option<String> {
        if !self.is_under(base) {
            return None;
        }
        let skip = base.components().count();
        let below: Vec<&str> = self
            .components()
            .skip(skip)
            .map(|part| part.written)
            .collect();
        Some(below.join("/"))
    }

    fn component_ranges(&self) -> Vec<Range<usize>> {
        let end = self.hier.path.end;
        if self.base_end >= end {
            return Vec::new();
        }
        let mut ranges = Vec::new();
        let mut from = self.base_end;
        for piece in self.text[self.base_end..end].split('/') {
            ranges.push(from..from + piece.len());
            from += piece.len() + 1;
        }
        if ranges.last().is_some_and(|last| last.is_empty()) {
            ranges.pop();
        }
        ranges
    }

    /// Whether a component added at the end of the path needs a `/` before it.
    fn needs_slash(&self) -> bool {
        let path = self.path();
        if path.is_empty() {
            self.hier.authority.is_some()
        } else {
            !path.ends_with('/')
        }
    }

    fn with_path_end(&self, at: usize, added: &str) -> Self {
        let mut text = String::with_capacity(self.text.len() + added.len());
        text.push_str(&self.text[..at]);
        text.push_str(added);
        text.push_str(&self.text[at..]);
        // Only escapes and unreserved characters were added to the path, which parses.
        Self::parse(&text).unwrap_or_else(|_| self.clone())
    }

    /// The text between the scheme and the components, host lower-cased, a final `/` dropped.
    fn place(&self) -> String {
        let lowered = self.lowered();
        let mut place = lowered[self.scheme_end + 1..self.hier.path.start].to_string();
        // An empty path and a root `/` are one place.
        let root = &lowered[self.hier.path.start..self.base_end];
        place.push_str(root.strip_suffix('/').unwrap_or(root));
        place
    }

    fn same_place(&self, other: &Self) -> bool {
        self.place() == other.place()
    }
}

/// Refuses a password in the authority of `text` from `start`, or of any address nested in it
/// as an archive's inner address.
fn refuse_passwords(text: &str, start: usize) -> Result<(), Error> {
    let mut rest = &text[start..];
    loop {
        if let Some(after) = rest.strip_prefix("//") {
            let end = after.find(['/', '?', '#']).unwrap_or(after.len());
            let password = after[..end]
                .rfind('@')
                .is_some_and(|at| after[..at].contains(':'));
            return if password {
                Err(Error::Password)
            } else {
                Ok(())
            };
        }
        // An inner address, `scheme:<address>!/member`; each turn drops a scheme, so it ends.
        let inner = rest.rfind("!/").map_or(rest, |bang| &rest[..bang]);
        let Some(scheme) = split::scheme_of(inner) else {
            return Ok(());
        };
        rest = &inner[scheme.len() + 1..];
    }
}

/// Whether `name` is one path component.
fn check_component(name: &str) -> Result<(), ComponentError> {
    if name.is_empty() {
        Err(ComponentError::Empty)
    } else if name == "." || name == ".." {
        Err(ComponentError::Dot)
    } else if name.contains(['/', '\\']) {
        Err(ComponentError::Separator)
    } else if name.chars().any(char::is_control) {
        Err(ComponentError::Control)
    } else {
        Ok(())
    }
}

fn climbs(decoded: &[u8]) -> bool {
    decoded
        .split(|byte| matches!(byte, b'/' | b'\\'))
        .any(|part| part == b"..")
}

fn has_control(decoded: &[u8]) -> bool {
    decoded.iter().any(|&byte| byte < 0x20 || byte == 0x7F)
        || core::str::from_utf8(decoded).is_ok_and(|text| text.chars().any(char::is_control))
}

/// One component of a [`Uri`]'s path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Component<'a> {
    written: &'a str,
}

impl<'a> Component<'a> {
    /// The component as written, escapes included.
    #[must_use]
    pub fn as_str(&self) -> &'a str {
        self.written
    }

    /// The component decoded, as bytes: a name on Unix need not be UTF-8.
    #[must_use]
    pub fn decode(&self) -> Cow<'a, [u8]> {
        percent::decode(self.written, false)
    }

    /// The component decoded, `None` when it is not UTF-8.
    #[must_use]
    pub fn decode_utf8(&self) -> Option<Cow<'a, str>> {
        match self.decode() {
            Cow::Borrowed(_) => Some(Cow::Borrowed(self.written)),
            Cow::Owned(bytes) => String::from_utf8(bytes).ok().map(Cow::Owned),
        }
    }
}

impl fmt::Display for Uri {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.text)
    }
}

impl fmt::Debug for Uri {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_tuple("Uri").field(&self.text).finish()
    }
}

impl FromStr for Uri {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self, Error> {
        Self::parse(text)
    }
}

/// Equal when the scheme and the host are equal without case and the rest is written alike.
impl PartialEq for Uri {
    fn eq(&self, other: &Self) -> bool {
        self.lowered() == other.lowered()
    }
}

impl Eq for Uri {}

impl Hash for Uri {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.lowered().hash(state);
    }
}

impl Uri {
    /// The text with the scheme and the host lower-cased: what equality compares.
    fn lowered(&self) -> Cow<'_, str> {
        let has_upper =
            |range: Range<usize>| self.text[range].bytes().any(|b| b.is_ascii_uppercase());
        let host = self.host.clone();
        if !has_upper(0..self.scheme_end) && !host.clone().is_some_and(has_upper) {
            return Cow::Borrowed(&self.text);
        }
        let mut text = self.text[..self.scheme_end].to_ascii_lowercase();
        match host {
            Some(host) => {
                text.push_str(&self.text[self.scheme_end..host.start]);
                text.push_str(&self.text[host.clone()].to_ascii_lowercase());
                text.push_str(&self.text[host.end..]);
            }
            None => text.push_str(&self.text[self.scheme_end..]),
        }
        Cow::Owned(text)
    }
}
