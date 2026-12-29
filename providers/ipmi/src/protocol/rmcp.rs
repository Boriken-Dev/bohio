//! RMCP (DMTF ASF 2.0): the four bytes in front of every datagram, and the presence ping.

/// The header of a datagram that carries an IPMI message: version 6, no acknowledgement, class IPMI.
pub(super) const IPMI: [u8; 4] = [0x06, 0x00, 0xFF, 0x07];
/// The header of a presence ping and its pong: class ASF.
const ASF: [u8; 4] = [0x06, 0x00, 0xFF, 0x06];
/// The ASF's enterprise number, 4542.
const ENTERPRISE: [u8; 4] = [0x00, 0x00, 0x11, 0xBE];
const PING: u8 = 0x80;
const PONG: u8 = 0x40;
/// Where a pong says what its sender supports; bit 7 is IPMI.
const SUPPORTED: usize = 20;

/// A presence ping, which a controller answers without a session.
pub(super) fn ping(tag: u8) -> Vec<u8> {
    let mut datagram = ASF.to_vec();
    datagram.extend(ENTERPRISE);
    datagram.extend([PING, tag, 0x00, 0x00]);
    datagram
}

/// Whether `datagram` is a pong; then, whether its sender says it speaks IPMI.
pub(super) fn pong(datagram: &[u8]) -> Option<bool> {
    let is_pong = datagram.starts_with(&ASF)
        && datagram.get(4..8) == Some(&ENTERPRISE[..])
        && datagram.get(8) == Some(&PONG);
    is_pong.then(|| datagram.get(SUPPORTED).is_some_and(|bits| bits & 0x80 != 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pong as a Dell iDRAC sends it.
    const DELL: [u8; 28] = [
        0x06, 0x00, 0xFF, 0x06, 0x00, 0x00, 0x11, 0xBE, 0x40, 0x01, 0x00, 0x10, 0x00, 0x00, 0x8E,
        0x71, 0x00, 0x00, 0x00, 0x00, 0x81, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    ];

    #[test]
    fn a_ping_is_the_twelve_bytes_of_the_specification() {
        assert_eq!(
            ping(1),
            [
                0x06, 0x00, 0xFF, 0x06, 0x00, 0x00, 0x11, 0xBE, 0x80, 0x01, 0x00, 0x00
            ]
        );
    }

    #[test]
    fn a_pong_says_whether_its_sender_speaks_ipmi() {
        assert_eq!(pong(&DELL), Some(true));
        let mut without = DELL;
        without[SUPPORTED] = 0x01;
        assert_eq!(pong(&without), Some(false));
        assert_eq!(pong(&DELL[..12]), Some(false));
        assert_eq!(pong(&ping(1)), None);
        assert_eq!(pong(&[]), None);
    }
}
