//! What crosses between the core and an app: plain data, described by guatiao.

use std::collections::BTreeMap;
use std::path::PathBuf;

pub use crate::behind::GatewayOptions;
pub use bohio_api::ask::{Identity, Question};
pub use bohio_app_collection::others::{Found, Tool};
use bohio_app_collection::{Opening, RecordForm, Trusted};
use guatiao::{Bytes, FromValue, Schema, Secret, ToValue, Value};

/// What the core is built from.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Settings {
    /// The file with the key this app proves itself with to a node, made on first use.
    pub key_file: PathBuf,
    /// The file the collection is in, unless `bohio-app.cfg` names another place. Without one nothing is kept.
    pub collection: Option<PathBuf>,
    /// The `bohio-app.cfg` to read in place of the system's and the user's.
    pub config: Option<PathBuf>,
    /// Whether passwords are read from and kept in the vaults `bohio-app.cfg` names.
    #[map(default)]
    pub vaults: bool,
}

impl Settings {
    /// A core whose key is in `key_file`.
    #[must_use]
    pub fn new(key_file: impl Into<PathBuf>) -> Self {
        Self {
            key_file: key_file.into(),
            collection: None,
            config: None,
            vaults: false,
        }
    }

    /// This, with the vaults `bohio-app.cfg` names.
    #[must_use]
    pub const fn vaults(mut self) -> Self {
        self.vaults = true;
        self
    }

    /// This, with a collection in `file` unless `config`, or without one the system's and the user's `bohio-app.cfg`, names
    /// another place.
    #[must_use]
    pub fn collection(mut self, file: impl Into<PathBuf>, config: Option<PathBuf>) -> Self {
        self.collection = Some(file.into());
        self.config = config;
        self
    }
}

/// A session to open.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Open {
    /// Where the machine is. A node: a host with or without a port, or `tcp`, `ws`, `wss` or `webtransport` `://` and an
    /// address; with `#` and an id after it, the machine that node leads to by that id. A machine without Bohío: `ssh://user@host:port`, `vnc://host:port`, or a device of this one,
    /// `serial://COM3`.
    pub address: String,
    /// The id the node at `address` must prove. Without one the core asks whether to trust the node.
    pub node: Option<String>,
    /// The account on a machine without Bohío, in place of one in the address.
    pub username: Option<String>,
    /// The settings of what opens a machine without Bohío.
    #[map(default)]
    pub settings: BTreeMap<String, Value>,
    /// The id of the kept source that found it there. What that source signs in with opens it, as long as it is the same server.
    pub source: Option<String>,
    /// What to open there.
    pub surface: Surface,
    /// Nothing that is typed or clicked is sent there, until [`Session::watch`](crate::Session::watch) says otherwise.
    #[map(default)]
    pub view_only: bool,
    /// Play the machine's sound here from the start, where it has any.
    #[map(default)]
    pub play_sound: bool,
}

impl Open {
    /// Opens `surface` of the node at `address`.
    #[must_use]
    pub fn new(address: impl Into<String>, surface: Surface) -> Self {
        Self {
            address: address.into(),
            node: None,
            username: None,
            settings: BTreeMap::new(),
            source: None,
            surface,
            view_only: false,
            play_sound: false,
        }
    }

    /// This, for the node `id` and no other.
    #[must_use]
    pub fn node(mut self, id: impl Into<String>) -> Self {
        self.node = Some(id.into());
        self
    }
}

/// Where other apps are to be let in.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Serving {
    /// Where to listen: `pipe://NAME` for this user's programs on this computer, `tcp://127.0.0.1:PORT` with 0 for any
    /// port, or what else Bohío listens on.
    pub endpoints: Vec<String>,
    /// Whether a place that other computers reach is announced on the local network.
    #[map(default = true)]
    pub announce: bool,
}

impl Serving {
    /// Listens at `endpoints`, and is announced where other computers reach one.
    #[must_use]
    pub fn at(endpoints: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            endpoints: endpoints.into_iter().map(Into::into).collect(),
            announce: true,
        }
    }

    /// The same, announced or not.
    #[must_use]
    pub fn announced(mut self, announce: bool) -> Self {
        self.announce = announce;
        self
    }
}

/// Where other apps are let in.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Served {
    /// The id this program proves to them.
    pub id: String,
    /// Where it listens, with the ports it was given.
    pub endpoints: Vec<String>,
    /// The name it is announced under on the local network; absent when it is not.
    pub announced_as: Option<String>,
    /// Why it is not announced, though it was to be.
    pub not_announced: Option<String>,
}

/// What a session shows.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[map(tag = "surface", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Surface {
    /// A new terminal, which ends with the session.
    #[schema(title = "A terminal")]
    Terminal {
        /// A shell the node offers (`sh`, `bash`, `zsh`, `cmd`, `powershell`, `pwsh`), or `console` for the terminal that
        /// everybody on the node shares. When absent, a new terminal with the node's usual shell.
        #[schema(title = "Shell")]
        shell: Option<String>,
        /// Where it starts, as the node writes paths.
        #[schema(title = "Folder")]
        folder: Option<String>,
        /// The `TERM` it starts with.
        #[schema(title = "Terminal type", advanced)]
        term: Option<String>,
        /// The first size, in columns.
        #[schema(title = "Columns", advanced)]
        columns: Option<u16>,
        /// The first size, in rows.
        #[schema(title = "Rows", advanced)]
        rows: Option<u16>,
    },
    /// A session the node already runs, which outlives this one.
    #[schema(title = "A running session")]
    Attached {
        /// The node's id of it.
        #[schema(title = "Its id")]
        id: String,
    },
    /// The node's screen, with its keyboard, pointer and clipboard as far as the node allows them.
    #[schema(title = "The screen")]
    Desktop {
        /// The id of the display; the primary one when absent.
        #[schema(title = "Display")]
        display: Option<String>,
    },
}

/// Something that happened in a session, or in a search: its number is told as the session's.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq)]
#[map(tag = "event", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Event {
    /// Something only the person knows is needed: whether a machine is the one they mean, a password. The session waits
    /// for the answer.
    Asked {
        /// The session.
        session: u64,
        /// The number to answer with.
        number: u64,
        /// The question.
        question: Question,
        /// Whether the answer can be kept for the next time.
        keepable: bool,
        /// The vaults a password that is typed can be kept in; empty for what cannot be.
        #[map(default)]
        vaults: Vec<String>,
        /// Whether a login of a vault can answer it, as [`Reply::login`].
        #[map(default)]
        from_vault: bool,
    },
    /// The question is of no use any more, and its answer would not be taken.
    Withdrawn {
        /// The session.
        session: u64,
        /// The question's number.
        number: u64,
    },
    /// The session is open.
    Opened {
        /// The session.
        session: u64,
        /// The id a node proved; absent for a machine without Bohío.
        node: Option<String>,
        /// Whether the node takes input.
        controls: bool,
        /// Whether the node shares its clipboard.
        clipboard: bool,
        /// Whether the size of its screen can be asked for.
        #[map(default)]
        resizes: bool,
        /// Whether a Break can be sent, as to a serial line.
        #[map(default)]
        breaks: bool,
        /// Whether nothing that is typed or clicked here is sent.
        #[map(default)]
        view_only: bool,
    },
    /// The terminal printed.
    Output {
        /// The session.
        session: u64,
        /// What it printed.
        data: Bytes,
    },
    /// A part of the picture changed. Read it from the session.
    Picture {
        /// The session.
        session: u64,
        /// The size of the whole picture.
        width: u32,
        /// The size of the whole picture.
        height: u32,
        /// The part that changed.
        changed: Area,
    },
    /// What the node's clipboard holds, which was asked for.
    Copied {
        /// The session.
        session: u64,
        /// What it holds.
        clip: Clip,
    },
    /// Something else was put on the machine's clipboard. It comes when it is asked for.
    ClipboardChanged {
        /// The session.
        session: u64,
    },
    /// The machine's pointer looks like this from now on, and is not in the picture. Without this event it is.
    Pointer {
        /// The session.
        session: u64,
        /// Its width in pixels; 0 for one that is hidden.
        width: u32,
        /// Its height in pixels.
        height: u32,
        /// The pixel that points, from the left edge.
        hot_x: u32,
        /// The pixel that points, from the top edge.
        hot_y: u32,
        /// Its rows with nothing between them: red, green, blue and opacity.
        rgba: Bytes,
    },
    /// What the machine says of itself.
    Screen {
        /// The session.
        session: u64,
        /// What the desktop is called.
        name: Option<String>,
        /// Which locks of its keyboard are on; absent when it does not tell.
        locks: Option<Locks>,
        /// Whether it has sound that can be played here.
        #[map(default)]
        sound: bool,
    },
    /// Whether the machine's sound is played here.
    Sound {
        /// The session.
        session: u64,
        /// It is, from now on.
        playing: bool,
    },
    /// The machine rang its bell.
    Bell {
        /// The session.
        session: u64,
    },
    /// Something the person should be told, while the session goes on.
    Notice {
        /// The session.
        session: u64,
        /// The words.
        words: String,
    },
    /// A search found a machine, or has more to say of it: it takes the place of the one with its id.
    Found {
        /// The search.
        session: u64,
        /// The machine.
        machine: Machine,
    },
    /// A machine a search found is not there any more.
    Gone {
        /// The search.
        session: u64,
        /// The machine's id.
        id: String,
    },
    /// A search that goes on has told everything there is now.
    Looked {
        /// The search.
        session: u64,
    },
    /// How the machine of a kept connection is, which was asked for.
    Checked {
        /// The check.
        session: u64,
        /// The connection's id.
        id: String,
        /// How it is.
        reach: Reach,
        /// Why, for a person; empty when there is no more to say.
        words: String,
    },
    /// An app that is not let in came and proved its key. It heard nothing, and may be let in for the next time.
    Knocked {
        /// The id its key proves, to be compared with what the app shows of itself.
        app: String,
        /// Where it came from, when that is known.
        from: Option<String>,
    },
    /// An app that is let in opened a machine the person shares with it, or let go of it.
    Visited {
        /// The number the machine's questions come under. Its end is told as a session's.
        session: u64,
        /// The app's id.
        app: String,
        /// The connection's id.
        connection: String,
        /// Whether it is there now.
        here: bool,
    },
    /// The session is over. Nothing about it follows.
    Ended {
        /// The session.
        session: u64,
        /// How.
        ending: Ending,
        /// The exit code, for a program that ended with one.
        code: Option<i32>,
        /// The detail, for a person; empty when there is none.
        words: String,
    },
}

impl Event {
    /// The session it is about; 0 for none.
    #[must_use]
    pub fn session(&self) -> u64 {
        match self {
            Self::Asked { session, .. }
            | Self::Withdrawn { session, .. }
            | Self::Opened { session, .. }
            | Self::Output { session, .. }
            | Self::Picture { session, .. }
            | Self::Copied { session, .. }
            | Self::ClipboardChanged { session }
            | Self::Pointer { session, .. }
            | Self::Screen { session, .. }
            | Self::Bell { session }
            | Self::Sound { session, .. }
            | Self::Notice { session, .. }
            | Self::Found { session, .. }
            | Self::Gone { session, .. }
            | Self::Looked { session }
            | Self::Checked { session, .. }
            | Self::Visited { session, .. }
            | Self::Ended { session, .. } => *session,
            Self::Knocked { .. } => 0,
        }
    }
}

/// Whether a machine answers, as far as opening a TCP connection to it tells. Answering does not mean that it lets
/// anybody in, and one that does not may still be opened.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Copy, PartialEq, Eq)]
#[map(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Reach {
    /// It took the connection.
    Answers,
    /// It is there, and nothing listens on the port.
    Refused,
    /// Nothing came back in time.
    Silent,
    /// There is no machine of that name.
    NotFound,
    /// There is no way to its address from here.
    Unusable,
    /// It cannot be told this way.
    Unchecked,
}

/// The locks of a keyboard that are on.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Locks {
    /// Caps Lock.
    pub caps: bool,
    /// Num Lock.
    pub num: bool,
    /// Scroll Lock.
    pub scroll: bool,
}

/// The answer to a question.
#[derive(ToValue, FromValue, Schema, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct Reply {
    /// What was filled in, by the names of the question's fields; for a question about a machine, the fingerprint that is
    /// accepted, as `fingerprint`. Absent when the person does not answer it.
    #[schema(sensitive)]
    pub values: Option<BTreeMap<String, Value>>,
    /// Trust the machine from now on, not only this time.
    #[map(default)]
    pub always: bool,
    /// The vault to keep a password in, one of those the question named, once it let the person in.
    pub keep_in: Option<String>,
    /// In place of values, the reference to a login of a vault whose password answers, where the question said so. A kept
    /// connection names it from then on, once it let the person in.
    pub login: Option<String>,
}

impl Reply {
    /// The person does not answer.
    #[must_use]
    pub fn declined() -> Self {
        Self::default()
    }

    /// The person filled in `values`.
    #[must_use]
    pub fn filled(values: impl IntoIterator<Item = (String, Value)>) -> Self {
        Self {
            values: Some(values.into_iter().collect()),
            always: false,
            keep_in: None,
            login: None,
        }
    }

    /// The password `reference` names.
    #[must_use]
    pub fn from_vault(reference: impl Into<String>) -> Self {
        Self {
            login: Some(reference.into()),
            ..Self::default()
        }
    }

    /// This, to be kept in `vault`.
    #[must_use]
    pub fn kept_in(mut self, vault: impl Into<String>) -> Self {
        self.keep_in = Some(vault.into());
        self
    }

    /// The machine with this fingerprint is the one they mean, this time or `always`.
    #[must_use]
    pub fn trusting(fingerprint: &str, always: bool) -> Self {
        let accepted = (Question::TRUSTED.to_owned(), Value::from(fingerprint));
        Self {
            always,
            ..Self::filled([accepted])
        }
    }
}

impl std::fmt::Debug for Reply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // What was filled in may be a password.
        f.debug_struct("Reply")
            .field("answered", &self.values.is_some())
            .field("always", &self.always)
            .field("keep_in", &self.keep_in)
            .field("login", &self.login.is_some())
            .finish()
    }
}

/// How a session ended.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Copy, PartialEq, Eq)]
#[map(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Ending {
    /// This side closed it.
    Closed,
    /// The program in the terminal ended, or a search found all there is.
    Exited,
    /// The node ended it.
    ByNode,
    /// The link was lost.
    Lost,
    /// The node was not reached.
    Unreachable,
    /// The node is not trusted, or proved another id than the one expected.
    NotTrusted,
    /// The node does not allow it.
    Refused,
    /// The request, or what the node answered, cannot be used.
    Failed,
}

/// What of a machine's sound has arrived since it was last read.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
pub struct Sound {
    /// Frames a second. 0 when nothing has arrived.
    pub rate: u32,
    /// Samples in one frame, taking turns. 0 when nothing has arrived.
    pub channels: u32,
    /// Signed, 16 bits, the low byte first. Silence is as many zeros as its frames take.
    pub samples: Bytes,
}

/// What a clipboard holds: one content in each format it can be pasted as.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Default, PartialEq, Eq)]
pub struct Clip {
    /// It as text.
    pub text: Option<String>,
    /// It as HTML, as the program it was copied in wrote it.
    pub html: Option<String>,
    /// It as a picture, a PNG.
    pub picture: Option<Bytes>,
    /// Whoever copied it asked that it is not kept, as password managers do.
    #[map(default)]
    pub private: bool,
}

/// A part of a picture, in its pixels.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Area {
    /// Its left edge.
    pub x: u32,
    /// Its top edge.
    pub y: u32,
    /// Its width.
    pub width: u32,
    /// Its height.
    pub height: u32,
}

impl Area {
    /// The smallest area that holds both.
    #[must_use]
    pub fn with(self, other: Self) -> Self {
        let (x, y) = (self.x.min(other.x), self.y.min(other.y));
        let right = |area: Self| area.x.saturating_add(area.width);
        let bottom = |area: Self| area.y.saturating_add(area.height);
        Self {
            x,
            y,
            width: right(self).max(right(other)) - x,
            height: bottom(self).max(bottom(other)) - y,
        }
    }
}

/// What happened since the last call, in order.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Default)]
pub struct News {
    /// The events.
    pub events: Vec<Event>,
}

/// What was opened, the newest first.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Default)]
pub struct History {
    /// The openings.
    pub openings: Vec<Opening>,
}

/// The machines the person trusts, by address.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Default)]
pub struct TrustedMachines {
    /// The machines.
    pub machines: Vec<Trusted>,
}

/// How the records are filled in by a person.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Forms {
    /// By kind of record: `folder`, `host`, `connection`, `profile`, `source`.
    pub records: BTreeMap<String, RecordForm>,
    /// The settings of a connection, by protocol: those this version opens.
    pub settings: BTreeMap<String, RecordForm>,
    /// The settings of a source, by provider: those this version looks with.
    #[map(default)]
    pub seekers: BTreeMap<String, RecordForm>,
}

/// What this version opens and looks with.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Default)]
pub struct Protocols {
    /// The protocols of machines without Bohío.
    pub protocols: Vec<Protocol>,
    /// What looks for machines.
    #[map(default)]
    pub seekers: Vec<Seeker>,
}

/// Something that looks for machines.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct Seeker {
    /// Its provider, which a source that is kept names.
    pub provider: String,
    /// What a person calls it.
    pub name: String,
    /// It cannot look before a person says where, so it is used by a source that is kept.
    pub needs_settings: bool,
}

/// A machine a search found.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct Machine {
    /// The same each time it is found, also in another search with the same provider.
    pub id: String,
    /// What it calls itself. It is the machine's word, or that of whoever announces it.
    pub name: String,
    /// What it is part of.
    pub group: Option<String>,
    /// More of it, for a person.
    pub detail: Option<String>,
    /// How it is, in the provider's own word.
    pub state: Option<String>,
    /// What else is known of it, as `name:value` or one word.
    #[map(default)]
    pub tags: Vec<String>,
    /// How it can be opened, the usual way first. None when it cannot be opened now.
    #[map(default)]
    pub ways: Vec<Way>,
    /// What a person can do so that it can be opened.
    pub advice: Option<String>,
}

/// A way to open a machine that was found.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct Way {
    /// Its address, with the protocol.
    pub address: String,
    /// A name for this way, where there are several.
    pub name: Option<String>,
    /// What opens it; absent when this version has no such protocol.
    pub open: Option<Open>,
    /// Set when it is no machine to open but leads to others: what a source that looks there is set up with.
    pub leads: Option<GatewayOptions>,
}

/// A protocol of machines without Bohío.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct Protocol {
    /// What an address of it begins with, without `://`.
    pub scheme: String,
    /// Its machines show a screen, which is what to open there when nothing else is said: [`Surface::Desktop`].
    #[map(default)]
    pub screen: bool,
    /// Its machines give a terminal. With a screen beside it, either is opened there.
    #[map(default)]
    pub terminal: bool,
    /// All that crosses can be read on the way, whatever the machine is set to.
    #[map(default)]
    pub in_the_clear: bool,
}

/// What reaches a vault, and what it takes.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct VaultProvider {
    /// What a vault's `provider` names.
    pub id: String,
    /// Its name for people.
    pub name: String,
    /// Whether it can run here.
    pub available: bool,
    /// Why it cannot, when it cannot.
    pub why: Option<String>,
    /// The schema of its own settings, with no reference left in it, for a form.
    pub settings: Option<Value>,
}

/// The providers of vaults there are.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Default)]
pub struct VaultProviders {
    /// One each.
    pub providers: Vec<VaultProvider>,
}

/// How a vault stands.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Copy, PartialEq, Eq)]
#[map(rename_all = "snake_case")]
#[non_exhaustive]
pub enum VaultState {
    /// It answers.
    Unlocked,
    /// It answers once it is opened.
    Locked,
    /// It cannot answer here, and opening it would not change that.
    Unavailable,
    /// It says something this version does not know.
    Unknown,
    /// Its table cannot be used, or its provider failed: `why` says which.
    Broken,
}

/// Something that can be done to a vault now, such as making its store or changing its password.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct VaultAction {
    /// What `act` is told.
    pub name: String,
    /// Its name for people.
    pub title: String,
    /// The schema of what it asks for, when it asks.
    pub form: Option<Value>,
}

/// One vault, and how it stands.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct VaultRow {
    /// Its name, as a reference says it.
    pub name: String,
    /// The provider its table names.
    pub provider: String,
    /// The provider's name for people.
    pub provider_name: String,
    /// What its provider calls this one.
    pub title: Option<String>,
    /// How it stands.
    pub state: VaultState,
    /// Why it does not answer, in words that hold no value.
    pub why: Option<String>,
    /// Whether `unlock` takes a password. A locked vault that takes none is opened by an action, or outside this app.
    pub takes_secret: bool,
    /// Whether `lock` does something.
    pub can_lock: bool,
    /// Whether a password can be kept in it.
    pub can_write: bool,
    /// Where in it one can be kept now, as `keep` and [`Reply::keep_in`] take it: its own name, or `NAME/OTHER` for each
    /// open vault that one leads to.
    #[map(default)]
    pub places: Vec<String>,
    /// In how many seconds it locks itself, when it does.
    pub locks_in: Option<u32>,
    /// What can be done to it now.
    pub actions: Vec<VaultAction>,
    /// The system's file it comes from, when it does: it is then changed there and not here.
    pub fixed: Option<String>,
    /// Whether it is there without a table. A change of it writes one.
    #[map(default)]
    pub built_in: bool,
}

/// The vaults of `bohio-app.cfg`.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct VaultList {
    /// The file a change is written to.
    pub file: String,
    /// Which content of it this is, to be handed back with a change.
    pub revision: String,
    /// Whether it is TOML, and so changed in place. Another format is written whole only when the person says so, and
    /// loses its comments and layout.
    pub toml: bool,
    /// The vaults, by name.
    pub vaults: Vec<VaultRow>,
}

/// One vault's settings, as a form shows them.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct VaultForm {
    /// Its name.
    pub name: String,
    /// Its provider.
    pub provider: String,
    /// The provider's settings. Where one is a secret, or nothing says it is not, `placeholder` stands for it; a setting
    /// that names where a secret is kept is shown.
    pub settings: Value,
    /// What stands for a secret. Handed back where it stands, what is kept is kept.
    pub placeholder: String,
    /// The secret of another vault that opens this one.
    pub unlock_with: Option<String>,
    /// Which content of the file this was read from, to be handed back with a change.
    pub revision: String,
    /// Whether the file is TOML, as [`VaultList::toml`] says.
    pub toml: bool,
    /// The system's file it comes from, when it does.
    pub fixed: Option<String>,
}

/// A vault to check or to keep.
#[derive(ToValue, FromValue, Schema, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct VaultSaving {
    /// The name it has now; absent for a new one.
    pub was: Option<String>,
    /// The name it is to have. It holds no slash.
    pub name: String,
    /// Its provider.
    pub provider: String,
    /// The provider's settings. A secret is never one: it is `secret:NAME/ITEM#FIELD` or `file:PATH`.
    #[schema(sensitive)]
    pub settings: Option<Value>,
    /// The secret of another vault that opens this one.
    pub unlock_with: Option<String>,
    /// The content of the file the change was made from.
    pub revision: String,
    /// Write a file that is not TOML whole, which loses its comments and layout.
    #[map(default)]
    pub write_whole: bool,
}

/// What opens a vault.
#[derive(ToValue, FromValue, Schema, Clone, Default)]
#[map(default)]
#[non_exhaustive]
pub struct VaultUnlocking {
    /// Its password.
    pub secret: Option<Secret<String>>,
    /// What the form of an earlier answer asked for.
    #[schema(sensitive)]
    pub input: Option<Value>,
}

/// A password to keep in a vault.
#[derive(ToValue, FromValue, Schema, Clone, Default)]
#[map(default)]
#[non_exhaustive]
pub struct VaultKeeping {
    /// What it is called there.
    pub title: String,
    /// The account it is of.
    pub account: Option<String>,
    /// The password.
    pub secret: Option<Secret<String>>,
    /// The reference to the one it takes the place of, when that is in the same vault.
    pub replaces: Option<String>,
}

/// A login a vault holds, with no password in it.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct VaultLogin {
    /// What a connection names it by.
    pub reference: String,
    /// What it is called there.
    pub title: String,
    /// The user name it is of.
    pub account: Option<String>,
    /// What it is for.
    pub hosts: Vec<String>,
    /// The vault it is in, where the one that was asked leads to others.
    pub vault: Option<String>,
    /// Whether another program keeps it there, and nothing says what it is for.
    #[map(default)]
    pub foreign: bool,
}

/// A vault that another one leads to, and that did not say what it holds.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct VaultShut {
    /// Its name there.
    pub name: String,
    /// How it stands.
    pub state: VaultState,
}

/// The logins of a vault.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq, Default)]
pub struct VaultLogins {
    /// One each.
    pub logins: Vec<VaultLogin>,
    /// The vaults it leads to whose logins are not among them.
    #[map(default)]
    pub shut: Vec<VaultShut>,
    /// Why there may be more than these, when it stopped saying.
    pub why: Option<String>,
}

/// Something to do to a vault.
#[derive(ToValue, FromValue, Schema, Clone, Default)]
#[map(default)]
#[non_exhaustive]
pub struct VaultActing {
    /// The action, by its name.
    pub action: String,
    /// What its form asked for.
    #[schema(sensitive)]
    pub input: Option<Value>,
}

/// How an `unlock` or an `act` ended.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Copy, PartialEq, Eq)]
#[map(rename_all = "snake_case")]
#[non_exhaustive]
pub enum VaultOutcome {
    /// It was done.
    Done,
    /// A password that is not the right one, or the vault's own rules say no.
    Refused,
    /// The vault asks for more: `form` says what, and the same call with it goes on.
    NeedsInput,
    /// Somebody else must act first, such as the person at a window of the system's.
    Waiting,
    /// It is still locked.
    Locked,
    /// It cannot be done here.
    Unavailable,
    /// The vault cannot be reached just now.
    Unreachable,
    /// What was to be done is done already, or cannot be done as it stands.
    Conflict,
    /// Another end, said in `why`.
    Other,
}

/// What an `unlock` or an `act` answered.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct VaultAnswer {
    /// How it ended.
    pub outcome: VaultOutcome,
    /// Why it was not done, in words that hold no value.
    pub why: Option<String>,
    /// When it needs input: the schema of what to give.
    pub form: Option<Value>,
    /// How the vault stands now.
    pub vault: VaultRow,
}
