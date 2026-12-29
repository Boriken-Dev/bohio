//! The vendor's own messages, which come between those of VNC.
//!
//! One fills a message of the WebSocket's, and has no length but that. Its numbers have their lowest byte first, those of VNC
//! their highest.

use crate::console::ConsoleEvent;
use crate::error::{Error, Result};

const ENVELOPE: u8 = 0xf7;
/// The controller asks for the second token, and gets it, with this.
pub(crate) const SECOND_TOKEN: u8 = 0xb3;
/// The field the second token is sent in.
const TOKEN_FIELD: usize = 32;

/// What a console can tell the controller besides VNC, with what goes along.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
#[repr(u8)]
pub enum ClientOp {
    /// Asks for the lamps of the keyboard.
    QueryLedStatus = 0xb2,
    /// Changes what the server starts from next: one byte.
    SetBootDevice = 0xf0,
    /// Switches the server on or off, at once: one byte.
    PowerOperation = 0xf1,
    /// Says something to the others in the console.
    ChatMessage = 0xf3,
    /// Asks whoever has the console to share it.
    RequestSharing = 0xf4,
    /// Answers somebody who asked: one byte, and the four of their number.
    ApproveSharing = 0xf5,
    /// Says that the console is still there. [`Console`](crate::Console) does so itself.
    Heartbeat = 0xf6,
    /// Switches reports on the speed on or off: one byte.
    ToggleStatistics = 0xf7,
    /// Unplugs the keyboard and the mouse, and plugs them in again.
    UsbReset = 0xf8,
    /// Says goodbye. [`Console::close`](crate::Console::close) does so itself.
    WindowClose = 0xf9,
    /// Announces other pixels. The controller was seen to stop sending after it.
    ChangePixelDepth = 0xfa,
    /// Starts the server from the controller's own memory card.
    VflashBoot = 0xfb,
    /// Says that nobody types into the console now.
    LostFocus = 0xfc,
}

impl ClientOp {
    pub(crate) fn encode(self, arguments: &[u8]) -> Vec<u8> {
        [&[ENVELOPE, 0, self as u8], arguments].concat()
    }
}

/// Why the controller ends a console. Only one of the numbers is known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShutdownReason(pub u8);

impl ShutdownReason {
    /// Whether the controller only wonders if the console is still there. It goes on once it hears from it, which
    /// [`Console`](crate::Console) sees to.
    #[must_use]
    pub fn is_recoverable(self) -> bool {
        self.0 == 15
    }
}

/// The answer to the question for the second token. It lacks the zero that every other message to the controller has.
pub(crate) fn second_token(token: &str) -> Result<Vec<u8>> {
    if !token.is_ascii() || token.len() > TOKEN_FIELD {
        return Err(Error::Parse("the second token is none".into()));
    }
    let mut message = vec![ENVELOPE, SECOND_TOKEN];
    message.extend(token.as_bytes());
    message.resize(2 + TOKEN_FIELD, 0);
    Ok(message)
}

/// Reads a message of the vendor's. `None` for a piece of VNC, which may begin with the same byte: only a message that is known
/// and as long as it has to be is the vendor's.
pub(crate) fn read(message: &[u8]) -> Option<ConsoleEvent> {
    let [ENVELOPE, code, payload @ ..] = message else {
        return None;
    };
    let fits = match *code {
        // Sharing begins; the question for the second token.
        0xa4 | SECOND_TOKEN => payload.is_empty(),
        // Power, sharing agreed to, what the server starts from, lockdown, the end, lamps.
        0xa1 | 0xa6 | 0xa7 | 0xa8 | 0xa9 | 0xb2 => payload.len() == 1,
        // Pictures in a second.
        0xab => payload.len() == 2,
        // Somebody left.
        0xad => payload.len() == 4,
        // Reports on the speed.
        0xaa => payload.len() == 6,
        // Who the console belongs to.
        0xac => payload.len() >= 44,
        // Somebody came, and has a name and an address.
        0xa2 => payload.len() >= 4 + 256 + 64,
        // Something said, somebody asking to share.
        0xa3 | 0xa5 => payload.len() >= 4 + 256,
        // Pictures, and the memory card.
        0xae | 0xaf | 0xb1 => true,
        _ => false,
    };
    if !fits {
        return None;
    }
    let number = |at: usize| {
        let bytes = payload
            .get(at..at + 4)
            .and_then(|bytes| bytes.try_into().ok());
        u32::from_le_bytes(bytes.unwrap_or_default())
    };
    Some(match (code, payload) {
        (0xa1, &[state]) => ConsoleEvent::HostPower(state),
        (0xa4, _) => ConsoleEvent::SessionShared,
        (0xa9, &[reason]) => ConsoleEvent::ShuttingDown(ShutdownReason(reason)),
        (0xb2, &[lamps]) => ConsoleEvent::KeyboardLamps(lamps),
        // Before these is a token for coming back.
        (0xac, _) => ConsoleEvent::Identity {
            client_id: number(36),
            privileges: number(40),
        },
        _ => ConsoleEvent::Vendor {
            code: *code,
            payload: payload.to_vec(),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_to_the_controller_have_a_zero_but_for_the_second_token() {
        assert_eq!(ClientOp::WindowClose.encode(&[]), [0xf7, 0, 0xf9]);
        assert_eq!(ClientOp::ToggleStatistics.encode(&[1]), [0xf7, 0, 0xf7, 1]);

        let token = "186185067163102139123171";
        let message = second_token(token).unwrap();
        assert_eq!(message.len(), 34);
        assert_eq!(message[..2], [0xf7, 0xb3]);
        assert_eq!(&message[2..26], token.as_bytes());
        assert_eq!(message[26..], [0; 8]);
        assert!(second_token(&"9".repeat(33)).is_err());
    }

    #[test]
    fn who_the_console_belongs_to_is_read_with_the_lowest_byte_first() {
        let mut message = vec![0; 46];
        message[..2].copy_from_slice(&[0xf7, 0xac]);
        message[38..42].copy_from_slice(&[0x34, 0x12, 0, 0]);
        message[42..46].copy_from_slice(&[0xf3, 1, 0, 0]);
        message.extend(b"root\0");
        assert!(matches!(
            read(&message),
            Some(ConsoleEvent::Identity {
                client_id: 0x1234,
                privileges: 499
            })
        ));
        assert!(read(&message[..45]).is_none());
    }

    #[test]
    fn only_a_message_that_is_as_long_as_it_has_to_be_is_the_vendors() {
        assert!(matches!(
            read(&[0xf7, 0xa4]),
            Some(ConsoleEvent::SessionShared)
        ));
        assert!(matches!(
            read(&[0xf7, 0xa1, 1]),
            Some(ConsoleEvent::HostPower(1))
        ));
        assert!(matches!(
            read(&[0xf7, 0xb2, 3]),
            Some(ConsoleEvent::KeyboardLamps(3))
        ));
        assert!(matches!(
            read(&[0xf7, 0xb3]),
            Some(ConsoleEvent::Vendor { code: 0xb3, .. })
        ));
        let pieces: [&[u8]; 8] = [
            &[],
            &[0xf7],
            &[0, 0xa4],
            &[0xf7, 0xa4, 0],
            &[0xf7, 0xa9],
            &[0xf7, 0xab, 0x10],
            &[0xf7, 0xac, 0x11, 0x22],
            &[0xf7, 0x7e, 1, 2],
        ];
        for piece in pieces {
            assert!(read(piece).is_none(), "{piece:x?}");
        }
    }

    #[test]
    fn one_reason_for_an_end_is_only_a_question() {
        for (reason, asks) in [(15, true), (3, false), (0, false)] {
            let Some(ConsoleEvent::ShuttingDown(told)) = read(&[0xf7, 0xa9, reason]) else {
                panic!("it is not read as an end");
            };
            assert_eq!(told.is_recoverable(), asks);
        }
    }
}
