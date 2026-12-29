// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The one splitting layer both address types stand on: the scheme, then RFC 3986's split of
//! what follows it, the fragment first and the query next (section 3).

use core::ops::Range;

/// The scheme of `text` as written, or `None` when it has none.
///
/// A scheme is `[a-z][a-z0-9+.-]*`, 2 to 32 characters, followed by `:`, and is compared without
/// case. One letter is a Windows drive, so `C:\x` and `D:/x` have none, nor has `/home/x`.
///
/// ```
/// assert_eq!(guamo::scheme_of("Postgres://db/app"), Some("Postgres"));
/// assert_eq!(guamo::scheme_of("C:/data/app.db"), None);
/// ```
#[must_use]
pub fn scheme_of(text: &str) -> Option<&str> {
    let end = text.bytes().take(33).position(|byte| byte == b':')?;
    let scheme = &text[..end];
    let valid = (2..=32).contains(&scheme.len())
        && scheme.as_bytes()[0].is_ascii_alphabetic()
        && scheme
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'.' | b'-'));
    valid.then_some(scheme)
}

/// Where the parts of a hierarchical address are, as byte ranges of the whole text.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Hier {
    /// Between `//` and the path; `None` when the text has no `//`.
    pub(crate) authority: Option<Range<usize>>,
    pub(crate) path: Range<usize>,
    /// After `?`, before `#`.
    pub(crate) query: Option<Range<usize>>,
    /// After the first `#`.
    pub(crate) fragment: Option<Range<usize>>,
}

/// Splits `text` from `start` (just after `scheme:`): the fragment at the first `#`, the query
/// at the first `?` before it, the authority after a leading `//` up to the next `/`.
pub(crate) fn hier(text: &str, start: usize) -> Hier {
    let mut hier = hier_path(text, start);
    if text[hier.path.clone()].starts_with("//") {
        let from = start + 2;
        let end = hier.path.end;
        let to = text[from..end]
            .find('/')
            .map_or(end, |offset| from + offset);
        hier.authority = Some(from..to);
        hier.path.start = to;
    }
    hier
}

/// [`hier`] with no authority: all that is before the query is the path.
pub(crate) fn hier_path(text: &str, start: usize) -> Hier {
    let mut end = text.len();
    let fragment = text[start..].find('#').map(|offset| {
        let mark = start + offset;
        end = mark;
        mark + 1..text.len()
    });
    let query = text[start..end].find('?').map(|offset| {
        let mark = start + offset;
        let query = mark + 1..end;
        end = mark;
        query
    });
    Hier {
        authority: None,
        path: start..end,
        query,
        fragment,
    }
}

/// Where the user, the password and the hosts of an authority are.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Authority {
    /// The user name, present (maybe empty) when there is an `@`.
    pub(crate) user: Option<Range<usize>>,
    /// After the first `:` of the user information.
    pub(crate) password: Option<Range<usize>>,
    /// Where the hosts start, after any `@`.
    pub(crate) hosts: Range<usize>,
}

/// Splits an authority at its last `@`, and the user information at its first `:`.
pub(crate) fn authority(text: &str, range: Range<usize>) -> Authority {
    let written = &text[range.clone()];
    match written.rfind('@') {
        Some(at) => {
            let info = range.start..range.start + at;
            let hosts = range.start + at + 1..range.end;
            match text[info.clone()].find(':') {
                Some(colon) => Authority {
                    user: Some(info.start..info.start + colon),
                    password: Some(info.start + colon + 1..info.end),
                    hosts,
                },
                None => Authority {
                    user: Some(info),
                    password: None,
                    hosts,
                },
            }
        }
        None => Authority {
            user: None,
            password: None,
            hosts: range,
        },
    }
}

/// One host as written: its name (inside any brackets) and its port's text.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct HostSpan {
    pub(crate) written: Range<usize>,
    pub(crate) name: Range<usize>,
    pub(crate) port: Option<u16>,
}

/// Reads `host[:port]` or `[literal][:port]` in `range`.
pub(crate) fn host(text: &str, range: Range<usize>) -> Result<HostSpan, crate::Error> {
    use crate::error::{Problem, at};
    let written = &text[range.clone()];
    let (name, port_text) = if let Some(inner) = written.strip_prefix('[') {
        let close = inner
            .find(']')
            .ok_or_else(|| at(range.start, Problem::Bracket))?;
        let name = range.start + 1..range.start + 1 + close;
        let after = &inner[close + 1..];
        let port = if after.is_empty() {
            None
        } else {
            let port = after
                .strip_prefix(':')
                .ok_or_else(|| at(name.end + 1, Problem::Bracket))?;
            Some((name.end + 2, port))
        };
        (name, port)
    } else {
        match written.find(':') {
            Some(colon) if written[colon + 1..].contains(':') => {
                return Err(at(range.start, Problem::Bracket));
            }
            Some(colon) => (
                range.start..range.start + colon,
                Some((range.start + colon + 1, &written[colon + 1..])),
            ),
            None => (range.clone(), None),
        }
    };
    let port = match port_text {
        None => None,
        Some((offset, digits)) => {
            if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(at(offset, Problem::Port));
            }
            Some(
                digits
                    .parse::<u16>()
                    .map_err(|_| at(offset, Problem::Port))?,
            )
        }
    };
    Ok(HostSpan {
        written: range,
        name,
        port,
    })
}
