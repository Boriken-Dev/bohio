//! The records, each a row of its own table.

use std::collections::BTreeMap;

use guatiao::{FromValue, Schema, Timestamp, ToValue, Value};
use guatiao_intake::Form;

/// A folder of connections, hosts and other folders. What it states reaches everything in it that does not state the
/// same itself.
#[derive(ToValue, FromValue, Schema, Form, Debug, Clone, PartialEq, Default)]
#[form(section(id = "account", label = "Signing in"))]
#[form(section(id = "way", label = "How it is opened"))]
#[form(section(id = "settings"))]
#[non_exhaustive]
pub struct Folder {
    /// Its id.
    pub id: String,
    /// What a person calls it.
    #[schema(title = "Name", min_length = 1)]
    pub name: String,
    /// The folder it is in.
    #[schema(title = "In", format = "bohio-app-parent")]
    pub parent: Option<String>,
    /// The user name. Empty says there is none, and that none is inherited.
    #[schema(title = "User name", section = "account")]
    pub username: Option<String>,
    /// References to secrets, by what each is for: `password`, or the name of an option.
    #[map(default)]
    pub secrets: BTreeMap<String, String>,
    /// The relay to go through. Empty goes direct, whatever is inherited.
    #[schema(title = "Relay", section = "way", advanced)]
    pub via: Option<String>,
    /// The provider that opens it, when not the usual one.
    #[schema(title = "Provider", section = "way", advanced)]
    pub driver: Option<String>,
    /// Settings of the provider that opens it.
    #[map(default)]
    #[schema(title = "Settings", section = "settings")]
    pub options: BTreeMap<String, Value>,
}

/// A machine. Its connections are the ways into it, and take its address when they have none.
#[derive(ToValue, FromValue, Schema, Form, Debug, Clone, PartialEq, Default)]
#[form(section(id = "where", label = "Where it is"))]
#[form(section(id = "account", label = "Signing in"))]
#[form(section(id = "way", label = "How it is opened"))]
#[form(section(id = "settings"))]
#[form(section(id = "finding", label = "Finding it"))]
#[non_exhaustive]
pub struct Host {
    /// Its id.
    pub id: String,
    /// What a person calls it.
    #[schema(title = "Name", min_length = 1)]
    pub name: String,
    /// Where it is: a name or an IP address.
    #[schema(title = "Address", section = "where")]
    pub address: Option<String>,
    /// The folder it is in.
    #[schema(title = "In", format = "bohio-app-parent")]
    pub parent: Option<String>,
    /// What a person or a profile finds it by.
    #[map(default)]
    #[schema(title = "Tags", section = "finding")]
    pub tags: Vec<String>,
    /// The user name. Empty says there is none, and that none is inherited.
    #[schema(title = "User name", section = "account")]
    pub username: Option<String>,
    /// References to secrets, by what each is for: `password`, or the name of an option.
    #[map(default)]
    pub secrets: BTreeMap<String, String>,
    /// The relay to go through. Empty goes direct, whatever is inherited.
    #[schema(title = "Relay", section = "way", advanced)]
    pub via: Option<String>,
    /// The provider that opens it, when not the usual one.
    #[schema(title = "Provider", section = "way", advanced)]
    pub driver: Option<String>,
    /// Settings of the provider that opens it.
    #[map(default)]
    #[schema(title = "Settings", section = "settings")]
    pub options: BTreeMap<String, Value>,
}

/// One way into something: a protocol, an address and an account.
#[derive(ToValue, FromValue, Schema, Form, Debug, Clone, PartialEq, Default)]
#[form(section(id = "where", label = "Where it is"))]
#[form(section(id = "account", label = "Signing in"))]
#[form(section(id = "way", label = "How it is opened"))]
#[form(section(id = "settings"))]
#[form(section(id = "finding", label = "Finding it"))]
#[non_exhaustive]
pub struct Connection {
    /// Its id.
    pub id: String,
    /// What a person calls it.
    #[schema(title = "Name", min_length = 1)]
    pub name: String,
    /// The protocol: `ssh`, `vnc`, `bohio` and so on.
    #[schema(
        title = "Protocol",
        section = "where",
        format = "bohio-app-scheme",
        min_length = 1
    )]
    pub scheme: String,
    /// Where it is; the host's address when absent.
    #[schema(title = "Address", section = "where")]
    pub address: Option<String>,
    /// The port; the protocol's own when absent.
    #[schema(title = "Port", section = "where")]
    pub port: Option<u16>,
    /// What follows the address: a path, a query, a fragment.
    #[schema(title = "Path", section = "where")]
    pub path: Option<String>,
    /// The host or the folder it is in.
    #[schema(title = "In", format = "bohio-app-parent")]
    pub parent: Option<String>,
    /// What a person or a profile finds it by.
    #[map(default)]
    #[schema(title = "Tags", section = "finding")]
    pub tags: Vec<String>,
    /// The user name. Empty says there is none, and that none is inherited.
    #[schema(title = "User name", section = "account")]
    pub username: Option<String>,
    /// References to secrets, by what each is for: `password`, or the name of an option.
    #[map(default)]
    pub secrets: BTreeMap<String, String>,
    /// The relay to go through. Empty goes direct, whatever is inherited.
    #[schema(title = "Relay", section = "way", advanced)]
    pub via: Option<String>,
    /// The provider that opens it, when not the usual one.
    #[schema(title = "Provider", section = "way", advanced)]
    pub driver: Option<String>,
    /// Settings of the provider that opens it.
    #[map(default)]
    #[schema(title = "Settings", section = "settings")]
    pub options: BTreeMap<String, Value>,
    /// The source that found it, whose account it signs in with when nothing nearer states one.
    pub source: Option<String>,
    /// What that source calls it.
    pub found: Option<String>,
}

/// Something that finds connections: a hypervisor, a management controller, a directory.
#[derive(ToValue, FromValue, Schema, Form, Debug, Clone, PartialEq, Default)]
#[form(section(id = "account", label = "Signing in"))]
#[form(section(id = "settings"))]
#[form(section(id = "finding", label = "Finding it"))]
#[non_exhaustive]
pub struct Source {
    /// Its id.
    pub id: String,
    /// What a person calls it.
    #[schema(title = "Name", min_length = 1)]
    pub name: String,
    /// The provider that does the finding.
    #[schema(title = "Provider", format = "bohio-app-provider", min_length = 1)]
    pub provider: String,
    /// What a profile finds it by.
    #[map(default)]
    #[schema(title = "Tags", section = "finding")]
    pub tags: Vec<String>,
    /// The user name.
    #[schema(title = "User name", section = "account")]
    pub username: Option<String>,
    /// References to secrets, by what each is for: `password`, or the name of an option.
    #[map(default)]
    pub secrets: BTreeMap<String, String>,
    /// The provider's settings.
    #[map(default)]
    #[schema(title = "Settings", section = "settings")]
    pub options: BTreeMap<String, Value>,
}

/// A rule: what everything that matches it gets, where nothing of a higher priority states the same.
#[derive(ToValue, FromValue, Schema, Form, Debug, Clone, PartialEq, Default)]
#[form(section(id = "matches", label = "What it applies to"))]
#[form(section(id = "where", label = "Where it is"))]
#[form(section(id = "account", label = "Signing in"))]
#[form(section(id = "way", label = "How it is opened"))]
#[form(section(id = "settings"))]
#[non_exhaustive]
pub struct Profile {
    /// Its id.
    pub id: String,
    /// What a person calls it.
    #[schema(title = "Name", min_length = 1)]
    pub name: String,
    /// The protocol whose settings it was written with. It changes no connection's protocol.
    #[schema(title = "Protocol", format = "bohio-app-scheme")]
    pub scheme: Option<String>,
    /// Its rank: a connection's own statements are at 256, its source's at 192, its host's and folders' at 128.
    #[map(default)]
    #[schema(title = "Priority")]
    pub priority: i64,
    /// What it applies to.
    #[map(default)]
    #[schema(title = "Applies to", section = "matches")]
    #[form(nested)]
    pub matches: Match,
    /// The address, for what has none.
    #[schema(title = "Address", section = "where")]
    pub address: Option<String>,
    /// The port, for what has none.
    #[schema(title = "Port", section = "where")]
    pub port: Option<u16>,
    /// What follows the address, for what has nothing there.
    #[schema(title = "Path", section = "where")]
    pub path: Option<String>,
    /// The user name. Empty says there is none, and that none is inherited.
    #[schema(title = "User name", section = "account")]
    pub username: Option<String>,
    /// References to secrets, by what each is for: `password`, or the name of an option.
    #[map(default)]
    pub secrets: BTreeMap<String, String>,
    /// The relay to go through. Empty goes direct, whatever is inherited.
    #[schema(title = "Relay", section = "way", advanced)]
    pub via: Option<String>,
    /// The provider that opens it, when not the usual one.
    #[schema(title = "Provider", section = "way", advanced)]
    pub driver: Option<String>,
    /// Settings of the provider that opens it.
    #[map(default)]
    #[schema(title = "Settings", section = "settings")]
    pub options: BTreeMap<String, Value>,
}

/// What a profile applies to: everything stated must hold, and stating nothing matches nothing.
#[derive(ToValue, FromValue, Schema, Form, Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct Match {
    /// Tags it must have, all of them.
    #[map(default)]
    #[schema(title = "Tags")]
    pub tags: Vec<String>,
    /// The folder it must be in, as names joined by `/`; a last part `*` takes the folders inside it too.
    #[schema(title = "Folder")]
    pub folder: Option<String>,
    /// The whole host name, ignoring case; `*` is any run of characters and `?` any one.
    #[schema(title = "Host")]
    pub host: Option<String>,
    /// The protocol or, for a source, the provider, with the same `*` and `?`.
    #[schema(title = "Protocol", format = "bohio-app-scheme")]
    pub scheme: Option<String>,
    /// The kind of record.
    #[schema(title = "Kind")]
    pub kind: Option<Kind>,
}

/// A kind of record.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[map(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Kind {
    /// Folders
    Folder,
    /// Hosts
    Host,
    /// Connections
    Connection,
    /// Profiles
    Profile,
    /// Sources
    Source,
}

/// Any of the records a person edits.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq)]
#[map(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Record {
    /// A folder.
    Folder(Folder),
    /// A machine.
    Host(Host),
    /// A way into something.
    Connection(Connection),
    /// A rule.
    Profile(Profile),
    /// Something that finds connections.
    Source(Source),
}

/// Something that was opened. It keeps what it needs to be read after the connection is gone.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Opening {
    /// Its id.
    pub id: String,
    /// The connection; absent when the address was typed.
    pub connection: Option<String>,
    /// The connection's name then.
    pub name: String,
    /// The protocol.
    pub scheme: String,
    /// The address, never with a user name or a password.
    pub address: String,
    /// When.
    pub at: Timestamp,
    /// How it went, once that is known.
    pub outcome: Option<String>,
}

impl Opening {
    /// An opening of `address` with the protocol `scheme`, at `at`.
    #[must_use]
    pub fn new(scheme: impl Into<String>, address: impl Into<String>, at: Timestamp) -> Self {
        Self {
            id: crate::new_id(),
            connection: None,
            name: String::new(),
            scheme: scheme.into(),
            address: address.into(),
            at,
            outcome: None,
        }
    }
}

/// A machine the person said to trust from then on, by the key it proved.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Trusted {
    /// The machine, as the protocol and the address it is reached by: `ssh://HOST:PORT`.
    pub machine: String,
    /// What its key is.
    pub algorithm: String,
    /// The key's fingerprint, as the protocol writes it.
    pub fingerprint: String,
    /// Since when.
    pub at: Timestamp,
}

impl Trusted {
    /// `machine`, trusted since `at` by the `algorithm` key with `fingerprint`.
    #[must_use]
    pub fn new(
        machine: impl Into<String>,
        algorithm: impl Into<String>,
        fingerprint: impl Into<String>,
        at: Timestamp,
    ) -> Self {
        Self {
            machine: machine.into(),
            algorithm: algorithm.into(),
            fingerprint: fingerprint.into(),
            at,
        }
    }
}

/// An app that is let in to what is shared, by the key it proves. Being let in shares nothing with it: a [`Share`] does.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Guest {
    /// The id its key proves.
    pub id: String,
    /// What the person calls it.
    pub name: String,
    /// Since when.
    pub at: Timestamp,
}

impl Guest {
    /// The app `id`, called `name`, let in since `at`.
    #[must_use]
    pub fn new(id: impl Into<String>, name: impl Into<String>, at: Timestamp) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            at,
        }
    }
}

/// What a guest may do with a part of the collection. One nearer to a connection goes before one further out, and of two
/// as near the one that denies.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Share {
    /// Its id.
    pub id: String,
    /// The guest's id.
    pub guest: String,
    /// The folder, host or connection that is shared; absent for everything there is and will be.
    pub record: Option<String>,
    /// What it allows: `viewer`, `operator`, or single acts by the names Bohío has for them, as `exec`. Nothing is found
    /// without `machine.see`, which both of those hold.
    pub rights: Vec<String>,
    /// Whether it takes them away instead.
    #[map(default)]
    pub denied: bool,
}

impl Share {
    /// Allows `guest` these `rights` on `record`, or on everything.
    #[must_use]
    pub fn new(
        guest: impl Into<String>,
        record: Option<String>,
        rights: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        Self {
            id: crate::new_id(),
            guest: guest.into(),
            record,
            rights: rights.into_iter().map(Into::into).collect(),
            denied: false,
        }
    }
}

/// What a person chose for the whole collection.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Choices {
    /// Whether what is opened is remembered.
    #[map(default = true)]
    pub keep_history: bool,
    /// When the store of secrets asks to be unlocked.
    pub unlock: Option<String>,
    /// Whether the vaults are locked when the system is locked or goes to sleep; absent, they are.
    pub lock_with_system: Option<bool>,
    /// Where a new password is kept when the person says no other place: a vault's name, or `NAME/OTHER`; absent, in `local`.
    pub keep_in: Option<String>,
    /// How large a terminal's letters are, in logical pixels; absent, as large as the app draws them.
    pub terminal_size: Option<u16>,
    /// Whether Ctrl+V goes to the program in a terminal, instead of pasting; absent, it pastes.
    pub ctrl_v_typed: Option<bool>,
    /// Whether several lines are pasted into a terminal without asking; absent, it asks.
    pub lines_unasked: Option<bool>,
    /// The look the app is drawn in, by its id; absent, the app's own.
    pub look: Option<String>,
    /// `light` or `dark`; absent, as the system has it.
    pub mode: Option<String>,
    /// The language the app speaks, as `es` or `pt-BR`; absent, the system's.
    pub language: Option<String>,
    /// Where other apps are let in while the app runs, as `pipe://bohio-app`; absent, nowhere.
    pub share_at: Option<Vec<String>>,
    /// Whether the app is announced on the local network while other computers' apps are let in; absent, it is.
    pub announce: Option<bool>,
    /// The keys of the app's shortcuts that are not the standard ones, as `Ctrl+Alt+K`, by the shortcut's id; `none` for
    /// one that has no keys.
    pub shortcuts: Option<BTreeMap<String, String>>,
}

impl Default for Choices {
    fn default() -> Self {
        Self {
            keep_history: true,
            unlock: None,
            lock_with_system: None,
            keep_in: None,
            terminal_size: None,
            ctrl_v_typed: None,
            lines_unasked: None,
            look: None,
            mode: None,
            language: None,
            share_at: None,
            announce: None,
            shortcuts: None,
        }
    }
}

/// Something in an imported file that no record took.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Leftover {
    /// The part of the file.
    pub section: String,
    /// Which entry of it, counted from 1; 0 for the section itself.
    pub entry: u32,
    /// The field; empty for the whole entry.
    pub field: String,
    /// Why, for a person.
    pub words: String,
    /// What was there. Absent for a secret, which stays in the file alone.
    pub value: Option<Value>,
}
