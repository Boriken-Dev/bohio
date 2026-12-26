//! What a terminal that is a serial line takes besides bytes: a Break, and another speed.
//!
//! A host serves them only where [`Started::serves`](crate::shell::Started::serves) or
//! [`Attached::serves`](crate::session::Attached::serves) names them; another leaves the frames without an answer.

use serde::{Deserialize, Serialize};

use crate::error::ErrorBody;

/// The word of a terminal that takes a [`Break`].
pub const BREAK: &str = "break";
/// The word of a terminal whose [`LineSettings`] can be read and changed.
pub const LINE: &str = "line";
/// The longest Break a host holds, in milliseconds.
pub const MAX_BREAK_MS: u64 = 5_000;

/// The client's `0x17` frame: holds the line in the Break condition for a time. The host answers with a [`Done`] when it is
/// over; what is typed meanwhile goes out after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Break {
    /// The number the answer carries.
    pub id: u64,
    /// How long, 1 to [`MAX_BREAK_MS`].
    pub millis: u64,
}

/// The client's `0x18` frame: changes what is named of the line and leaves the rest. With nothing named it only asks. The
/// host answers with a [`Done`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetLine {
    /// The number the answer carries.
    pub id: u64,
    /// What to change.
    #[serde(default)]
    pub line: LineSettings,
}

/// The settings of a serial line. One that is absent stays as it is, or is not known.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LineSettings {
    /// Bits a second.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub baud_rate: Option<u32>,
    /// Data bits, 5 to 8.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data_bits: Option<u8>,
    /// `none`, `odd` or `even`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parity: Option<String>,
    /// 1 or 2.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop_bits: Option<u8>,
    /// `none`, `software` or `hardware`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flow_control: Option<String>,
    /// The DTR line.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dtr: Option<bool>,
    /// The RTS line.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rts: Option<bool>,
}

/// The host's `0x0d` frame: the answer to a [`Break`] or a [`SetLine`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Done {
    /// The number of what it answers.
    pub id: u64,
    /// Why it was not done; absent when it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ErrorBody>,
    /// The line as it is now, for a [`SetLine`] that was done.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<LineSettings>,
}
