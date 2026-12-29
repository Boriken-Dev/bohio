//! What scrcpy's server sends, as bytes: the picture and the sound in packets, and the phone's clipboard.
//!
//! The picture's stream is a codec's name in four bytes and then heads of twelve bytes. A head whose first bit is set says the
//! size of the picture that follows. Every other one belongs to a packet: two bits say that it sets a decoder up or that
//! decoding can begin with it, the rest is when it is shown, in microseconds, and then come four bytes of length. The sound's
//! stream is the same without sizes. Every number has its high byte first.

use std::io::{Error, ErrorKind, Read, Result};

const SIZE: u64 = 1 << 63;
const SETUP: u64 = 1 << 62;
const KEY: u64 = 1 << 61;

/// The most bytes in one packet: a phone's largest pictures take a few.
const LARGEST: u32 = 32 * 1024 * 1024;

/// The most bytes of text in one message (`MESSAGE_MAX_SIZE`).
const TEXT: u32 = 256 * 1024;

fn wrong(what: &str) -> Error {
    Error::new(ErrorKind::InvalidData, what.to_owned())
}

fn number(stream: &mut impl Read) -> Result<u32> {
    let mut bytes = [0; 4];
    stream.read_exact(&mut bytes)?;
    Ok(u32::from_be_bytes(bytes))
}

fn block(stream: &mut impl Read, length: u32, most: u32) -> Result<Vec<u8>> {
    if length > most {
        return Err(wrong("the phone sent a length that cannot be"));
    }
    let mut data = vec![0; length as usize];
    stream.read_exact(&mut data)?;
    Ok(data)
}

/// The phone's name, which comes first on the first stream.
pub(crate) fn name(stream: &mut impl Read) -> Result<String> {
    let mut field = [0; 64];
    stream.read_exact(&mut field)?;
    let length = field.iter().position(|byte| *byte == 0).unwrap_or(64);
    Ok(String::from_utf8_lossy(&field[..length]).into_owned())
}

/// The codec's name as the server writes it, without the zeros before a short one. `None` when the phone cannot give what was
/// asked for.
pub(crate) fn codec(stream: &mut impl Read) -> Result<Option<String>> {
    let mut id = [0; 4];
    stream.read_exact(&mut id)?;
    let name: Vec<u8> = id.into_iter().skip_while(|byte| *byte == 0).collect();
    if name.len() < 2 {
        return Ok(None);
    }
    if !name.iter().all(u8::is_ascii_alphanumeric) {
        return Err(wrong("what answers is not scrcpy's server"));
    }
    Ok(Some(String::from_utf8_lossy(&name).into_owned()))
}

/// The next of a picture or of sound.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Next {
    /// The pictures that follow have this size.
    Size(u32, u32),
    /// What sets a decoder up.
    Setup(Vec<u8>),
    Packet {
        at_us: u64,
        key: bool,
        data: Vec<u8>,
    },
}

pub(crate) fn next(stream: &mut impl Read) -> Result<Next> {
    let mut head = [0; 12];
    stream.read_exact(&mut head)?;
    let [a, b, c, d, e, f, g, h, length @ ..] = head;
    let first = u64::from_be_bytes([a, b, c, d, e, f, g, h]);
    let length = u32::from_be_bytes(length);
    if first & SIZE != 0 {
        let width = u32::from_be_bytes([e, f, g, h]);
        // Coordinates are sent back in 16 bits.
        if [width, length]
            .iter()
            .any(|side| *side == 0 || *side > 0xffff)
        {
            return Err(wrong("the phone sent a size that cannot be"));
        }
        return Ok(Next::Size(width, length));
    }
    let data = block(stream, length, LARGEST)?;
    if first & SETUP != 0 {
        return Ok(Next::Setup(data));
    }
    Ok(Next::Packet {
        at_us: first & !KEY,
        key: first & KEY != 0,
        data,
    })
}

/// What the phone says beside its picture.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Said {
    /// Something was copied there.
    Clipboard(String),
    /// The clipboard that was sent with this number is there.
    Took(u64),
    /// What a keyboard is told, which nobody asked for.
    Other,
}

pub(crate) fn said(stream: &mut impl Read) -> Result<Said> {
    let mut kind = [0];
    stream.read_exact(&mut kind)?;
    match kind {
        [0] => {
            let length = number(stream)?;
            let text = block(stream, length, TEXT)?;
            Ok(Said::Clipboard(String::from_utf8_lossy(&text).into_owned()))
        }
        [1] => {
            let mut sequence = [0; 8];
            stream.read_exact(&mut sequence)?;
            Ok(Said::Took(u64::from_be_bytes(sequence)))
        }
        [2] => {
            let mut head = [0; 4];
            stream.read_exact(&mut head)?;
            block(
                stream,
                u32::from(u16::from_be_bytes([head[2], head[3]])),
                TEXT,
            )?;
            Ok(Said::Other)
        }
        _ => Err(wrong("the phone said something nobody knows")),
    }
}

/// How many frames of sound at 48000 a second a packet of Opus holds (RFC 6716, 3.1 and 3.2).
pub(crate) fn opus_frames(packet: &[u8]) -> u64 {
    let Some(&first) = packet.first() else {
        return 0;
    };
    let config = first >> 3;
    let each = match config {
        0..=11 => [480, 960, 1920, 2880][usize::from(config % 4)],
        12..=15 => [480, 960][usize::from(config % 2)],
        _ => [120, 240, 480, 960][usize::from(config % 4)],
    };
    let count = match first & 3 {
        0 => 1,
        1 | 2 => 2,
        _ => u64::from(packet.get(1).map_or(0, |second| second & 63)),
    };
    each * count
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The first bytes of a phone's stream, as they were recorded: its name, and a picture of 368 by 800 in H.264.
    #[test]
    fn a_recorded_beginning_is_read() {
        let mut bytes = b"SM-S928U".to_vec();
        bytes.resize(64, 0);
        bytes.extend(b"h264\x80\0\0\0\0\0\x01\x70\0\0\x03\x20");
        let mut stream = bytes.as_slice();
        assert_eq!(name(&mut stream).unwrap(), "SM-S928U");
        assert_eq!(codec(&mut stream).unwrap().as_deref(), Some("h264"));
        assert_eq!(next(&mut stream).unwrap(), Next::Size(368, 800));
        assert!(stream.is_empty());
    }

    #[test]
    fn setup_a_key_and_what_follows_are_told_apart() {
        // The heads are recorded, with lengths made short.
        let mut stream: &[u8] = &[
            0x40, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0x67, 0x64, //
            0x20, 0, 0, 0x0f, 0xc4, 0x3e, 0xea, 0x43, 0, 0, 0, 1, 0x65, //
            0, 0, 0, 0x0f, 0xc4, 0x3f, 0x7c, 0xb7, 0, 0, 0, 1, 0x41,
        ];
        assert_eq!(next(&mut stream).unwrap(), Next::Setup(vec![0x67, 0x64]));
        let packet = |at_us, key, byte| Next::Packet {
            at_us,
            key,
            data: vec![byte],
        };
        assert_eq!(
            next(&mut stream).unwrap(),
            packet(0xf_c43e_ea43, true, 0x65)
        );
        assert_eq!(
            next(&mut stream).unwrap(),
            packet(0xf_c43f_7cb7, false, 0x41)
        );
        assert_eq!(
            next(&mut stream).unwrap_err().kind(),
            ErrorKind::UnexpectedEof
        );
    }

    #[test]
    fn lengths_and_sizes_that_cannot_be_are_refused() {
        let mut long: &[u8] = &[0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0, 0, 0];
        assert_eq!(next(&mut long).unwrap_err().kind(), ErrorKind::InvalidData);
        let mut none: &[u8] = &[0x80, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];
        assert_eq!(next(&mut none).unwrap_err().kind(), ErrorKind::InvalidData);
        let mut text: &[u8] = &[0, 0x7f, 0, 0, 0];
        assert_eq!(said(&mut text).unwrap_err().kind(), ErrorKind::InvalidData);
    }

    #[test]
    fn a_stream_the_phone_cannot_give_is_no_codec() {
        assert_eq!(codec(&mut [0; 4].as_slice()).unwrap(), None);
        assert_eq!(
            codec(&mut b"\0raw".as_slice()).unwrap().as_deref(),
            Some("raw")
        );
        assert!(codec(&mut b"HTTP/1.1".as_slice()).is_ok());
        assert!(codec(&mut b"\xff\xfe\x01\x02".as_slice()).is_err());
    }

    #[test]
    fn the_phone_says_what_was_copied() {
        let mut stream: &[u8] = b"\0\0\0\0\x03a\xc3\xb1\x01\0\0\0\0\0\0\0\x07\x02\0\x01\0\x01x";
        assert_eq!(said(&mut stream).unwrap(), Said::Clipboard("añ".to_owned()));
        assert_eq!(said(&mut stream).unwrap(), Said::Took(7));
        assert_eq!(said(&mut stream).unwrap(), Said::Other);
        assert!(stream.is_empty());
    }

    #[test]
    fn a_packet_of_opus_says_how_long_it_is() {
        // CELT, fullband, 20 ms, one frame: what phones send.
        assert_eq!(opus_frames(&[0xfc, 0]), 960);
        assert_eq!(opus_frames(&[0xfd]), 1920);
        assert_eq!(opus_frames(&[0xff, 3]), 2880);
        assert_eq!(opus_frames(&[]), 0);
    }
}
