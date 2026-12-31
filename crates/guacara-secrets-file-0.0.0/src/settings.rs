//! The file provider's settings.

use std::path::PathBuf;

use guacara_api::SettingUse;
use guacara_api::guatiao::{FromValue, Schema, Secret, ToValue};

/// What an instance of the file provider is built from.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[map(deny_unknown_fields, crate = ::guacara_api::guatiao)]
pub struct FileSettings {
    /// The sealed file the items are kept in.
    #[schema(
        title = "File",
        description = "The encrypted file this vault is kept in.",
        format = "new-file-path"
    )]
    pub path: PathBuf,
    /// Whether the instance offers `set_up` to make the file when it is not there, and its folder when that alone is missing.
    /// With `key` the first write makes it too, opened by that key and no password.
    /// Default false: a missing file makes the instance unavailable.
    #[schema(
        title = "Offer to make the file",
        description = "Turn this on for a new vault: when the file is not there you are asked for a password and it is made. With a key below, the first item you save makes it.",
        annotate("x-guacara-use", SettingUse::MAKES_STORE)
    )]
    #[map(default)]
    pub create: bool,
    /// How many seconds after it was opened the instance locks itself; never when absent.
    #[schema(
        title = "Lock after",
        description = "How many seconds after it was opened this vault locks itself. Leave empty to keep it open.",
        format = "seconds",
        advanced
    )]
    pub locks_after_secs: Option<u64>,
    /// A 32-byte key in base64 that opens a key slot of the file, a secret, typically a reference to another
    /// instance. With it the instance opens itself whenever it is used, until it is locked by hand.
    #[schema(
        title = "Key",
        description = "Where a key that opens this file is kept, in another vault: 32 bytes in base64. With it this vault opens itself whenever it is used, until you lock it.",
        sensitive
    )]
    pub key: Option<Secret<String>>,
}

impl FileSettings {
    /// Settings for the file at `path`, with every other setting at its default.
    #[must_use]
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            create: false,
            locks_after_secs: None,
            key: None,
        }
    }
}
