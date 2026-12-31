//! The system provider's settings.

use guacara_api::guatiao::{FromValue, Schema, ToValue};

/// What an instance of the system provider is built from.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[map(default, deny_unknown_fields, crate = ::guacara_api::guatiao)]
pub struct SystemSettings {
    /// The name every entry of this instance lives under in the system's store, so another program's entries and
    /// these never meet, and two installations with different names never share an entry. Default `guacara`.
    #[schema(
        title = "Name in the system's store",
        description = "The name your entries are filed under in the system's own store. Leave it as it is unless you want a separate set of entries.",
        advanced
    )]
    pub service: String,
    /// Whether what other programs keep in the system's store is listed too, read and removed, never changed. Default off.
    #[schema(
        title = "Show what other programs keep there",
        description = "Also lists the entries other programs made in the system's own store. You can read and remove them here, and only change them in the program that made them. The system may ask you before it shows one.",
        advanced
    )]
    pub others: bool,
}

impl Default for SystemSettings {
    fn default() -> Self {
        Self {
            service: "guacara".to_owned(),
            others: false,
        }
    }
}
