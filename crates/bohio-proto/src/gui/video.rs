// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A desktop's picture as the video its source already has. A host that serves it says so in
//! [`Ready::serves`](super::Ready::serves).

use serde::{Deserialize, Serialize};

use super::DisplayId;

/// The word of [`Ready::serves`](super::Ready::serves) for video.
pub const VIDEO: &str = "video";

/// The client's `0x30` frame: send the video of a display. One that was sent before is replaced.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoOn {
    /// Matches the answer.
    pub seq: u64,
    /// The display; the primary one when absent.
    #[serde(default)]
    pub display: Option<DisplayId>,
    /// The codecs the client decodes, the best first: `h264`, `hevc`, `av1`, `vp9`, `vp8`.
    pub codecs: Vec<String>,
}

/// The client's `0x31` frame: send no more of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoOff {
    /// Matches the answer, a [`VideoOver`].
    pub seq: u64,
}

/// The client's `0x32` frame: this packet, and those before it, arrived and were taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoAck {
    /// The packet's number.
    pub packet: u64,
}

/// The client's `0x33` frame: the decoder lost its place and needs a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoKey {
    /// Matches the answer, a [`Done`](super::Done): it was asked for.
    pub seq: u64,
}

/// The host's `0x24` frame: how the packets that follow are to be decoded. It comes again when that changes, and the packet
/// after it is a key. What is absent the host does not know.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoBegins {
    /// The `seq` of the [`VideoOn`].
    pub seq: u64,
    /// The codec, as [`VideoOn::codecs`] names it.
    pub codec: String,
    /// Width of the picture in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// How the units of H.264 and HEVC are framed: `annexb` (after start codes) or `length`.
    #[serde(default)]
    pub framing: Option<String>,
    /// The bytes of each length, for `length`.
    #[serde(default)]
    pub length_size: Option<u32>,
    /// What the decoder is set up with before the first packet; empty when the packets carry it.
    #[serde(with = "crate::codec::bytes", default)]
    pub setup: Vec<u8>,
    /// How far the picture has to be turned clockwise to be upright: 0, 90, 180 or 270 degrees.
    #[serde(default)]
    pub rotation: Option<u32>,
    /// The matrix of its colours: `bt709`.
    #[serde(default)]
    pub matrix: Option<String>,
    /// `limited` or `full`.
    #[serde(default)]
    pub range: Option<String>,
    /// Their primaries.
    #[serde(default)]
    pub primaries: Option<String>,
    /// Their transfer.
    #[serde(default)]
    pub transfer: Option<String>,
}

/// The host's `0x25` frame: a coded picture. Its bytes follow in [`GuiOutput::Data`](super::GuiOutput::Data) frames.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoPacket {
    /// Its number, which goes up by one within a stream; for a [`VideoAck`].
    pub packet: u64,
    /// When it is shown, in microseconds since the video was asked for.
    pub at_us: u64,
    /// Decoding can begin with it.
    #[serde(default)]
    pub key: bool,
    /// How many packets were left out before it because the link was slow. It is then a key.
    #[serde(default)]
    pub dropped: u32,
    /// How many bytes follow.
    pub length: u64,
}

/// The host's `0x26` frame: no more video follows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoOver {
    /// The `seq` of the [`VideoOff`], or of the [`VideoOn`] when it ended by itself after it began.
    pub seq: u64,
    /// Why it ended by itself, for a person.
    #[serde(default)]
    pub reason: Option<String>,
}
