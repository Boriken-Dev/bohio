//! Bounds on what the server sends where the protocol libraries set none.

use ironrdp_core::{Decode as _, DecodeResult, ReadCursor};
use ironrdp_pdu::fast_path::{FastPathHeader, FastPathUpdatePdu, Fragmentation, UpdateCode};
use ironrdp_pdu::mcs::SendDataIndicationCtx;
use ironrdp_pdu::rdp::headers::{CompressionFlags, IoChannelPdu, ShareDataPdu, decode_io_channel};
use ironrdp_pdu::{Action, PduHint};

/// The longest screen update put together from its parts. The client offers to take 8 MiB.
const UPDATE: usize = 16 * 1024 * 1024;

/// How many pointer pictures the server may keep here. The client offers to keep 32.
const POINTERS: u16 = 256;

/// One sign-in message: a DER sequence whose length takes two bytes at most, so 64 KiB, which holds a ticket with its
/// account's groups many times over. A longer one is refused before room is made for it.
#[derive(Debug)]
pub(crate) struct SignInMessage;

impl PduHint for SignInMessage {
    fn find_size(&self, bytes: &[u8]) -> DecodeResult<Option<(bool, usize)>> {
        let length = match *bytes {
            [] | [0x30] | [0x30, 0x81] | [0x30, 0x82] | [0x30, 0x82, _] => return Ok(None),
            [0x30, short @ 0..=0x7F, ..] => 2 + usize::from(short),
            [0x30, 0x81, length, ..] => 3 + usize::from(length),
            [0x30, 0x82, high, low, ..] => 4 + usize::from(u16::from_be_bytes([high, low])),
            _ => {
                return Err(ironrdp_core::invalid_field_err!(
                    "TsRequest",
                    "not a sign-in message, or too long a one"
                ));
            }
        };
        Ok(Some((true, length)))
    }
}

/// Looks at each frame before the session takes it in.
pub(crate) struct Guard {
    io_channel: u16,
    /// The bytes of the update whose parts are still coming.
    parts: usize,
}

const TOO_MUCH: &str = "the server sent a screen update that is too large";
const UNREADABLE: &str = "the server sent a screen update that cannot be read";
const POINTER: &str = "the server sent more pointer pictures than it may";

/// The pointer picture's place in the cache, `at` bytes into `data`.
fn place(data: &[u8], at: usize) -> Result<(), &'static str> {
    let bytes = data.get(at..at + 2).ok_or(UNREADABLE)?;
    if u16::from_le_bytes([bytes[0], bytes[1]]) < POINTERS {
        Ok(())
    } else {
        Err(POINTER)
    }
}

impl Guard {
    pub(crate) fn new(io_channel: u16) -> Self {
        Self {
            io_channel,
            parts: 0,
        }
    }

    pub(crate) fn check(&mut self, action: Action, frame: &[u8]) -> Result<(), &'static str> {
        match action {
            Action::FastPath => self.fast(frame),
            Action::X224 => self.slow(frame),
        }
    }

    fn fast(&mut self, frame: &[u8]) -> Result<(), &'static str> {
        let mut rest = ReadCursor::new(frame);
        FastPathHeader::decode(&mut rest).map_err(|_| UNREADABLE)?;
        while !rest.is_empty() {
            let update = FastPathUpdatePdu::decode(&mut rest).map_err(|_| UNREADABLE)?;
            let packed = |flags: CompressionFlags| flags.contains(CompressionFlags::COMPRESSED);
            if update.compression_flags.is_some_and(packed) {
                return Err(UNREADABLE);
            }
            match update.fragmentation {
                Fragmentation::Single | Fragmentation::First => {
                    match update.update_code {
                        UpdateCode::ColorPointer => place(update.data, 0)?,
                        UpdateCode::NewPointer | UpdateCode::LargePointer => {
                            place(update.data, 2)?;
                        }
                        _ => {}
                    }
                    self.parts = update.data.len();
                }
                Fragmentation::Next | Fragmentation::Last => {
                    self.parts = self.parts.saturating_add(update.data.len());
                    if self.parts > UPDATE {
                        return Err(TOO_MUCH);
                    }
                }
            }
        }
        Ok(())
    }

    /// Pointer pictures may also come the slow way, several messages in one frame.
    fn slow(&mut self, frame: &[u8]) -> Result<(), &'static str> {
        let Ok(indication) = ironrdp_pdu::mcs::decode_send_data_indication(frame) else {
            return Ok(());
        };
        if indication.channel_id != self.io_channel {
            return Ok(());
        }
        let mut data = indication.user_data;
        while !data.is_empty() {
            let length = data
                .get(..2)
                .map_or(0, |b| usize::from(u16::from_le_bytes([b[0], b[1]])));
            let (part, rest) = match data.split_at_checked(length) {
                Some(split) if length > 0 => split,
                _ => (data, &[][..]),
            };
            let decoded = decode_io_channel(SendDataIndicationCtx {
                initiator_id: indication.initiator_id,
                channel_id: indication.channel_id,
                user_data: part,
            });
            if let Ok(IoChannelPdu::Data(message)) = decoded
                && let ShareDataPdu::Pointer(pointer) = &message.pdu
            {
                // The message's kind in two bytes, two of padding, then the picture.
                match pointer.first() {
                    Some(0x06) => place(pointer, 4)?,
                    Some(0x08 | 0x09) => place(pointer, 6)?,
                    _ => {}
                }
            }
            data = rest;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fast-path output frame of one update: its header byte, then the data.
    fn frame(update: u8, data: &[u8]) -> Vec<u8> {
        let length = 1 + 2 + 1 + 2 + data.len();
        let mut frame = vec![0];
        frame.extend(u16::try_from(length | 0x8000).unwrap().to_be_bytes());
        frame.push(update);
        frame.extend(u16::try_from(data.len()).unwrap().to_le_bytes());
        frame.extend(data);
        frame
    }

    #[test]
    fn an_update_in_endless_parts_is_refused() {
        let mut guard = Guard::new(1003);
        let part = vec![0; 16_000];
        // A bitmap update's first part, then more that are never the last.
        assert_eq!(guard.check(Action::FastPath, &frame(0x21, &part)), Ok(()));
        let more = frame(0x31, &part);
        let refused = (0..2000).find_map(|_| guard.check(Action::FastPath, &more).err());
        assert_eq!(refused, Some(TOO_MUCH));
    }

    #[test]
    fn a_pointer_kept_far_out_is_refused() {
        let mut guard = Guard::new(1003);
        // A colour pointer, which begins with its place in the cache.
        let near = frame(0x09, &[31, 0, 0, 0]);
        let far = frame(0x09, &[0, 1, 0, 0]);
        assert_eq!(guard.check(Action::FastPath, &near), Ok(()));
        assert_eq!(guard.check(Action::FastPath, &far), Err(POINTER));
    }

    #[test]
    fn a_sign_in_message_of_gigabytes_is_refused_before_it_is_read() {
        let claims_two_gigabytes = [0x30, 0x84, 0x7f, 0xff, 0xff, 0xff];
        assert!(SignInMessage.find_size(&claims_two_gigabytes).is_err());
        assert_eq!(SignInMessage.find_size(&[0x30]).unwrap(), None);
        assert_eq!(
            SignInMessage.find_size(&[0x30, 2]).unwrap(),
            Some((true, 4))
        );
        let longest = [0x30, 0x82, 0xff, 0xff];
        assert_eq!(
            SignInMessage.find_size(&longest).unwrap(),
            Some((true, 65_539))
        );
        assert!(SignInMessage.find_size(b"SSH-2.0").is_err());
    }
}
