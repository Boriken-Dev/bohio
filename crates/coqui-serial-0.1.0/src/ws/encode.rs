//! Percent-encoding for the request-target, in the one direction that
//! actually needs it.
//!
//! # Why encoding, not decoding
//!
//! The path and query values reach this crate already percent-**decoded**
//! -- that is the convention of the callers this exists for, where a URI
//! has been parsed and its components handed over as plain strings. They
//! must be re-escaped before going back onto the wire, and some real
//! values are not valid raw URI bytes at all: a Proxmox console ticket
//! can contain a literal `"`, which `http::Uri`'s parser rejects outright.
//!
//! # Two functions, because a path and a value are not the same thing
//!
//! The distinction is load-bearing and was found the expensive way. A
//! whole path must keep `/ ? & =` literal, or the request-target becomes
//! one opaque encoded blob. A single query key or value must **not**,
//! or a ticket whose raw bytes happen to contain a `&` silently corrupts
//! the query structure into an extra parameter.

/// Re-escapes an already-decoded path for use as an HTTP request-target,
/// keeping the four characters with structural meaning in a path+query
/// (`/ ? & =`) so a path with a query still reads as a path and a query.
pub(crate) fn encode_path_for_request(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for b in path.bytes() {
        match b {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'~'
            | b'/'
            | b'?'
            | b'&'
            | b'=' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Strict form for a single query key or value: unlike a whole path, one
/// value must NOT keep `? & =` literal.
pub(crate) fn encode_query_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Assembles the full request-target from a decoded path and a list of
/// decoded query pairs.
///
/// The pairs are encoded **independently, here and only here**. They
/// arrive as separate pairs rather than as one pre-assembled query
/// fragment precisely so that a value whose raw bytes contain `?` or `&`
/// cannot corrupt the query structure -- there is no point at which they
/// are concatenated in an unescaped form.
pub(crate) fn request_target(path: &str, query: &[(String, String)]) -> String {
    let mut full = encode_path_for_request(path);
    for (i, (key, value)) in query.iter().enumerate() {
        full.push(if i == 0 && !full.contains('?') {
            '?'
        } else {
            '&'
        });
        full.push_str(&encode_query_component(key));
        full.push('=');
        full.push_str(&encode_query_component(value));
    }
    full
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A query value must not keep `? & =` literal, or a ticket whose raw
    /// bytes contain one corrupts the query structure. Real tickets are
    /// not restricted to a safe alphabet -- one containing a literal `"`
    /// was confirmed live.
    #[test]
    fn query_components_escape_structural_characters() {
        assert_eq!(encode_query_component("a?b&c=d"), "a%3Fb%26c%3Dd");
        assert_eq!(encode_query_component("PVE:tick\"et"), "PVE%3Atick%22et");
        // The unreserved set survives untouched.
        assert_eq!(encode_query_component("aZ0-_.~"), "aZ0-_.~");
    }

    /// A path, unlike a single value, keeps its structural characters --
    /// otherwise the request-target becomes one opaque encoded blob.
    #[test]
    fn path_keeps_structure_but_escapes_the_rest() {
        assert_eq!(
            encode_path_for_request("/api2/json/nodes/pve/qemu/103/vncwebsocket"),
            "/api2/json/nodes/pve/qemu/103/vncwebsocket"
        );
        assert_eq!(encode_path_for_request("/a b"), "/a%20b");
        assert_eq!(encode_path_for_request("/x?y=z&w=1"), "/x?y=z&w=1");
    }

    #[test]
    fn request_target_joins_path_and_query() {
        assert_eq!(request_target("/socket", &[]), "/socket");
        assert_eq!(
            request_target(
                "/socket",
                &[("port".into(), "5900".into()), ("t".into(), "a&b".into())]
            ),
            "/socket?port=5900&t=a%26b"
        );
        // A path that already carries a query gets `&`, not a second `?`.
        assert_eq!(
            request_target("/socket?x=1", &[("y".into(), "2".into())]),
            "/socket?x=1&y=2"
        );
    }
}
