// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What a desktop has beside its picture: its clipboard in more formats than text, and its sound. A host that serves them
//! says so in [`Ready::serves`](super::Ready::serves).

use serde::{Deserialize, Serialize};

use crate::error::Error;

/// The word of [`Ready::serves`](super::Ready::serves) for the clipboard in its formats.
pub const CLIPBOARD_FORMATS: &str = "clipboard_formats";
/// The word of [`Ready::serves`](super::Ready::serves) for sound.
pub const SOUND: &str = "sound";

/// The client's `0x18` frame: which formats the clipboard holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardAsk {
    /// Matches the answer.
    pub seq: u64,
}

/// The client's `0x19` frame: what the clipboard holds in these formats.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardFetch {
    /// Matches the answer.
    pub seq: u64,
    /// The MIME types wanted, the most wanted first.
    pub formats: Vec<String>,
}

/// The client's `0x1a` frame: replaces everything the clipboard holds by the same content in these formats. Its bytes
/// follow in `0x1b` frames, one part after the other; other requests may come between them, but no second one of these.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardPut {
    /// Matches the answer.
    pub seq: u64,
    /// The parts that follow.
    pub items: Vec<ClipboardPart>,
}

/// One format of a clipboard's content, whose bytes follow the header it is in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardPart {
    /// Its MIME type.
    pub format: String,
    /// How many bytes it takes.
    pub length: u64,
}

/// One format a clipboard holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardFormat {
    /// Its MIME type.
    pub format: String,
    /// How many bytes it takes, when the host knows.
    #[serde(default)]
    pub size: Option<u64>,
}

/// The host's `0x0c` frame: which formats the clipboard holds.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ClipboardHolds {
    /// The request's `seq`.
    pub seq: u64,
    /// Another number whenever the clipboard holds something else.
    pub revision: u64,
    /// Whoever copied it asked that it is not kept, as password managers do.
    #[serde(default)]
    pub private: bool,
    /// The formats, the best first.
    #[serde(default)]
    pub formats: Vec<ClipboardFormat>,
}

impl ClipboardHolds {
    /// The answer to the request `seq`.
    #[must_use]
    pub fn new(seq: u64, revision: u64, private: bool, formats: Vec<ClipboardFormat>) -> Self {
        Self {
            seq,
            revision,
            private,
            formats,
        }
    }
}

/// The host's `0x0d` frame: what the clipboard held at one moment. The bytes of `items` follow in `0x03` frames, one part
/// after the other.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ClipboardHeader {
    /// The request's `seq`.
    pub seq: u64,
    /// The number [`ClipboardHolds::revision`] had at that moment.
    pub revision: u64,
    /// As [`ClipboardHolds::private`].
    #[serde(default)]
    pub private: bool,
    /// The parts that follow.
    #[serde(default)]
    pub items: Vec<ClipboardPart>,
    /// The formats that are more than the host sends.
    #[serde(default)]
    pub left_out: Vec<ClipboardFormat>,
}

impl ClipboardHeader {
    /// The answer to the request `seq`, with nothing in it.
    #[must_use]
    pub fn new(seq: u64, revision: u64, private: bool) -> Self {
        Self {
            seq,
            revision,
            private,
            ..Self::default()
        }
    }
}

/// The host's `0x0e` frame: which formats of a [`ClipboardPut`] the clipboard took.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardTaken {
    /// The request's `seq`.
    pub seq: u64,
    /// The MIME types.
    pub formats: Vec<String>,
}

/// The client's `0x1c` frame: send what the desktop plays. One that was sent before is replaced.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SoundOn {
    /// Matches the answer.
    pub seq: u64,
    /// The codecs the client plays, the best first; plain samples (`pcm_s16le`) when it is empty.
    #[serde(default)]
    pub codecs: Vec<String>,
}

/// The client's `0x1d` frame: send no more of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SoundOff {
    /// Matches the answer, a [`SoundOver`].
    pub seq: u64,
}

/// The host's `0x20` frame: how the sound that follows is to be read. It comes again when that changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SoundBegins {
    /// The `seq` of the [`SoundOn`].
    pub seq: u64,
    /// The codec: `pcm_s16le` or `opus`.
    pub codec: String,
    /// Frames a second.
    pub rate: u32,
    /// How many channels a frame has.
    pub channels: u32,
    /// Whose sound it is, `computer` or `session`, when the host can tell.
    #[serde(default)]
    pub scope: Option<String>,
}

/// The host's `0x22` frame: no more sound follows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SoundOver {
    /// The `seq` of the [`SoundOff`], or of the [`SoundOn`] when it ended by itself after it began.
    pub seq: u64,
    /// Why it ended by itself, for a person.
    #[serde(default)]
    pub reason: Option<String>,
}

/// The host's `0x21` frame: a piece of sound. Its body is no CBOR: when it begins, in microseconds since the sound was
/// asked for (8 bytes), its frames (4), the frames lost before it because the link was slow (4), all big-endian, and the
/// sound itself, which is empty for silence.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SoundPiece {
    /// When it begins, in microseconds since the sound was asked for.
    pub at_us: u64,
    /// How many frames it holds.
    pub frames: u32,
    /// How many frames were lost before it.
    pub dropped: u32,
    /// The sound; empty for silence.
    pub data: Vec<u8>,
}

impl SoundPiece {
    pub(super) fn write(&self) -> Vec<u8> {
        let mut body = Vec::with_capacity(16 + self.data.len());
        body.extend(self.at_us.to_be_bytes());
        body.extend(self.frames.to_be_bytes());
        body.extend(self.dropped.to_be_bytes());
        body.extend(&self.data);
        body
    }

    pub(super) fn read(body: &[u8]) -> Result<Self, Error> {
        let (at_us, rest) = body.split_first_chunk().ok_or(Error::Short)?;
        let (frames, rest) = rest.split_first_chunk().ok_or(Error::Short)?;
        let (dropped, data) = rest.split_first_chunk().ok_or(Error::Short)?;
        Ok(Self {
            at_us: u64::from_be_bytes(*at_us),
            frames: u32::from_be_bytes(*frames),
            dropped: u32::from_be_bytes(*dropped),
            data: data.to_vec(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::{GuiInput, GuiOutput, Ready, State};

    #[test]
    fn sound_and_clipboards_round_trip() {
        let part = ClipboardPart {
            format: "image/png".to_owned(),
            length: 1 << 33,
        };
        let mut header = ClipboardHeader::new(2, 9, true);
        header.items = vec![part.clone()];
        let piece = SoundPiece {
            at_us: 1 << 40,
            frames: 1,
            dropped: 480,
            data: vec![1, 2, 3, 4],
        };
        for frame in [
            GuiOutput::ClipboardHeader(header),
            GuiOutput::SoundPiece(piece.clone()),
            GuiOutput::SoundPiece(SoundPiece::default()),
            GuiOutput::SoundOver(SoundOver {
                seq: 3,
                reason: None,
            }),
        ] {
            assert_eq!(GuiOutput::decode(&frame.encode().unwrap()).unwrap(), frame);
        }
        for frame in [
            GuiInput::ClipboardPut(ClipboardPut {
                seq: 4,
                items: vec![part],
            }),
            GuiInput::Data(vec![0, 255]),
            GuiInput::SoundOn(SoundOn {
                seq: 5,
                codecs: Vec::new(),
            }),
        ] {
            assert_eq!(GuiInput::decode(&frame.encode().unwrap()).unwrap(), frame);
        }
        let mut short = GuiOutput::SoundPiece(piece).encode().unwrap();
        short.truncate(16);
        assert_eq!(GuiOutput::decode(&short), Err(Error::Short));
    }

    #[test]
    fn a_host_of_the_first_version_serves_nothing_more() {
        #[derive(Serialize)]
        struct First {
            session: &'static str,
            granted: Vec<&'static str>,
            state: State,
        }
        let first = crate::encode(&First {
            session: "default",
            granted: vec!["view"],
            state: State::default(),
        })
        .unwrap();
        let ready: Ready = crate::decode(&first).unwrap();
        assert!(ready.serves.is_empty() && !ready.serves(SOUND));
    }
}
