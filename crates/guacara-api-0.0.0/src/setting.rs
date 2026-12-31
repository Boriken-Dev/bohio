//! What a provider says of its own settings, so that a host helps a person fill them in without knowing the provider.

use alloc::borrow::ToOwned;
use alloc::string::String;

use guatiao::{Map, TryAsRef, Value};

/// What a setting is for, where a host can do more than show a field for it. A provider writes it on the setting:
///
/// ```
/// use guacara_api::SettingUse;
/// use guacara_api::guatiao::Schema;
///
/// #[derive(Schema)]
/// #[map(crate = ::guacara_api::guatiao)]
/// struct Settings {
///     #[schema(annotate("x-guacara-use", SettingUse::MACHINE_ID))]
///     other_machine: String,
/// }
///
/// let schema = Settings::schema().unwrap();
/// assert_eq!(SettingUse::MachineId.find(&schema).as_deref(), Some("other_machine"));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SettingUse {
    /// The id of the paired machine it asks. With [`SettingUse::MachineAddress`] beside it, a host offers the
    /// machines it is paired with in place of both.
    MachineId,
    /// Where that machine listens.
    MachineAddress,
    /// The hash of the certificate that machine has where it listens, for the addresses that have one.
    MachineCertificate,
    /// The file of this machine's own identity: a host that keeps its identity in a file of its own fills it in.
    MachineIdentity,
    /// The id this installation of the host gives a server, a UUID and no secret: a host makes one, keeps it and fills it in
    /// where the settings have none, so that the server sees one device and not a new one at every start.
    InstallationId,
    /// Whether the provider makes its store where there is none yet, off when absent: a host turns it on for a store a person
    /// adds, who may turn it off again.
    MakesStore,
    /// The items themselves, written into the settings: the provider keeps nothing, and is for demonstrations.
    DemonstrationItems,
}

impl SettingUse {
    /// The annotation's key in a schema.
    pub const KEY: &str = "x-guacara-use";
    /// The word of [`SettingUse::MachineId`].
    pub const MACHINE_ID: &str = "machine_id";
    /// The word of [`SettingUse::MachineAddress`].
    pub const MACHINE_ADDRESS: &str = "machine_address";
    /// The word of [`SettingUse::MachineCertificate`].
    pub const MACHINE_CERTIFICATE: &str = "machine_certificate";
    /// The word of [`SettingUse::MachineIdentity`].
    pub const MACHINE_IDENTITY: &str = "machine_identity";
    /// The word of [`SettingUse::InstallationId`].
    pub const INSTALLATION_ID: &str = "installation_id";
    /// The word of [`SettingUse::MakesStore`].
    pub const MAKES_STORE: &str = "makes_store";
    /// The word of [`SettingUse::DemonstrationItems`].
    pub const DEMONSTRATION_ITEMS: &str = "demonstration_items";

    /// The word a schema says it with.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::MachineId => Self::MACHINE_ID,
            Self::MachineAddress => Self::MACHINE_ADDRESS,
            Self::MachineCertificate => Self::MACHINE_CERTIFICATE,
            Self::MachineIdentity => Self::MACHINE_IDENTITY,
            Self::InstallationId => Self::INSTALLATION_ID,
            Self::MakesStore => Self::MAKES_STORE,
            Self::DemonstrationItems => Self::DEMONSTRATION_ITEMS,
        }
    }

    /// The name of the setting that `schema`, a provider's settings schema, says is for this. Only the settings at the
    /// top are looked at.
    #[must_use]
    pub fn find(self, schema: &Value) -> Option<String> {
        let settings: &Map = schema.try_as_ref()?;
        let settings: &Map = settings.get("properties")?.try_as_ref()?;
        settings.iter().find_map(|entry| {
            let setting: &Map = entry.value().try_as_ref()?;
            let said: &str = setting.get(Self::KEY)?.try_as_ref()?;
            (said == self.word()).then(|| entry.key().to_owned())
        })
    }
}
