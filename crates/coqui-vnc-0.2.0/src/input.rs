//! What a client does at the remote machine.

use core::ops::BitOr;

/// The buttons of the pointer that are held down.
///
/// A step of a wheel is its button pressed and released.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Buttons(pub(crate) u16);

impl Buttons {
    /// No button.
    pub const NONE: Self = Self(0);
    /// The left button.
    pub const LEFT: Self = Self(1);
    /// The middle button.
    pub const MIDDLE: Self = Self(1 << 1);
    /// The right button.
    pub const RIGHT: Self = Self(1 << 2);
    /// The wheel, upwards.
    pub const WHEEL_UP: Self = Self(1 << 3);
    /// The wheel, downwards.
    pub const WHEEL_DOWN: Self = Self(1 << 4);
    /// The wheel, to the left.
    pub const WHEEL_LEFT: Self = Self(1 << 5);
    /// The wheel, to the right.
    pub const WHEEL_RIGHT: Self = Self(1 << 6);
    /// The back button. Sent only to a server with [`crate::Feature::ExtraButtons`].
    pub const BACK: Self = Self(1 << 7);
    /// The forward button. Sent only to a server with [`crate::Feature::ExtraButtons`].
    pub const FORWARD: Self = Self(1 << 8);

    /// Whether every one of `buttons` is held down.
    #[must_use]
    pub const fn contains(self, buttons: Self) -> bool {
        self.0 & buttons.0 == buttons.0
    }
}

impl BitOr for Buttons {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// A key, by what it writes and, where that is known, by its place on the keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Key {
    /// The X11 keysym. Zero where it is not known.
    pub keysym: u32,
    /// The XT scancode; the ones that begin with `0xe0` have the high bit set instead. A virtual machine needs it to
    /// get the right key whatever the layouts on both sides are.
    pub scancode: Option<u32>,
}

impl Key {
    /// A key by its keysym alone.
    #[must_use]
    pub const fn new(keysym: u32) -> Self {
        Self {
            keysym,
            scancode: None,
        }
    }

    /// The same key with its scancode.
    #[must_use]
    pub const fn scancode(self, scancode: u32) -> Self {
        Self {
            scancode: Some(scancode),
            ..self
        }
    }
}

/// What to ask of the machine behind the picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Power {
    /// An orderly shutdown.
    Shutdown,
    /// An orderly reboot.
    Reboot,
    /// A reset at once.
    Reset,
}

impl Power {
    pub(crate) const fn number(self) -> u8 {
        match self {
            Self::Shutdown => 2,
            Self::Reboot => 3,
            Self::Reset => 4,
        }
    }
}
