//! What the library is configured with, described once by Guatiao.

use alloc::collections::BTreeMap;
use core::fmt;
use std::path::PathBuf;

use guacara_api::Reference;
use guacara_api::guatiao::{FromValue, Map, Schema, ToValue};

use crate::agents::AgentSettings;

/// The whole configuration: instances by name, the cache, and where provider libraries are loaded from. Unknown
/// keys are refused.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Default)]
#[map(default, deny_unknown_fields, crate = ::guacara_api::guatiao)]
pub struct Settings {
    /// Each instance by name. A name is what a reference's `<instance>` part says.
    pub instances: BTreeMap<String, InstanceSettings>,
    /// The cache in memory; off unless it says otherwise.
    pub cache: CacheSettings,
    /// What agents may do through a tool server (`guacara mcp`): nothing, unless it says otherwise.
    pub agents: AgentSettings,
    /// Which SSH keys `guacara ssh-agent` offers: none, unless it says otherwise.
    pub ssh_agent: SshAgentSettings,
    /// Each paired machine by the name it has here, and what it may use: nothing, unless it says otherwise.
    pub peers: BTreeMap<String, PeerSettings>,
    /// How this machine serves paired ones.
    pub serve: ServeSettings,
    /// Each program of this user that asked for the vaults open here, by the name it has here, and what it may use: nothing,
    /// unless it says otherwise.
    pub programs: BTreeMap<String, ProgramSettings>,
    /// Directories (or single files) provider libraries are loaded from. Only libraries that declare the kind
    /// `guacara_secrets` are loaded. A relative path read from a file is relative to that file's directory.
    pub libraries: Vec<PathBuf>,
}

/// One instance: one configuration of one provider.
#[derive(ToValue, FromValue, Schema, Clone, PartialEq, Default)]
#[map(default, deny_unknown_fields, crate = ::guacara_api::guatiao)]
pub struct InstanceSettings {
    /// The provider's id, as `guacara providers` lists it.
    pub provider: String,
    /// The provider's own settings, checked against its schema before it is built. A setting the provider marks
    /// sensitive may be written as a reference (`secret:<instance>/<item>#<field>`) and is then read from that
    /// instance first; a text that begins `secret:` there must be a reference.
    pub settings: Map,
    /// The secret of another instance that unlocks this one, asked for whenever this one answers locked.
    #[map(as_text)]
    pub unlock_with: Option<Reference>,
}

impl fmt::Debug for InstanceSettings {
    // The provider's settings may hold a secret written in the file: they are never printed.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InstanceSettings")
            .field("provider", &self.provider)
            .field("unlock_with", &self.unlock_with)
            .finish_non_exhaustive()
    }
}

/// The cache in memory, and its offline copy in a sealed file. Entries are keyed by instance, item and field and
/// dropped at the sooner of what the provider says and `ceiling`.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq)]
#[map(default, deny_unknown_fields, crate = ::guacara_api::guatiao)]
pub struct CacheSettings {
    /// Whether anything is kept. Off, every read goes to its provider.
    pub enabled: bool,
    /// The most seconds an entry lives, whatever the provider says.
    pub ceiling: u64,
    /// Whether an entry past its `ask_again_in` but not past its end may be answered when the provider is
    /// unreachable. Off, an unreachable provider is answered as it is.
    pub serve_when_unreachable: bool,
    /// The most entries kept; a full cache keeps what it has and does not take more.
    pub max_entries: u32,
    /// The offline copy: a sealed file the entries are also written to while it is open, and loaded from when it
    /// opens, so they outlive the process. Needs `enabled` and the feature `cache-file`.
    pub file: Option<CacheFileSettings>,
    /// Whether a host allows the offline copy at all. False, `file` is never opened and unlocking it is refused.
    pub file_allowed: bool,
    /// Whether an entry loaded from the file answers without asking its provider until its `ask_again_in`. Off,
    /// such an entry answers only when its provider is unreachable and `serve_when_unreachable` is on.
    pub serve_fresh_from_file: bool,
}

/// What the SSH agent offers. Unknown keys are refused; every default is the safest answer.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq, Default)]
#[map(default, deny_unknown_fields, crate = ::guacara_api::guatiao)]
pub struct SshAgentSettings {
    /// The keys it offers: an instance (`vault`, every item of kind `key` it holds) or one item (`vault/github`). Empty,
    /// none.
    pub keys: Vec<String>,
    /// The keys whose every use a person is asked about, written as in `keys`. With nobody to ask, such a key is not
    /// used.
    pub confirm: Vec<String>,
    /// Where it listens: a socket's path, or `\\.\pipe\NAME` on Windows. Absent,
    /// `$XDG_RUNTIME_DIR/guacara-ssh-agent.sock`, or `\\.\pipe\guacara-ssh-agent-<SID>` with this user's SID.
    pub endpoint: Option<PathBuf>,
    /// Whether the desktop app runs the agent while it is open. `guacara ssh-agent` runs whatever this says.
    pub in_app: bool,
}

/// What a paired machine may do with every vault of this machine, the ones added later too. An item of kind `session` and
/// what another machine keeps are never given.
#[derive(
    ToValue, FromValue, Schema, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default,
)]
#[map(rename_all = "snake_case", crate = ::guacara_api::guatiao)]
pub enum Access {
    /// Nothing.
    #[default]
    None,
    /// See and read the items, but no private key.
    Read,
    /// Add items and change them as well.
    Modify,
    /// Everything: remove items, read private keys and sign with them.
    Full,
}

/// A paired machine: how it is known, and what it may use here. Unknown keys are refused.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[map(default, deny_unknown_fields, crate = ::guacara_api::guatiao)]
pub struct PeerSettings {
    /// Its id, `sha256:...`, as pairing gave. It may connect while it is here.
    pub id: String,
    /// Where it listens, `HOST:PORT`, for a machine this one asks.
    pub address: Option<String>,
    /// What it may do with every vault. The lists below give more, each where it names.
    pub access: Access,
    /// The SSH keys it may sign with, as in `ssh_agent.keys`. Empty, none.
    pub keys: Vec<String>,
    /// The secrets it may read: an instance (`vault`, every item it holds) or one item by its id (`vault/github`), every
    /// field of it, a private key's included. Empty, none.
    pub secrets: Vec<String>,
    /// Where it may add and change: an instance (`vault`, new items included) or one item by its id (`vault/github`, its
    /// changes only). It sees those items, and reads none by this. Empty, nowhere.
    pub write: Vec<String>,
    /// Whether a person is asked about every signature, read, change and removal. With nobody to ask, they are refused.
    pub confirm: bool,
}

impl Default for PeerSettings {
    fn default() -> Self {
        Self {
            id: String::new(),
            address: None,
            access: Access::None,
            keys: Vec::new(),
            secrets: Vec::new(),
            write: Vec::new(),
            confirm: true,
        }
    }
}

/// A program of this user on this computer: how it is known, and what it may use of the vaults open here. One that is here
/// and may use nothing was refused, and is not asked about again. Unknown keys are refused.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[map(default, deny_unknown_fields, crate = ::guacara_api::guatiao)]
pub struct ProgramSettings {
    /// Its id, `sha256:...`, from the key it proves.
    pub id: String,
    /// Where the system said it runs from when the person was asked. It tells the person which program this is; the key
    /// is what is checked.
    pub path: Option<String>,
    /// What it may do with every vault. The lists below give more, each where it names.
    pub access: Access,
    /// The secrets it may read, as in [`PeerSettings::secrets`]. Empty, none.
    pub secrets: Vec<String>,
    /// Where it may add and change, as in [`PeerSettings::write`]. Empty, nowhere.
    pub write: Vec<String>,
    /// Whether a person is asked about every read, change and removal. With nobody to ask, they are refused.
    pub confirm: bool,
}

impl Default for ProgramSettings {
    fn default() -> Self {
        Self {
            id: String::new(),
            path: None,
            access: Access::None,
            secrets: Vec::new(),
            write: Vec::new(),
            confirm: true,
        }
    }
}

impl ProgramSettings {
    /// The same grants as a paired machine's, which one set of rules decides. It names no key to sign with: a program signs
    /// through the SSH agent, or with [`Access::Full`].
    #[must_use]
    pub fn as_peer(&self) -> PeerSettings {
        PeerSettings {
            id: self.id.clone(),
            address: None,
            access: self.access,
            keys: Vec::new(),
            secrets: self.secrets.clone(),
            write: self.write.clone(),
            confirm: self.confirm,
        }
    }
}

/// How paired machines reach this one. Unknown keys are refused.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq, Default)]
#[map(default, deny_unknown_fields, crate = ::guacara_api::guatiao)]
pub struct ServeSettings {
    /// The address and port `guacara serve` and the desktop app listen on, such as `0.0.0.0:7722`. There is no default.
    pub listen: Option<String>,
    /// The file that holds this machine's identity, made when it is not there. Absent, `guacara/identity.pem` in the
    /// user's configuration directory. A relative path read from a file is relative to that file's directory.
    pub identity: Option<PathBuf>,
    /// Whether the desktop app lets paired machines in while it is open. `guacara serve` runs whatever this says.
    pub in_app: bool,
    /// Whether the desktop app lets other programs of this user ask for the vaults open in it, each once the person allowed
    /// it.
    pub programs_in_app: bool,
    /// Where those programs find it: `pipe:NAME`, or `unix:PATH` where there are sockets, relative to the file's directory.
    /// Absent, this user's own.
    pub door: Option<String>,
    /// The id of the desktop app there, which it writes itself as it is turned on: a program asks nobody else.
    pub programs_id: Option<String>,
}

/// Where the cache's offline copy is kept and what opens it.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq)]
#[map(default, deny_unknown_fields, crate = ::guacara_api::guatiao)]
pub struct CacheFileSettings {
    /// The sealed file. Unlocking makes it when it is not there. A relative path read from a configuration file is
    /// relative to that file's directory.
    pub path: PathBuf,
    /// A reference to a 32-byte key in base64 (`secret:<instance>/<item>#<field>`) that opens the file's key slot.
    /// With it the file opens by itself the first time the cache is used; without it only a password opens it.
    #[map(as_text)]
    pub key: Option<Reference>,
}

impl Default for CacheFileSettings {
    fn default() -> Self {
        Self {
            path: PathBuf::new(),
            key: None,
        }
    }
}

impl Default for CacheSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            ceiling: 300,
            serve_when_unreachable: false,
            max_entries: 1024,
            file: None,
            file_allowed: true,
            serve_fresh_from_file: false,
        }
    }
}
