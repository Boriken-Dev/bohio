// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The sound a desktop makes, for somebody who listens from elsewhere.

use guatiao::library::ProviderError;
use guatiao::{Bytes, FromValue, Schema, ToValue};

use crate::model::Ending;

/// How sound is wanted.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Default, PartialEq, Eq)]
#[map(crate = ::guatiao)]
#[non_exhaustive]
pub struct SoundWanted {
    /// The codecs whoever listens can play ([`crate::vocab::sound`]), the best first. With none, or none the source has,
    /// it gives [`crate::vocab::sound::PCM_S16LE`].
    #[map(default)]
    pub codecs: Vec<String>,
}

impl SoundWanted {
    /// Sound in one of `codecs`, the best first.
    #[must_use]
    pub fn of(codecs: &[&str]) -> Self {
        Self {
            codecs: codecs.iter().map(|&codec| codec.to_owned()).collect(),
        }
    }
}

/// How the packets that follow are to be read, and what is heard in them.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Default, PartialEq, Eq)]
#[map(crate = ::guatiao)]
pub struct SoundFormat {
    /// The codec ([`crate::vocab::sound`]).
    pub codec: String,
    /// Frames a second.
    pub rate: u64,
    /// How many channels a frame has, interleaved.
    pub channels: u64,
    /// Whose sound it is ([`crate::vocab::sound`]): this session's alone, or the whole computer's, programs that are not on
    /// the screen included. Absent when the source cannot tell.
    pub scope: Option<String>,
}

/// A piece of sound.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Default, PartialEq, Eq)]
#[map(crate = ::guatiao)]
pub struct SoundPacket {
    /// When it begins, in microseconds since the session was opened.
    pub at_us: u64,
    /// How many frames it holds.
    pub frames: u64,
    /// The sound in the session's codec. Empty for frames of silence.
    pub data: Bytes,
}

/// What was heard since the last call.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Default, PartialEq, Eq)]
#[map(crate = ::guatiao)]
#[non_exhaustive]
pub struct SoundHeard {
    /// The packets, in order. None when nothing came in time, which is not silence.
    #[map(default)]
    pub packets: Vec<SoundPacket>,
    /// How many frames were lost before these packets because nobody read in time.
    #[map(default)]
    pub dropped: u64,
    /// The packets are of another format from here on: the output device is another.
    pub format: Option<SoundFormat>,
    /// The sound is over, and why.
    pub ended: Option<Ending>,
}

/// Somebody listening to a desktop. It is apart from the desktop's session, so that waiting for sound holds up no picture;
/// it is over when that session is.
#[guatiao::kind(object, name = "bohio_sound_session")]
pub trait SoundSession: Send + Sync {
    /// How the first packets are to be read.
    ///
    /// # Errors
    ///
    /// `GONE` when it is over.
    fn format(&self) -> Result<SoundFormat, ProviderError>;

    /// What was heard since the last call, waiting up to `wait_ms` for something. A source keeps no more than a second for
    /// one that is slow to ask, and says how much it dropped. Once it is over every call says so at once.
    ///
    /// # Errors
    ///
    /// `INTERNAL`.
    fn read(&self, wait_ms: u64) -> Result<SoundHeard, ProviderError>;
}
