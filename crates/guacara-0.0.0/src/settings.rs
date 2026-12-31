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
    /// Ways to the network, by the name an instance's `route` says. Needs the feature `routes`.
    pub routes: BTreeMap<String, RouteSettings>,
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
    /// The route the requests of its provider take: a name of `routes`, or a kind of route that needs no settings (`direct`,
    /// `system`). Absent, the host's own way, which is the system's.
    pub route: Option<String>,
    /// Of an instance whose items are another machine's or program's: whether those paired with this one, and the programs let
    /// in here, may reach them through it, by what is granted to them of it. Off, they are told of nothing in it. The other side is told
    /// who asked first, and answers what it lets this machine use.
    pub passes_on: bool,
    /// With `passes_on`, whether they may sign with its SSH keys too, where a key is granted to them. The other machine is not told
    /// who asked first for a signature: to it, this machine signs.
    pub passes_on_keys: bool,
    /// Whether its RSA keys may sign with SHA-1 (`ssh-rsa`) where a program asks for that, as some old servers need. Such a
    /// signature is weak: whoever can choose what is signed may make one that holds for something else.
    pub signs_sha1: bool,
}

impl fmt::Debug for InstanceSettings {
    // The provider's settings may hold a secret written in the file: they are never printed.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InstanceSettings")
            .field("provider", &self.provider)
            .field("unlock_with", &self.unlock_with)
            .field("route", &self.route)
            .field("passes_on", &self.passes_on)
            .field("passes_on_keys", &self.passes_on_keys)
            .field("signs_sha1", &self.signs_sha1)
            .finish_non_exhaustive()
    }
}

/// One route: one configuration of a provider of routes.
#[derive(ToValue, FromValue, Schema, Clone, PartialEq, Default)]
#[map(default, deny_unknown_fields, crate = ::guacara_api::guatiao)]
pub struct RouteSettings {
    /// The kind of route: `system`, `direct`, `manual` (a proxy that is named), `pac` (a script chooses), or one of a library's.
    pub provider: String,
    /// The settings of that kind. A password is not among them: the setting for one names it, as an environment variable or as a
    /// reference to where it is kept (`secret:<instance>/<item>#<field>`).
    pub settings: Map,
}

impl fmt::Debug for RouteSettings {
    // An address may hold a password: the settings are never printed.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RouteSettings")
            .field("provider", &self.provider)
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

/// What a paired machine may do with every vault of this machine, the ones added later too. An item of kind `session` is given
/// only where a rule allows `session.use`, and what another machine keeps where that instance `passes_on`.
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

/// What a paired machine or a program may do with one vault, one place in it or one item, whatever is granted more widely. A rule
/// about an item wins over one about its vault, and a deny over an allow about the same. Unknown keys are refused.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq, Default)]
#[map(default, deny_unknown_fields, crate = ::guacara_api::guatiao)]
pub struct Rule {
    /// The vault (`work`), or the item by its id (`work/github`).
    pub on: String,
    /// A folder or a collection of the vault `on`, as its names from the top with `/` between (`Operations/Mail`; `\/` is a `/` in a
    /// name): the rule is then about every item in it and beneath it, nearer than one about the vault and farther than one about the
    /// item. A deeper place is nearer than one that holds it, and for an item in several, what one of them denies is denied.
    pub place: Option<String>,
    /// What it may do there: `read`, `modify` or `full`, or single acts: `item.see`, `item.read`, `item.add`, `item.change`,
    /// `item.remove`, `key.read` (read a private key), `key.use` (sign with it). No level includes these: `session.use`, with
    /// which the others hold for items of kind `session` too, such as a browser's, and those whose vault does not say their kind;
    /// `item.place`, to say where an item is kept, which may share it with whoever sees that place; `item.options`, to set what
    /// the vault takes beside the fields; and `item.lease`, to read under a lease and be told it.
    pub allow: Vec<String>,
    /// What it may not do there, by the same names. `full` is everything.
    pub deny: Vec<String>,
}

/// A paired machine: how it is known, and what it may use here. Unknown keys are refused.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[map(default, deny_unknown_fields, crate = ::guacara_api::guatiao)]
pub struct PeerSettings {
    /// Its id, `sha256:...`, as pairing gave. It may connect while it is here.
    pub id: String,
    /// Where it listens, for a machine this one asks: `HOST:PORT`, or an address over another carrier, such as
    /// `wss://HOST/PATH`, `webtransport://HOST:PORT` or `serial://COM3`.
    pub address: Option<String>,
    /// The hash of the certificate it has there over `wss` or `webtransport`, `sha256:...`. Absent, the system's authorities
    /// say. Its own key is proven besides, whatever carries the link.
    pub certificate: Option<String>,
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
    /// Exceptions about one vault or one item, nearer than everything above. One that cannot be read leaves the machine nothing.
    pub rules: Vec<Rule>,
    /// Whether a person is asked about every signature, read, change and removal. With nobody to ask, they are refused.
    pub confirm: bool,
}

impl Default for PeerSettings {
    fn default() -> Self {
        Self {
            id: String::new(),
            address: None,
            certificate: None,
            access: Access::None,
            keys: Vec::new(),
            secrets: Vec::new(),
            write: Vec::new(),
            rules: Vec::new(),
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
    /// Whether it asks over HTTP with a key of its own, which its id was made from, and not over the link.
    pub by_key: bool,
    /// Whether one that asks with a key may have programs run on this machine, with the values it may read, through `use_secret`
    /// of `/mcp`: those `agents` allows an agent to run (`agents.run`, `agents.programs`, `agents.variables`). Whoever holds the
    /// key then does here what those programs can do, as this user, and a person is asked about the values and not about the run.
    pub runs_programs: bool,
    /// Where the system said it runs from when the person was asked. It tells the person which program this is; the key
    /// is what is checked.
    pub path: Option<String>,
    /// What it may do with every vault. The lists below give more, each where it names.
    pub access: Access,
    /// The secrets it may read, as in [`PeerSettings::secrets`]. Empty, none.
    pub secrets: Vec<String>,
    /// Where it may add and change, as in [`PeerSettings::write`]. Empty, nowhere.
    pub write: Vec<String>,
    /// Exceptions about one vault or one item, nearer than everything above. One that cannot be read leaves the program nothing.
    pub rules: Vec<Rule>,
    /// Whether a person is asked about every read, change and removal. With nobody to ask, they are refused.
    pub confirm: bool,
}

impl Default for ProgramSettings {
    fn default() -> Self {
        Self {
            id: String::new(),
            by_key: false,
            runs_programs: false,
            path: None,
            access: Access::None,
            secrets: Vec::new(),
            write: Vec::new(),
            rules: Vec::new(),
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
            certificate: None,
            access: self.access,
            keys: Vec::new(),
            secrets: self.secrets.clone(),
            write: self.write.clone(),
            rules: self.rules.clone(),
            confirm: self.confirm,
        }
    }
}

/// How paired machines reach this one. Unknown keys are refused.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq, Default)]
#[map(default, deny_unknown_fields, crate = ::guacara_api::guatiao)]
pub struct ServeSettings {
    /// The address and port `guacara serve` and the desktop app listen on, such as `0.0.0.0:7722`. There is no default.
    /// `ws://`, `wss://` and `webtransport://` before it carry the link over those.
    pub listen: Option<String>,
    /// The PEM file with the certificate chain for `wss`, and for `webtransport`, which makes one for itself without it,
    /// kept beside the identity as `webtransport.pem` and replaced every few days. A relative path read from a file is relative to that file's directory, for the key's as well.
    pub certificate: Option<PathBuf>,
    /// The PEM file with that certificate's key. Absent, it is in the same file.
    pub certificate_key: Option<PathBuf>,
    /// The browser extensions and web pages that may connect over `ws`, `wss` and `webtransport`, as `chrome-extension://ID`; `*` for
    /// any. Absent, Guácara's own extension in Chrome, Edge and Chromium; the settings of the one in Firefox show its address. A browser
    /// is paired like any other machine, whatever this says.
    pub browser_origins: Option<Vec<String>>,
    /// Whether the local network is told that this machine shares vaults, by its name and its port, while it listens for
    /// others. Everybody there can read that; who may connect stays the same.
    pub announce: bool,
    /// The address and port `guacara serve` answers over HTTP on: each program with a key that `guacara clients add` made. Absent,
    /// none. `127.0.0.1:7723` is for this computer alone. On an address other machines reach, such as `0.0.0.0:7723`, whoever is
    /// on the way reads the keys and the values, since HTTP is not encrypted.
    pub http: Option<String>,
    /// Whether the app answers over HTTP while it runs, at `http` or, without it, at `127.0.0.1:7723`.
    pub http_in_app: bool,
    /// The names HTTP is asked by besides `localhost` and an address, such as `desk.example.org`; `*` for any.
    pub http_hosts: Vec<String>,
    /// The web pages that may ask over HTTP, as `https://tools.example.org`; `*` for any. Empty, none.
    pub http_origins: Vec<String>,
    /// The file that holds this machine's identity, made when it is not there. Absent, `guacara/identity.pem` in the
    /// user's configuration directory. A relative path read from a file is relative to that file's directory.
    pub identity: Option<PathBuf>,
    /// The most machines and programs a request that is passed on may have come through before the one that asks. Absent, 3; 0 answers
    /// only who asks for itself.
    pub most_through: Option<u32>,
    /// The most links of paired machines at once. Absent, 32.
    pub most_links: Option<u32>,
    /// The most of those of one machine. Absent, 4.
    pub most_links_of_one: Option<u32>,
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

#[cfg(feature = "share")]
impl ServeSettings {
    /// What a listener for paired machines needs beside its address.
    #[must_use]
    pub fn listening(&self) -> guacara_link::Listening {
        let key = self.certificate_key.as_ref().or(self.certificate.as_ref());
        let most = |set: Option<u32>, usual: usize| {
            set.map_or(usual, |most| usize::try_from(most).unwrap_or(usize::MAX))
        };
        let usual = guacara_link::Listening::default();
        guacara_link::Listening {
            certificate: self.certificate.clone().zip(key.cloned()),
            made: self
                .identity
                .clone()
                .or_else(|| guacara_link::Identity::default_path().ok())
                .map(|identity| identity.with_file_name("webtransport.pem")),
            origins: self
                .browser_origins
                .clone()
                .unwrap_or_else(|| vec![guacara_link::EXTENSION_ORIGIN.to_owned()]),
            links: most(self.most_links, usual.links),
            links_of_a_peer: most(self.most_links_of_one, usual.links_of_a_peer),
        }
    }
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
    /// Ask an attended person for the password the first time the cache is used, when the file is there and no key opened it.
    /// Off, only `cache_unlock` opens it.
    pub ask: bool,
}

impl Default for CacheFileSettings {
    fn default() -> Self {
        Self {
            path: PathBuf::new(),
            key: None,
            ask: false,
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
