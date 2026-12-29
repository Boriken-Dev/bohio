// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Percent-coding (RFC 3986, section 2.1): checking, decoding and encoding one part.

use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec::Vec;

use crate::error::{Error, Problem, at};

fn hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// The offset in `raw` of the first `%` not followed by two hexadecimal digits.
pub(crate) fn first_bad_escape(raw: &str) -> Option<usize> {
    let bytes = raw.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let pair = bytes.get(index + 1..index + 3);
            if !pair.is_some_and(|pair| hex(pair[0]).is_some() && hex(pair[1]).is_some()) {
                return Some(index);
            }
            index += 3;
        } else {
            index += 1;
        }
    }
    None
}

/// `raw` decoded. A malformed escape is kept as written; callers check with
/// [`first_bad_escape`] first where one is refused. `plus` decodes `+` as a space.
pub(crate) fn decode(raw: &str, plus: bool) -> Cow<'_, [u8]> {
    let bytes = raw.as_bytes();
    let plus_to_decode = plus && bytes.contains(&b'+');
    if !plus_to_decode && !bytes.contains(&b'%') {
        return Cow::Borrowed(bytes);
    }
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte == b'%' {
            if let Some(&[high, low]) = bytes.get(index + 1..index + 3) {
                if let (Some(high), Some(low)) = (hex(high), hex(low)) {
                    out.push(high * 16 + low);
                    index += 3;
                    continue;
                }
            }
        }
        out.push(if plus && byte == b'+' { b' ' } else { byte });
        index += 1;
    }
    Cow::Owned(out)
}

/// `raw` decoded as text; `offset` is where `raw` starts in the whole address, for the error.
///
/// # Errors
///
/// [`Problem::Escape`] for a malformed escape, [`Problem::Utf8`] when the bytes are not UTF-8.
pub(crate) fn decode_text(raw: &str, plus: bool, offset: usize) -> Result<Cow<'_, str>, Error> {
    if let Some(bad) = first_bad_escape(raw) {
        return Err(at(offset + bad, Problem::Escape));
    }
    match decode(raw, plus) {
        Cow::Borrowed(_) => Ok(Cow::Borrowed(raw)),
        Cow::Owned(decoded) => String::from_utf8(decoded)
            .map(Cow::Owned)
            .map_err(|_| at(offset, Problem::Utf8)),
    }
}

/// [`decode_text`] for a part already checked at parse time, which cannot fail.
pub(crate) fn decoded(raw: &str, plus: bool) -> Cow<'_, str> {
    match decode(raw, plus) {
        Cow::Borrowed(_) => Cow::Borrowed(raw),
        Cow::Owned(bytes) => Cow::Owned(match String::from_utf8(bytes) {
            Ok(text) => text,
            Err(error) => String::from_utf8_lossy(error.as_bytes()).into_owned(),
        }),
    }
}

/// Whether `byte` is unreserved (RFC 3986, section 2.3): never encoded.
pub(crate) fn unreserved(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~')
}

/// Appends `bytes` to `out`, each byte that `keep` refuses written as `%XX`.
pub(crate) fn encode_into(out: &mut String, bytes: &[u8], keep: impl Fn(u8) -> bool) {
    const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
    let mut start = 0;
    for (index, &byte) in bytes.iter().enumerate() {
        if byte.is_ascii() && keep(byte) {
            continue;
        }
        // Everything between escapes is ASCII that `keep` accepted, so it is valid UTF-8.
        out.extend(bytes[start..index].iter().map(|&kept| char::from(kept)));
        out.push('%');
        out.push(char::from(DIGITS[usize::from(byte >> 4)]));
        out.push(char::from(DIGITS[usize::from(byte & 0x0F)]));
        start = index + 1;
    }
    out.extend(bytes[start..].iter().map(|&kept| char::from(kept)));
}

/// `text` encoded for a query key or value: unreserved characters and the sub-delimiters that
/// split nothing in a query are kept, so `&`, `=`, `+`, `#` and `%` are always escaped.
pub(crate) fn encode_query(out: &mut String, text: &str) {
    encode_into(out, text.as_bytes(), |byte| {
        unreserved(byte)
            || matches!(
                byte,
                b'!' | b'$' | b'\'' | b'(' | b')' | b'*' | b',' | b';' | b':' | b'@' | b'/' | b'?'
            )
    });
}

/// `text` encoded for a user name or a password.
pub(crate) fn encode_userinfo(out: &mut String, text: &str) {
    encode_into(out, text.as_bytes(), |byte| {
        unreserved(byte)
            || matches!(
                byte,
                b'!' | b'$' | b'&' | b'\'' | b'(' | b')' | b'*' | b'+' | b',' | b';' | b'='
            )
    });
}

/// `bytes` encoded for one path component of a local path: what RFC 3986 allows in a segment
/// is kept but `!`, which before a `/` ends an archive's address; `%`, `?`, `#`, `/`, `\` and
/// everything outside ASCII are escaped.
pub(crate) fn encode_segment(out: &mut String, bytes: &[u8]) {
    encode_into(out, bytes, |byte| {
        unreserved(byte)
            || matches!(
                byte,
                b'$' | b'&' | b'\'' | b'(' | b')' | b'*' | b'+' | b',' | b';' | b'=' | b':' | b'@'
            )
    });
}
