//! The session header around a message: IPMI 1.5's, for the one question asked before there is a session, and RMCP+'s
//! (IPMI 2.0, section 13.6), plain while signing in and signed and encrypted after.
//!
//! Each side of a session has an id of its own, and a packet carries the id of whom it is for: what is sent holds the
//! controller's, what arrives holds ours.

use super::crypto::Keys;
use super::rmcp;

/// The payload types (IPMI 2.0, table 13-16).
pub(super) mod kind {
    pub(crate) const IPMI: u8 = 0x00;
    pub(crate) const SOL: u8 = 0x01;
    pub(crate) const OPEN_REQUEST: u8 = 0x10;
    pub(crate) const OPEN_RESPONSE: u8 = 0x11;
    pub(crate) const RAKP1: u8 = 0x12;
    pub(crate) const RAKP2: u8 = 0x13;
    pub(crate) const RAKP3: u8 = 0x14;
    pub(crate) const RAKP4: u8 = 0x15;
}

/// The authentication type that says the header is RMCP+'s.
const RMCPP: u8 = 0x06;
const ENCRYPTED: u8 = 0x80;
const AUTHENTICATED: u8 = 0x40;
/// Behind the integrity pad and its length.
const NEXT_HEADER: u8 = 0x07;
/// The RMCP header, the authentication type, the payload type, the id, the sequence number and the length.
const HEADER: usize = 16;

/// A message in IPMI 1.5's header with no authentication and no session.
pub(super) fn wrap_v15(message: &[u8]) -> Vec<u8> {
    let mut datagram = rmcp::IPMI.to_vec();
    // No authentication, sequence 0, session 0.
    datagram.extend([0; 9]);
    datagram.push(u8::try_from(message.len()).expect("a command before a session is short"));
    datagram.extend_from_slice(message);
    datagram
}

/// The message of a datagram with IPMI 1.5's header and no authentication.
pub(super) fn open_v15(datagram: &[u8]) -> Option<&[u8]> {
    let rest = datagram.strip_prefix(&rmcp::IPMI)?;
    if rest.first() != Some(&0x00) {
        return None;
    }
    let length = usize::from(*rest.get(9)?);
    rest.get(10..10 + length)
}

fn header(kind: u8, session: u32, sequence: u32, payload: &[u8]) -> Vec<u8> {
    let length = u16::try_from(payload.len()).expect("what is sent is far below 64 KiB");
    let mut datagram = rmcp::IPMI.to_vec();
    datagram.extend([RMCPP, kind]);
    datagram.extend(session.to_le_bytes());
    datagram.extend(sequence.to_le_bytes());
    datagram.extend(length.to_le_bytes());
    datagram.extend_from_slice(payload);
    datagram
}

/// The parts of an RMCP+ header: payload type with its flags, id, sequence number, and where the payload ends.
fn parse(datagram: &[u8]) -> Option<(u8, u32, u32, usize)> {
    let rest = datagram.strip_prefix(&rmcp::IPMI)?;
    let [RMCPP, kind, a, b, c, d, e, f, g, h, low, high, ..] = *rest else {
        return None;
    };
    let end = HEADER + usize::from(u16::from_le_bytes([low, high]));
    (end <= datagram.len()).then_some((
        kind,
        u32::from_le_bytes([a, b, c, d]),
        u32::from_le_bytes([e, f, g, h]),
        end,
    ))
}

/// A payload outside any session, as the ones that make a session are.
pub(super) fn plain(kind: u8, payload: &[u8]) -> Vec<u8> {
    header(kind, 0, 0, payload)
}

/// The type and payload of a datagram outside any session.
pub(super) fn open_plain(datagram: &[u8]) -> Option<(u8, &[u8])> {
    let (kind, session, _, end) = parse(datagram)?;
    let flags = kind & (ENCRYPTED | AUTHENTICATED);
    (flags == 0 && session == 0).then(|| (kind, &datagram[HEADER..end]))
}

/// A payload of a session: encrypted, then signed from the authentication type to the next header.
pub(super) fn seal(keys: &Keys, kind: u8, session: u32, sequence: u32, payload: &[u8]) -> Vec<u8> {
    let encrypted = keys.encrypt(payload);
    let mut datagram = header(
        kind | ENCRYPTED | AUTHENTICATED,
        session,
        sequence,
        &encrypted,
    );
    // The span from the authentication type through the next header is a multiple of four.
    let pad = (4 - (datagram.len() - rmcp::IPMI.len() + 2) % 4) % 4;
    datagram.extend(core::iter::repeat_n(0xFF, pad));
    datagram.extend([pad as u8, NEXT_HEADER]);
    let code = keys.sign(&datagram[rmcp::IPMI.len()..]);
    datagram.extend(code);
    datagram
}

/// A payload of a session that was signed by the other side.
pub(super) struct Opened {
    pub(super) kind: u8,
    pub(super) sequence: u32,
    pub(super) payload: Vec<u8>,
}

/// The payload of a datagram for the session `session`. `None` for one that is not signed and encrypted with these keys,
/// which anyone may have sent.
pub(super) fn open(keys: &Keys, session: u32, datagram: &[u8]) -> Option<Opened> {
    let (kind, to, sequence, end) = parse(datagram)?;
    let flags = ENCRYPTED | AUTHENTICATED;
    if kind & flags != flags || to != session {
        return None;
    }
    let signed = datagram.len().checked_sub(keys.suite.code_len())?;
    if signed < end + 2 || !keys.signed(&datagram[rmcp::IPMI.len()..signed], &datagram[signed..]) {
        return None;
    }
    Some(Opened {
        kind: kind & !flags,
        sequence,
        payload: keys.decrypt(&datagram[HEADER..end])?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::crypto::Suite;

    #[test]
    fn a_session_packet_opens_with_its_keys_and_id_alone() {
        for suite in [Suite::Sha1, Suite::Sha256] {
            let keys = Keys::derive(suite, &[9; 32]);
            for length in 0..40 {
                let payload = vec![0x33; length];
                let datagram = seal(&keys, kind::SOL, 0x0102_0304, 5, &payload);
                assert_eq!((datagram.len() - 4 - suite.code_len()) % 4, 0);
                assert_eq!(datagram[5], 0xC1, "encrypted, authenticated, SOL");
                assert_eq!(datagram[6..10], [4, 3, 2, 1]);
                let opened = open(&keys, 0x0102_0304, &datagram).expect("its own");
                assert_eq!((opened.kind, opened.sequence), (kind::SOL, 5));
                assert_eq!(opened.payload, payload);
                assert!(open(&keys, 0x0403_0201, &datagram).is_none());
                let others = Keys::derive(suite, &[8; 32]);
                assert!(open(&others, 0x0102_0304, &datagram).is_none());
            }
        }
    }

    #[test]
    fn a_changed_byte_is_not_accepted() {
        let keys = Keys::derive(Suite::Sha256, &[9; 32]);
        let datagram = seal(&keys, kind::IPMI, 1, 1, b"message");
        for at in 0..datagram.len() {
            let mut changed = datagram.clone();
            changed[at] ^= 0x01;
            assert!(open(&keys, 1, &changed).is_none(), "byte {at}");
        }
        for length in 0..datagram.len() {
            assert!(open(&keys, 1, &datagram[..length]).is_none());
        }
    }

    #[test]
    fn a_packet_that_is_not_signed_is_not_a_packet_of_the_session() {
        let keys = Keys::derive(Suite::Sha1, &[9; 20]);
        let unsigned = header(kind::SOL, 1, 1, &[0; 32]);
        assert!(open(&keys, 1, &unsigned).is_none());
        assert!(open_plain(&seal(&keys, kind::IPMI, 0, 0, b"x")).is_none());
        assert_eq!(
            open_plain(&plain(kind::RAKP1, b"abc")),
            Some((kind::RAKP1, &b"abc"[..]))
        );
    }

    #[test]
    fn a_message_before_a_session_is_in_the_old_header() {
        let datagram = wrap_v15(b"ask");
        assert_eq!(
            datagram,
            [
                6, 0, 0xFF, 7, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3, b'a', b's', b'k'
            ]
        );
        assert_eq!(open_v15(&datagram), Some(&b"ask"[..]));
        for length in 0..datagram.len() {
            assert_eq!(open_v15(&datagram[..length]), None);
        }
    }

    #[test]
    fn any_bytes_are_refused_without_a_panic() {
        let keys = Keys::derive(Suite::Sha1, &[9; 20]);
        for round in 0..4000 {
            let mut bytes: Vec<u8> = (0..round % 90).map(|_| rand::random()).collect();
            // Half of them get far enough to have a header.
            if round % 2 == 0 && bytes.len() > 6 {
                bytes[..4].copy_from_slice(&rmcp::IPMI);
                bytes[4] = RMCPP;
            }
            let _ = open_v15(&bytes);
            let _ = open_plain(&bytes);
            let _ = open(&keys, 0, &bytes);
        }
    }
}
