//! The kinds an app in another language reaches the core by.

// The kind attribute's expansion calls `to_string`.
#[allow(unused_imports)]
use std::string::ToString;

use guatiao::Secret;
use guatiao::library::kind::{Describe, Kind};
use guatiao::library::{Object, ProviderError};

use bohio_app_collection::{
    Choices, Connection, Contents, Guest, Kind as RecordKind, Record, Resolved, Share, Shared,
    Typed,
};

use crate::model::{
    Clip, Forms, Found, History, News, Open, Protocols, Reply, Served, Serving, Sound,
    TrustedMachines, VaultActing, VaultAnswer, VaultForm, VaultKeeping, VaultList, VaultLogins,
    VaultProviders, VaultRow, VaultSaving, VaultUnlocking,
};

/// The kinds of this module, for `guatiao::library::kind_document`.
pub const KINDS: &[Describe] = &[
    <dyn Core as Kind>::describe,
    <dyn Session as Kind>::describe,
    <dyn Collection as Kind>::describe,
    <dyn Vaults as Kind>::describe,
];

/// The core of one app: its key, its sessions and what happens in them.
#[guatiao::kind(name = "bohio_app_core")]
pub trait Core: Send + Sync {
    /// The id a node knows this app by, which a person approves there.
    fn client_id(&self) -> Result<String, ProviderError>;

    /// The protocols of machines without Bohío that `open` takes. Any other address is one of a node.
    fn protocols(&self) -> Result<Protocols, ProviderError>;

    /// Begins to open a session and answers its number at once. What becomes of it is in the news. The history holds only
    /// what was opened with `open_saved`.
    fn open(&self, request: Open) -> Result<u64, ProviderError>;

    /// Begins to open the saved connection `id`, with all it inherits, as `open` does.
    fn open_saved(&self, id: &str) -> Result<u64, ProviderError>;

    /// Begins to open `connection`, which is not kept, with all it would inherit, as `open` does.
    fn open_once(&self, connection: Connection) -> Result<u64, ProviderError>;

    /// Begins to look for machines with `provider`, one of the seekers, and answers the search's number. What it finds is
    /// in the news. With `watch` it goes on and tells who comes and goes.
    fn search(&self, provider: &str, watch: bool) -> Result<u64, ProviderError>;

    /// Begins to look with the source `id` that is kept, as `search` does.
    fn search_saved(&self, id: &str, watch: bool) -> Result<u64, ProviderError>;

    /// Begins to look whether the machines of the kept connections `ids` answer, and answers the check's number. How each is
    /// comes in the news. A TCP connection is opened to each and closed again with nothing sent, a few at a time.
    fn check(&self, ids: Vec<String>) -> Result<u64, ProviderError>;

    /// Begins to read the password of the kept connection `id`, to be given out in its address, and answers a number. The
    /// person may be asked to unlock its vault, as in a search. Once it has ended well, `take_address` has the address.
    fn address_with_password(&self, id: &str) -> Result<u64, ProviderError>;

    /// The address with its password that `number` was for, once.
    fn take_address(&self, number: u64) -> Result<Secret<String>, ProviderError>;

    /// Ends the search or the check `number`. Its end is in the news.
    fn stop_search(&self, number: u64) -> Result<(), ProviderError>;

    /// A connection that opens what `request` does, to be kept.
    fn connection_of(&self, request: Open) -> Result<Connection, ProviderError>;

    /// What the person keeps. Refused with the reason when it cannot be used, while sessions open all the same.
    fn collection(&self) -> Result<Object<dyn Collection>, ProviderError>;

    /// The vaults the passwords are kept in. Refused with the reason when this core leaves them alone.
    fn vaults(&self) -> Result<Object<dyn Vaults>, ProviderError>;

    /// Lets other apps see and open what is shared with them, where `how` says; what was served before ends first. An app
    /// that is not let in is told of in the news.
    fn serve(&self, how: Serving) -> Result<Served, ProviderError>;

    /// Ends what `serve` began, and all that other apps have open.
    fn stop_serving(&self) -> Result<(), ProviderError>;

    /// Where other apps are served, if they are.
    fn served(&self) -> Result<Option<Served>, ProviderError>;

    /// Keeps what is shared with an app that is let in: a new share, or a change to the one with its id. Refused when it
    /// names no role and no act there is.
    fn share(&self, share: Share) -> Result<(), ProviderError>;

    /// What happened since the last call, in every session. Waits up to `wait_ms` for something to. One caller at a
    /// time: an event is told once.
    fn news(&self, wait_ms: u32) -> Result<News, ProviderError>;

    /// The session `id`, to act on. Letting go of it leaves the session open.
    fn session(&self, id: u64) -> Result<Object<dyn Session>, ProviderError>;
}

/// One session, open or on its way. No call waits for the node.
#[guatiao::kind(object, name = "bohio_app_session")]
pub trait Session: Send + Sync {
    /// Answers the question `number`.
    fn answer(&self, number: u64, reply: Reply) -> Result<(), ProviderError>;

    /// Types into the terminal: the bytes as they go to it.
    fn write(&self, data: &[u8]) -> Result<(), ProviderError>;

    /// Says how large the terminal is shown.
    fn resize(&self, columns: u16, rows: u16) -> Result<(), ProviderError>;

    /// Sends a Break, where the session said that one can be sent.
    fn send_break(&self) -> Result<(), ProviderError>;

    /// Only watches from now on, or not any more. While it does nothing that is typed or clicked is sent, and no size or
    /// clipboard; every key and button that is down is let go first.
    fn watch(&self, only: bool) -> Result<(), ProviderError>;

    /// Says that `bytes` more of the terminal's output were read. With a megabyte of it unread the machine is not read
    /// from until this is said.
    fn output_read(&self, bytes: u32) -> Result<(), ProviderError>;

    /// Presses or lets go a key of the desktop: an X11 keysym, and a number that is the same for both, or 0.
    fn key(&self, keysym: u32, code: u32, down: bool) -> Result<(), ProviderError>;

    /// Moves the pointer to a pixel of the picture with these buttons down: left 1, middle 2, right 4, the wheel up 8,
    /// down 16, left 32 and right 64, back 128, forward 256.
    fn pointer(&self, x: i32, y: i32, buttons: u16) -> Result<(), ProviderError>;

    /// Puts one content on the node's clipboard, in every format the node takes.
    fn set_clipboard(&self, clip: Clip) -> Result<(), ProviderError>;

    /// Asks for what the node's clipboard holds, which comes in the news.
    fn ask_clipboard(&self) -> Result<(), ProviderError>;

    /// Asks for the whole picture again.
    fn refresh(&self) -> Result<(), ProviderError>;

    /// Asks for the machine's screen to be this large, where the session said that it can be asked.
    fn resize_screen(&self, width: u32, height: u32) -> Result<(), ProviderError>;

    /// Plays the machine's sound here, or stops. The news say whether it is played, and whether there is any.
    fn play_sound(&self, on: bool) -> Result<(), ProviderError>;

    /// What of the machine's sound has arrived since it was last read: its rate, its channels and the samples, signed
    /// and 16 bits with the low byte first. Waits up to `wait_ms` when nothing has, and at most 250. Silence is as many
    /// zeros as its frames take. One answer never mixes a rate or a channel count with another. Nothing arrived has a
    /// rate and a channel count of 0. Refused where the core plays the sound itself.
    fn sound(&self, wait_ms: u32) -> Result<Sound, ProviderError>;

    /// Copies a part of the picture into `pixels` as BGRA, rows `stride` bytes apart.
    fn read_picture(
        &self,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
        stride: u32,
        pixels: &mut [u8],
    ) -> Result<(), ProviderError>;

    /// Ends the session, lets go of every key it holds down on the node, and withdraws its question.
    fn end(&self) -> Result<(), ProviderError>;
}

/// What the person keeps: connections, hosts, folders, profiles and sources, and what was opened.
#[guatiao::kind(object, name = "bohio_app_collection")]
pub trait Collection: Send + Sync {
    /// Every record, and what each connection opens with.
    fn contents(&self) -> Result<Contents, ProviderError>;

    /// A number that grows with every change to a record, by any program.
    fn changes(&self) -> Result<i64, ProviderError>;

    /// Keeps a record: a new one without a revision, a change to the one read at `revision` with it. Answers its
    /// revision. Refused as busy when somebody else changed it first.
    fn save(&self, record: Record, revision: Option<i64>) -> Result<i64, ProviderError>;

    /// Removes a record. What was in it moves out, unless `with_contents` removes that too.
    fn remove(&self, kind: RecordKind, id: &str, with_contents: bool) -> Result<(), ProviderError>;

    /// What a connection, kept or not, opens with, and whose each value is.
    fn resolve(&self, connection: Connection) -> Result<Resolved, ProviderError>;

    /// Takes apart a whole address a person typed, `scheme://user@host:port/path` or a part of it, into the fields of a
    /// connection. Refused with the reason when it does not read.
    fn typed(&self, text: &str) -> Result<Typed, ProviderError>;

    /// The whole address of what a connection opens, with no secret in it. Refused when it has none.
    fn uri(&self, connection: Connection) -> Result<String, ProviderError>;

    /// How each kind of record is filled in. The same for as long as the program runs.
    fn forms(&self) -> Result<Forms, ProviderError>;

    /// What was opened.
    fn history(&self) -> Result<History, ProviderError>;

    /// Forgets what was opened.
    fn clear_history(&self) -> Result<(), ProviderError>;

    /// The machines the person trusts from now on.
    fn trusted(&self) -> Result<TrustedMachines, ProviderError>;

    /// Trusts a machine no longer.
    fn forget(&self, machine: &str) -> Result<(), ProviderError>;

    /// The apps that are let in, and what is shared with each.
    fn shared(&self) -> Result<Shared, ProviderError>;

    /// Lets an app in, with which nothing is shared yet, or changes what it is called.
    fn let_in(&self, guest: Guest) -> Result<(), ProviderError>;

    /// Lets the app `id` in no longer, and forgets all that was shared with it.
    fn turn_away(&self, id: &str) -> Result<(), ProviderError>;

    /// Takes back the share `id`.
    fn unshare(&self, id: &str) -> Result<(), ProviderError>;

    /// What the person chose for all of it.
    fn choices(&self) -> Result<Choices, ProviderError>;

    /// Keeps what the person chose.
    fn choose(&self, choices: Choices) -> Result<(), ProviderError>;

    /// Where all of it is, for a person: a file, or the address of a server without its password.
    fn location(&self) -> Result<String, ProviderError>;

    /// Every record as the text of a file that `look` reads. No password is in it, but where one is kept is.
    fn export(&self) -> Result<String, ProviderError>;

    /// What a file of PuTTY, mRemoteNG, Remmina or Remote Desktop, or one that was exported, holds, or without a file this machine's own PuTTY sessions. Keeps
    /// nothing.
    fn look(&self, file: Option<String>) -> Result<Found, ProviderError>;

    /// Keeps all of these new records, or none, and answers how many. A record whose folder is neither among them nor
    /// kept goes to the top.
    fn take(&self, records: Vec<Record>) -> Result<u64, ProviderError>;
}

/// The `[vault.NAME]` tables of `bohio-app.cfg` and what they reach. No answer holds a secret. A call may wait for a
/// vault that is far away.
#[guatiao::kind(object, name = "bohio_app_vaults")]
pub trait Vaults: Send + Sync {
    /// The providers there are, each with the schema of its settings.
    fn providers(&self) -> Result<VaultProviders, ProviderError>;

    /// The vaults and how each stands, with the revision a change is made from. Nobody is asked anything for it.
    fn list(&self) -> Result<VaultList, ProviderError>;

    /// How the vault `name` stands now.
    fn vault(&self, name: &str) -> Result<VaultRow, ProviderError>;

    /// The settings of the vault `name` for a form, with a placeholder where one may be a secret.
    fn settings(&self, name: &str) -> Result<VaultForm, ProviderError>;

    /// Refused with the reason when `saving` could not be kept. Nothing is written, built or asked.
    fn check(&self, saving: VaultSaving) -> Result<(), ProviderError>;

    /// Keeps a new vault, or a change to one, under its new name when that differs. Refused as busy when the file is not
    /// the one `saving` was made from.
    fn save(&self, saving: VaultSaving) -> Result<(), ProviderError>;

    /// Takes the vault `name` out of the file that was read at `revision`. What the vault keeps stays where it is. A file
    /// that is not TOML is written whole only with `write_whole`.
    fn remove(&self, name: &str, revision: &str, write_whole: bool) -> Result<(), ProviderError>;

    /// Opens a vault. An answer that needs input has a form to fill and give with the next call.
    fn unlock(&self, name: &str, unlocking: VaultUnlocking) -> Result<VaultAnswer, ProviderError>;

    /// Does one of the actions a vault's row lists, such as making its store.
    fn act(&self, name: &str, acting: VaultActing) -> Result<VaultAnswer, ProviderError>;

    /// Keeps a password in a vault that is open, or in a place its row names, and answers the reference to it.
    fn keep(&self, name: &str, keeping: VaultKeeping) -> Result<String, ProviderError>;

    /// Locks a vault again.
    fn lock(&self, name: &str) -> Result<VaultRow, ProviderError>;

    /// What [`Vaults::list`] answers with no vault asked how it stands, for what can be shown at once. A row's state is
    /// `unknown`, or `broken` with why.
    fn outline(&self) -> Result<VaultList, ProviderError>;

    /// The logins of an open vault that hold a password.
    fn logins(&self, name: &str) -> Result<VaultLogins, ProviderError>;
}
