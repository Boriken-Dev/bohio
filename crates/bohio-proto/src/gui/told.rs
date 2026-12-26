// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What a desktop tells beside its picture, and what it can be asked to do: another size, everything again. A host that
//! serves them says so in [`Ready::serves`](super::Ready::serves).

use serde::{Deserialize, Serialize};

use super::DisplayId;
use crate::notice::Notice;

/// The word of [`Ready::serves`](super::Ready::serves) for [`Told`], which a [`Watch`](super::Watch) asks for with `tell`.
pub const NEWS: &str = "news";
/// The word of [`Ready::serves`](super::Ready::serves) for [`Resize`].
pub const RESIZE: &str = "resize";
/// The word of [`Ready::serves`](super::Ready::serves) for [`Refresh`].
pub const REFRESH: &str = "refresh";

/// The widest and the highest a pointer's picture is on the wire.
pub const POINTER_SIDE: u32 = 512;

/// The host's `0x0f` frame: what happened beside the picture since the last one. A pointer's picture follows in `0x03`
/// frames.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Told {
    /// The bell rang.
    #[serde(default, skip_serializing_if = "core::ops::Not::not")]
    pub bell: bool,
    /// The clipboard holds something else. Only on a stream that was opened for the clipboard.
    #[serde(default, skip_serializing_if = "core::ops::Not::not")]
    pub clipboard: bool,
    /// What a person should be told, the oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notices: Vec<Notice>,
    /// The pointer looks like this now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pointer: Option<PointerShape>,
}

impl Told {
    /// Whether nothing happened.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// How many bytes of a pointer's picture follow; `None` for a picture larger than any host may send.
    #[must_use]
    pub fn length(&self) -> Option<u64> {
        self.pointer.map_or(Some(0), |pointer| pointer.length())
    }
}

/// The pointer's own picture, which the display's then leaves out: `width * height * 4` bytes, red, green, blue and
/// opacity, rows from the top, the colours not multiplied by the opacity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PointerShape {
    /// Width in pixels; 0 for a pointer that is hidden.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// The pixel that points, from the left edge.
    #[serde(default)]
    pub hot_x: u32,
    /// The pixel that points, from the top edge.
    #[serde(default)]
    pub hot_y: u32,
    /// `false` for a pointer whose looks the host does not know: it is in the display's picture, or nowhere.
    #[serde(default = "yes", skip_serializing_if = "is_so")]
    pub known: bool,
}

impl PointerShape {
    /// A pointer whose looks the host does not know.
    pub const UNKNOWN: Self = Self {
        width: 0,
        height: 0,
        hot_x: 0,
        hot_y: 0,
        known: false,
    };

    /// How many bytes its picture has; `None` past [`POINTER_SIDE`].
    #[must_use]
    pub fn length(self) -> Option<u64> {
        let fits = self.width <= POINTER_SIDE && self.height <= POINTER_SIDE;
        fits.then(|| u64::from(self.width) * u64::from(self.height) * 4)
    }
}

/// The client's `0x1e` frame: gives a display another size.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resize {
    /// Matches the answer.
    pub seq: u64,
    /// The display; the primary one when absent.
    #[serde(default)]
    pub display: Option<DisplayId>,
    /// The width wanted, in pixels.
    pub width: u32,
    /// The height wanted, in pixels.
    pub height: u32,
}

/// The client's `0x1f` frame: the desktop fetches everything again, and the watch sends its whole frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refresh {
    /// Matches the answer.
    pub seq: u64,
}

/// The host's `0x23` frame: the answer to a [`Resize`] or a [`Refresh`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Done {
    /// The request's.
    pub seq: u64,
    /// It was asked for and has not happened yet. A `state` frame tells when it does; it may not happen at all.
    #[serde(default, skip_serializing_if = "core::ops::Not::not")]
    pub later: bool,
}

#[allow(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde calls it with a reference"
)]
const fn is_so(value: &bool) -> bool {
    *value
}

const fn yes() -> bool {
    true
}
