// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A desktop's picture as the source has it already coded, for somebody who decodes it elsewhere.
//!
//! A phone, or a machine with an encoder of its own, sends video. Handed on as it is, nothing is decoded and coded again on
//! the way.

use guatiao::library::ProviderError;
use guatiao::{Bytes, FromValue, Schema, ToValue};

use crate::model::Ending;

/// Which video is wanted.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Default, PartialEq, Eq)]
#[map(crate = ::guatiao)]
#[non_exhaustive]
pub struct VideoWanted {
    /// The display; the primary one when absent.
    pub display: Option<String>,
    /// The codecs whoever watches can decode ([`crate::vocab::video`]), the best first. A source that has none of them says
    /// so and gives no other.
    #[map(default)]
    pub codecs: Vec<String>,
}

impl VideoWanted {
    /// The video of `display` in one of `codecs`, the best first.
    #[must_use]
    pub fn of(display: Option<&str>, codecs: &[&str]) -> Self {
        Self {
            display: display.map(str::to_owned),
            codecs: codecs.iter().map(|&codec| codec.to_owned()).collect(),
        }
    }
}

/// How the packets that follow are to be decoded. What is absent the source does not know.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Default, PartialEq, Eq)]
#[map(crate = ::guatiao)]
#[non_exhaustive]
pub struct VideoFormat {
    /// The codec ([`crate::vocab::video`]).
    pub codec: String,
    /// Width of the picture in pixels.
    pub width: u64,
    /// Height in pixels.
    pub height: u64,
    /// How the units of H.264 and HEVC are framed ([`crate::vocab::video`]).
    pub framing: Option<String>,
    /// The bytes of each length, for units framed by their length.
    pub length_size: Option<u64>,
    /// What the decoder is set up with before the first packet, where the packets do not carry it.
    pub setup: Option<Bytes>,
    /// How far the picture has to be turned clockwise to be upright: 0, 90, 180 or 270 degrees.
    pub rotation: Option<u64>,
    /// The matrix, range, primaries and transfer of its colours, by the names of ITU-T H.273's common use: `bt709`,
    /// `limited`.
    pub matrix: Option<String>,
    /// See `matrix`.
    pub range: Option<String>,
    /// See `matrix`.
    pub primaries: Option<String>,
    /// See `matrix`.
    pub transfer: Option<String>,
}

impl VideoFormat {
    /// Video in `codec` of `width` by `height` pixels, with nothing else known.
    #[must_use]
    pub fn new(codec: &str, width: u64, height: u64) -> Self {
        Self {
            codec: codec.to_owned(),
            width,
            height,
            ..Self::default()
        }
    }
}

/// One coded picture.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Default, PartialEq, Eq)]
#[map(crate = ::guatiao)]
pub struct VideoPacket {
    /// When it is shown, in microseconds since the video was asked for.
    pub at_us: u64,
    /// Decoding can begin with it.
    #[map(default)]
    pub key: bool,
    /// The picture as the encoder wrote it.
    pub data: Bytes,
}

/// What came since the last call.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Default, PartialEq, Eq)]
#[map(crate = ::guatiao)]
#[non_exhaustive]
pub struct VideoSeen {
    /// The packets, in the order they are decoded in. None when nothing came in time: a still screen sends nothing.
    #[map(default)]
    pub packets: Vec<VideoPacket>,
    /// How many packets were left out before these because nobody read in time. The first that follows is then a `key`.
    #[map(default)]
    pub dropped: u64,
    /// The packets are of another format from here on, and the first of them is a `key`.
    pub format: Option<VideoFormat>,
    /// The video is over, and why.
    pub ended: Option<Ending>,
}

/// Somebody watching a desktop's video. It is apart from the desktop's session, so that waiting for a picture holds up
/// nothing else; it is over when that session is.
#[guatiao::kind(object, name = "bohio_video_session")]
pub trait VideoSession: Send + Sync {
    /// How the first packets are to be decoded. The first of them is a `key`.
    ///
    /// # Errors
    ///
    /// `GONE` when it is over.
    fn format(&self) -> Result<VideoFormat, ProviderError>;

    /// What came since the last call, waiting up to `wait_ms` for something. A source keeps a bounded number of packets for
    /// one that is slow to ask; past it, everything up to the next `key` is left out. Once it is over every call says so at
    /// once.
    ///
    /// # Errors
    ///
    /// `INTERNAL`.
    fn read(&self, wait_ms: u64) -> Result<VideoSeen, ProviderError>;

    /// Asks for a `key` soon: whoever decodes lost its place. A source that cannot ask its encoder does nothing.
    ///
    /// # Errors
    ///
    /// `GONE` when it is over.
    fn want_key(&self) -> Result<(), ProviderError> {
        Ok(())
    }
}
