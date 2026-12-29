//! What other tools keep, read into records: PuTTY, mRemoteNG, Remmina and Microsoft's Remote Desktop. And what another Bohío app exported.
//!
//! Reading changes and keeps nothing. Each connection and folder of another tool is new, every such connection has the
//! tag `imported`, and what none takes is in [`Found::leftovers`]: an entry that does not read costs only itself. A leftover's `section` is
//! the name of the entry it is about, after those of its folders, its `entry` the entry's place in the file, and its
//! `field` the name the tool has for it. Passwords and keys are never taken over, and nothing here holds one.
//!
//! Text is UTF-8, or UTF-16 with its mark; other bytes are read as Latin-1.

mod app;
mod mremoteng;
mod putty;
pub(crate) mod rdp;
mod remmina;

use std::borrow::Cow;
use std::io::Read;
use std::path::Path;

use guatiao::{FromValue, Schema, ToValue, Value};

use crate::new_id;
use crate::record::{Connection, Folder, Leftover, Record};
use crate::store::Contents;

/// The largest file that is read, in bytes.
const MAX_BYTES: usize = 32 * 1024 * 1024;
/// The most records one reading makes.
const MAX_RECORDS: usize = 10_000;
/// The most leftovers one reading tells.
const MAX_LEFTOVERS: usize = 40_000;
/// The most folders inside one another.
const MAX_DEPTH: usize = 32;
/// The most characters of a name.
const MAX_NAME: usize = 256;
/// The most characters of an address, a user name, a path or a device.
const MAX_TEXT: usize = 1024;
/// What every connection read here is tagged with.
const TAG: &str = "imported";

/// The tool a file is of.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Copy, PartialEq, Eq)]
#[map(rename_all = "lowercase")]
#[non_exhaustive]
pub enum Tool {
    /// PuTTY
    Putty,
    /// mRemoteNG
    MRemoteNg,
    /// Remmina
    Remmina,
    /// Remote Desktop
    RemoteDesktop,
    /// The Bohío app
    App,
}

/// What another tool, or another Bohío app, holds.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Found {
    /// The tool.
    pub tool: Tool,
    /// The connections and the folders they are in, none of them kept yet. Another Bohío app's are records of every kind with
    /// the ids they have there.
    pub records: Vec<Record>,
    /// What no record took, and why.
    pub leftovers: Vec<Leftover>,
}

/// Why nothing was read.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The file, or this machine's own sessions, cannot be opened or read.
    #[error("{0}")]
    File(#[from] std::io::Error),
    /// The file is too large.
    #[error("the file is larger than 32 MiB")]
    TooLarge,
    /// It holds too many entries.
    #[error("it holds more entries than can be taken over at once")]
    TooMany,
    /// Its folders go too far inside one another.
    #[error("its folders are inside one another more deeply than is read")]
    TooDeep,
    /// No tool that is read wrote it.
    #[error("it is no file of PuTTY, mRemoteNG, Remmina, Remote Desktop or the Bohío app")]
    Unknown,
    /// A newer Bohío app wrote it.
    #[error("a newer version of the Bohío app wrote the file")]
    Newer,
    /// mRemoteNG encrypted all of it.
    #[error("the whole file is encrypted: export it from mRemoteNG without full file encryption")]
    Encrypted,
    /// It breaks off or is put together wrongly.
    #[error("the file does not read at line {line}")]
    Damaged {
        /// Where, counted from 1.
        line: usize,
    },
}

/// Reads the file at `path`, as [`read`] does its content.
///
/// # Errors
///
/// [`Error`], when nothing of it can be read.
pub fn file(path: &Path) -> Result<Found, Error> {
    let mut bytes = Vec::new();
    let limit = MAX_BYTES as u64 + 1;
    std::fs::File::open(path)?
        .take(limit)
        .read_to_end(&mut bytes)?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    read(&bytes, &name)
}

/// Reads `bytes`, the content of the file `name`: a `.reg` export of PuTTY's sessions, mRemoteNG's `confCons.xml` or
/// a `.remmina` file, a `.rdp` file, or what [`export`] wrote. The content says which it is, not the name.
///
/// # Errors
///
/// [`Error`], when nothing of it can be read.
pub fn read(bytes: &[u8], name: &str) -> Result<Found, Error> {
    if bytes.len() > MAX_BYTES {
        return Err(Error::TooLarge);
    }
    let text = decode(bytes);
    let start = text.trim_start();
    if start.starts_with('<') {
        mremoteng::read(&text)
    } else if start.starts_with('{') {
        app::read(start)
    } else if putty::is_export(start) {
        putty::export(start)
    } else if remmina::is_file(start) {
        remmina::read(start, name)
    } else if rdp::is_file(start) {
        rdp::read(start, name)
    } else {
        Err(Error::Unknown)
    }
}

/// All of `contents` as the text of a file that [`read`] reads. No password is in it, but where one is kept is.
///
/// # Errors
///
/// Why it cannot be written.
pub fn export(contents: Contents) -> Result<String, String> {
    app::write(contents.records.into_iter().map(|kept| kept.record))
}

/// The sessions PuTTY keeps on this machine for this user: in the registry on Windows, elsewhere in
/// `~/.putty/sessions`. Without any, nothing is found.
///
/// # Errors
///
/// [`Error::File`] when they are there and cannot be read, and [`Error::TooMany`].
pub fn putty_here() -> Result<Found, Error> {
    putty::here()
}

fn decode(bytes: &[u8]) -> Cow<'_, str> {
    let wide = |rest: &[u8], unit: fn([u8; 2]) -> u16| {
        let units = rest.as_chunks::<2>().0.iter().map(|pair| unit(*pair));
        let chars = char::decode_utf16(units);
        chars
            .map(|one| one.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect::<String>()
    };
    match bytes {
        [0xff, 0xfe, rest @ ..] => wide(rest, u16::from_le_bytes).into(),
        [0xfe, 0xff, rest @ ..] => wide(rest, u16::from_be_bytes).into(),
        [0xef, 0xbb, 0xbf, rest @ ..] => eight_bits(rest),
        _ => eight_bits(bytes),
    }
}

/// UTF-8, or else each byte the character of its number.
fn eight_bits(bytes: &[u8]) -> Cow<'_, str> {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.into(),
        Err(_) => bytes
            .iter()
            .copied()
            .map(char::from)
            .collect::<String>()
            .into(),
    }
}

/// An entry of a file, as a leftover names it.
#[derive(Clone, Copy)]
struct At<'a> {
    name: &'a str,
    number: usize,
}

/// What a reading has made so far.
#[derive(Default)]
struct Taking {
    records: Vec<Record>,
    leftovers: Vec<Leftover>,
}

impl Taking {
    /// Says that `field` of an entry is not taken over, and why. An empty `field` is the whole entry.
    fn left(&mut self, at: At<'_>, field: &str, words: impl Into<String>) {
        self.tell(at, field, words.into(), None);
    }

    /// [`left`](Self::left), with what was there. Never for anything that may hold a secret.
    fn left_with(&mut self, at: At<'_>, field: &str, words: impl Into<String>, value: &str) {
        self.tell(
            at,
            field,
            words.into(),
            Some(Value::from(shown(value).as_str())),
        );
    }

    fn password(&mut self, at: At<'_>, field: &str) {
        self.left(at, field, "passwords are not taken over");
    }

    fn tell(&mut self, at: At<'_>, field: &str, words: String, value: Option<Value>) {
        self.leftovers.push(Leftover {
            section: at.name.to_owned(),
            entry: u32::try_from(at.number).unwrap_or(u32::MAX),
            field: label(field),
            words,
            value,
        });
    }

    fn folder(&mut self, name: String, parent: Option<String>, username: Option<String>) -> String {
        let id = new_id();
        self.records.push(Record::Folder(Folder {
            id: id.clone(),
            name,
            parent,
            username,
            ..Folder::default()
        }));
        id
    }

    fn connection(&mut self, connection: Connection) {
        self.records.push(Record::Connection(connection));
    }

    /// Stops a file that holds more than is taken. Asked between entries.
    fn room(&self) -> Result<(), Error> {
        if self.records.len() > MAX_RECORDS || self.leftovers.len() > MAX_LEFTOVERS {
            Err(Error::TooMany)
        } else {
            Ok(())
        }
    }

    fn done(self, tool: Tool) -> Result<Found, Error> {
        self.room()?;
        Ok(Found {
            tool,
            records: self.records,
            leftovers: self.leftovers,
        })
    }
}

/// A connection of the protocol `scheme`, new and with nothing but its tag beside.
fn connection(name: String, scheme: &str) -> Connection {
    Connection {
        id: new_id(),
        name,
        scheme: scheme.to_owned(),
        tags: vec![TAG.to_owned()],
        ..Connection::default()
    }
}

/// A name as it is kept: one line of a bounded length.
fn label(text: &str) -> String {
    let plain = text.chars().filter(|one| !one.is_control());
    plain.take(MAX_NAME).collect::<String>().trim().to_owned()
}

/// `name`, or a word in its place when nothing of it could be kept: a record has a name.
fn or_unnamed(name: String) -> String {
    if name.is_empty() {
        "unnamed".to_owned()
    } else {
        name
    }
}

/// A word of the file as it may be repeated to a person.
fn shown(text: &str) -> String {
    let plain = text.chars().filter(|one| !one.is_control());
    plain.take(40).collect()
}

/// `text` when it can be an address, a user name, a path or a device: one line of a bounded length.
fn one_line(text: &str) -> Option<&str> {
    let fits = text.len() <= MAX_TEXT && !text.chars().any(char::is_control);
    (fits && !text.is_empty()).then_some(text)
}

/// `text` when it names a machine, without the brackets of an IPv6 address.
fn host_name(text: &str) -> Option<&str> {
    let text = text.trim();
    let bare = text
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .unwrap_or(text);
    let stray = |one: char| one.is_whitespace() || "@/\\?#[]\"'<>".contains(one);
    // One colon alone is a port, which is no part of a name.
    let port = |name: &str| name.matches(':').count() == 1;
    one_line(bare).filter(|name| !name.starts_with('-') && !name.contains(stray) && !port(name))
}

/// The port `text` says; none when it is empty or 0.
fn port_of(text: &str) -> Result<Option<u16>, ()> {
    match text.trim() {
        "" => Ok(None),
        text => text
            .parse::<u16>()
            .map(|port| Some(port).filter(|port| *port != 0))
            .map_err(|_| ()),
    }
}

/// Whether a field of this name holds a password or a passphrase.
fn is_secret(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let held = ["password", "passwd", "passphrase"];
    let flag = ["inherit", "disable", "save"];
    held.iter().any(|end| name.ends_with(end)) && !flag.iter().any(|start| name.starts_with(start))
}

/// Whether a key file's setting holds a key itself where the file's name belongs.
fn is_key(text: &str) -> bool {
    text.contains("-----BEGIN") || text.contains("PuTTY-User-Key-File")
}

/// Whether `host` is the machine that looks, as told from where the address is read.
fn is_loopback(host: &str) -> bool {
    host.is_empty()
        || host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}
