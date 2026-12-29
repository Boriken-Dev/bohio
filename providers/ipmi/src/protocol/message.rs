//! A command and its answer as they are on a LAN (IPMI 2.0, section 13.8).

/// The network functions of the commands used; an answer's is one more.
pub(super) const CHASSIS: u8 = 0x00;
pub(super) const APP: u8 = 0x06;

/// Commands of [`APP`].
pub(super) const GET_DEVICE_ID: u8 = 0x01;
pub(super) const GET_AUTHENTICATION: u8 = 0x38;
pub(super) const SET_PRIVILEGE: u8 = 0x3B;
pub(super) const CLOSE_SESSION: u8 = 0x3C;
pub(super) const ACTIVATE_PAYLOAD: u8 = 0x48;
pub(super) const DEACTIVATE_PAYLOAD: u8 = 0x49;
/// Commands of [`CHASSIS`].
pub(super) const CHASSIS_STATUS: u8 = 0x01;
pub(super) const CHASSIS_CONTROL: u8 = 0x02;

/// The addresses of the controller and of a program on the network.
const CONTROLLER: u8 = 0x20;
const CONSOLE: u8 = 0x81;

/// The two's complement of the sum, so that the bytes and it add up to 0.
fn checksum(bytes: &[u8]) -> u8 {
    bytes
        .iter()
        .fold(0_u8, |sum, byte| sum.wrapping_add(*byte))
        .wrapping_neg()
}

/// A command. `number` is what its answer is known by, below 64.
pub(super) fn request(function: u8, command: u8, number: u8, data: &[u8]) -> Vec<u8> {
    let mut message = vec![CONTROLLER, function << 2];
    message.push(checksum(&message));
    let from = message.len();
    message.extend([CONSOLE, number << 2, command]);
    message.extend_from_slice(data);
    message.push(checksum(&message[from..]));
    message
}

/// An answer to a command.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Answer {
    pub(super) function: u8,
    pub(super) number: u8,
    pub(super) command: u8,
    /// 0 when the command was done.
    pub(super) completion: u8,
    pub(super) data: Vec<u8>,
}

/// The answer in `message`; `None` when it is none, or a checksum is wrong.
pub(super) fn answer(message: &[u8]) -> Option<Answer> {
    // The responder's address is not checked: a controller may answer from another one than it was asked at.
    let [
        to,
        function,
        first,
        _,
        number,
        command,
        completion,
        ref rest @ ..,
    ] = *message
    else {
        return None;
    };
    let (&last, data) = rest.split_last()?;
    if first != checksum(&[to, function]) || last != checksum(&message[3..message.len() - 1]) {
        return None;
    }
    Some(Answer {
        function: function >> 2,
        number: number >> 2,
        command,
        completion,
        data: data.to_vec(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_carries_both_checksums() {
        // Get Channel Authentication Capabilities for the present channel, administrator.
        assert_eq!(
            request(APP, GET_AUTHENTICATION, 0, &[0x8E, 0x04]),
            [0x20, 0x18, 0xC8, 0x81, 0x00, 0x38, 0x8E, 0x04, 0xB5]
        );
    }

    #[test]
    fn an_answer_is_read_and_a_damaged_one_is_not() {
        let mut message = vec![0x81, 0x1C, 0x63, 0x20, 0x04, 0x01, 0x00, 0x55];
        message.push(checksum(&message[3..]));
        assert_eq!(
            answer(&message),
            Some(Answer {
                function: APP | 1,
                number: 1,
                command: GET_DEVICE_ID,
                completion: 0,
                data: vec![0x55],
            })
        );
        for at in [0, 2, 7, 8] {
            let mut damaged = message.clone();
            damaged[at] ^= 0x10;
            assert_eq!(answer(&damaged), None, "byte {at}");
        }
        for length in 0..message.len() {
            assert_eq!(answer(&message[..length]), None);
        }
    }

    #[test]
    fn any_bytes_are_refused_without_a_panic() {
        for round in 0..2000 {
            let bytes: Vec<u8> = (0..round % 40).map(|_| rand::random()).collect();
            let _ = answer(&bytes);
        }
    }
}
