//! What a server tells, beside the picture.

use crate::clipboard::Clipboard;
use crate::decode::Cursor;
use crate::picture::Rect;
use crate::sound::Sound;

/// Something the server told.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Event {
    /// An update is complete: these parts of the picture have changed. None where it held only [`Event::Video`].
    Updated(Vec<Rect>),
    /// The picture has a new size or its screens a new layout. What both sizes have is kept.
    Resized {
        /// The new width.
        width: u16,
        /// The new height.
        height: u16,
        /// The screens the picture is made of. Empty where the server does not tell.
        screens: Vec<Screen>,
    },
    /// The answer to a size that was asked for.
    ResizeAnswered(ResizeAnswer),
    /// The pointer has a new shape, which the client is to draw.
    Cursor(Cursor),
    /// Whether the server now takes the pointer's movements instead of its places.
    RelativePointer(bool),
    /// The desktop's name.
    Name(String),
    /// The lamps of the remote keyboard.
    Lamps(Lamps),
    /// A bell to be rung.
    Bell,
    /// The remote clipboard.
    Clipboard(Clipboard),
    /// The remote sound.
    Sound(Sound),
    /// The server can do this too.
    Supports(Feature),
    /// The server did not do what [`crate::Session::power`] asked for.
    PowerRefused,
    /// A piece of video for a part of the picture. It is not decoded here.
    Video(Video),
    /// Something one of the extensions read.
    Extension {
        /// The extension's name.
        name: &'static str,
        /// What it read.
        data: Vec<u8>,
    },
}

/// Something only some servers can do, known once the server has said so.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum Feature {
    /// Changing the size of the picture.
    Resize,
    /// Sending sound.
    Sound,
    /// Shutting the machine down, rebooting and resetting it.
    Power,
    /// Taking keys by their place on the keyboard.
    Keycodes,
    /// Taking the back and forward buttons.
    ExtraButtons,
    /// More of the clipboard than Latin-1 text, and only when it is asked for.
    ExtendedClipboard,
    /// Sending updates without being asked for each.
    ContinuousUpdates,
    /// Marking a point in the stream.
    Fence,
}

/// One of the screens a picture is made of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Screen {
    /// Its number, which stays the same while it exists.
    pub id: u32,
    /// The part of the picture it shows.
    pub place: Rect,
    /// Bits without a meaning yet. They are sent back as they came.
    pub flags: u32,
}

/// How a server answered a request for a new size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ResizeAnswer {
    /// Done; [`Event::Resized`] has the new size.
    Done,
    /// Passed on, to a guest for example, which may follow it later.
    Forwarded,
    /// Not allowed.
    Prohibited,
    /// Not enough memory or the like.
    OutOfResources,
    /// The server cannot lay out screens like that.
    InvalidLayout,
    /// Refused with a number nobody has defined.
    Refused(u16),
}

impl From<u16> for ResizeAnswer {
    fn from(number: u16) -> Self {
        match number {
            0 => Self::Done,
            1 => Self::Prohibited,
            2 => Self::OutOfResources,
            3 => Self::InvalidLayout,
            4 => Self::Forwarded,
            other => Self::Refused(other),
        }
    }
}

/// Which lamps of the keyboard are lit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Lamps {
    /// Scroll Lock.
    pub scroll_lock: bool,
    /// Num Lock.
    pub num_lock: bool,
    /// Caps Lock.
    pub caps_lock: bool,
}

impl From<u8> for Lamps {
    fn from(bits: u8) -> Self {
        Self {
            scroll_lock: bits & 1 != 0,
            num_lock: bits & 2 != 0,
            caps_lock: bits & 4 != 0,
        }
    }
}

/// H.264 for one part of the picture. Each part has a decoder of its own, found by its place and size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Video {
    /// The part of the picture.
    pub rect: Rect,
    /// Whether to begin with a new decoder for this part.
    pub reset: bool,
    /// Whether to first forget the decoders of all parts.
    pub reset_all: bool,
    /// Whole frames, one after another. May be empty.
    pub data: Vec<u8>,
}
