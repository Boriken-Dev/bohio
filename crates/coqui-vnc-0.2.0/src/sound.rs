//! The sound of a virtual machine, as QEMU sends it beside the picture.

use crate::number::{from_client, qemu};
use crate::wire::{Reader, Stop};

/// The most bytes of sound taken in one message.
const LARGEST: usize = 16 * 1024 * 1024;

/// The type of one sample.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Sample {
    /// Unsigned, 8 bits.
    U8,
    /// Signed, 8 bits.
    S8,
    /// Unsigned, 16 bits.
    U16,
    /// Signed, 16 bits.
    S16,
    /// Unsigned, 32 bits.
    U32,
    /// Signed, 32 bits.
    S32,
}

impl Sample {
    /// The bytes one sample takes.
    #[must_use]
    pub const fn size(self) -> usize {
        match self {
            Self::U8 | Self::S8 => 1,
            Self::U16 | Self::S16 => 2,
            Self::U32 | Self::S32 => 4,
        }
    }

    const fn number(self) -> u8 {
        match self {
            Self::U8 => 0,
            Self::S8 => 1,
            Self::U16 => 2,
            Self::S16 => 3,
            Self::U32 => 4,
            Self::S32 => 5,
        }
    }
}

/// The sound a client asks for. The server converts to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SoundFormat {
    /// The type of a sample.
    pub sample: Sample,
    /// Whether left and right take turns. Otherwise there is one channel.
    pub stereo: bool,
    /// How many samples of each channel make a second.
    pub rate: u32,
}

impl Default for SoundFormat {
    /// Stereo of signed 16-bit samples, 48 000 a second.
    fn default() -> Self {
        Self {
            sample: Sample::S16,
            stereo: true,
            rate: 48_000,
        }
    }
}

/// What happens to the sound.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Sound {
    /// Samples will follow.
    Started,
    /// Samples in the format asked for. QEMU writes them in the byte order of its host, which is little-endian nearly
    /// everywhere.
    Samples(Vec<u8>),
    /// No samples follow until it starts again.
    Ended,
}

/// Reads the rest of a sound message. `None` for an operation nobody has defined.
pub(crate) fn read(input: &mut Reader<'_>) -> Result<Option<Sound>, Stop> {
    Ok(match input.u16()? {
        0 => Some(Sound::Ended),
        1 => Some(Sound::Started),
        2 => {
            let size = input.u32()? as usize;
            if size > LARGEST {
                return Err(crate::Error::TooLarge {
                    what: "a piece of sound",
                    size: size as u64,
                }
                .into());
            }
            Some(Sound::Samples(input.bytes(size)?.to_vec()))
        }
        _ => None,
    })
}

pub(crate) fn start(format: SoundFormat, out: &mut Vec<u8>) {
    out.extend([from_client::QEMU, qemu::SOUND, 0, 2]);
    out.extend([format.sample.number(), 1 + u8::from(format.stereo)]);
    out.extend(format.rate.to_be_bytes());
    out.extend([from_client::QEMU, qemu::SOUND, 0, 0]);
}

pub(crate) fn stop(out: &mut Vec<u8>) {
    out.extend([from_client::QEMU, qemu::SOUND, 0, 1]);
}
