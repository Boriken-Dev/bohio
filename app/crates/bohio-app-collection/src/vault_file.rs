//! Changing one `[vault.NAME]` of `bohio-app.cfg` in place. The person writes the file too: comments, order and every
//! other table stay. A file of another format has no layout to edit, so it is written whole, and only when asked.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use anycfg::Options;
use guatiao::{Map, ToValue, TryAsMut, TryAsRef, Value};
use guatiao_serde::Presentation;
use guatiao_serde::text::toml;
use sha2::{Digest, Sha256};
use toml_edit::{DocumentMut, Item, Table, TableLike};

use crate::setup::{self, Error, Setup, VaultTable};

/// Where the `[vault.NAME]` tables are read from, and the one of them that is written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultFiles {
    /// The system's file, whose tables the other one adds to or goes over. It is never written.
    pub system: Option<PathBuf>,
    /// The file that is written. It need not be there yet.
    pub own: PathBuf,
}

const TOML: &str = "toml";
/// The table of the vaults' tables.
const HEAD: &str = "vault";
const NOT_TABLES: &str = "`vault` in it is not a table of tables";

/// What is done with a file that is not TOML.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NotToml {
    /// It is left as it is.
    #[default]
    Refuse,
    /// It is written again whole in its own format, which loses its comments and layout.
    WriteWhole,
}

/// Why a table was not changed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum VaultChangeError {
    /// The file is not what it was when it was read.
    #[error("{}: it was changed meanwhile; read it again", .0.display())]
    Changed(PathBuf),
    /// A vault of this name is there.
    #[error("there is a vault named {0:?} already")]
    Taken(String),
    /// No vault of this name is there.
    #[error("there is no vault named {0:?}")]
    NotThere(String),
    /// The vault is one of the system's file.
    #[error("{}: the vault {name:?} is the system's, and is changed in that file", file.display())]
    Systems {
        /// The system's file.
        file: PathBuf,
        /// The vault.
        name: String,
    },
    /// The file is not TOML, and the caller did not choose to have it written whole.
    #[error(
        "{}: it is not TOML, and only a TOML file is changed in place; writing it whole loses its comments and layout",
        .0.display()
    )]
    NotToml(PathBuf),
    /// The file cannot be read or written.
    #[error(transparent)]
    File(#[from] Error),
}

impl VaultFiles {
    /// `config` alone, or without it the system's `bohio-app.cfg` and the user's.
    ///
    /// # Errors
    ///
    /// [`Error`] when the user has no folder for settings.
    pub fn find(config: Option<&Path>) -> Result<Self, Error> {
        if let Some(file) = config {
            return Ok(Self {
                system: None,
                own: file.to_owned(),
            });
        }
        let name = Path::new(setup::NAME);
        let own = anycfg::user_config_path(Some(name)).map_err(|error| refused(name, &error))?;
        let system = anycfg::system_config_path(Some(name));
        Ok(Self {
            system: system.is_file().then_some(system),
            own,
        })
    }

    /// What the system's file sets, and what the written one does. A file that is not there sets nothing.
    ///
    /// # Errors
    ///
    /// [`Error`] when one is there and cannot be read.
    pub fn read(&self) -> Result<(Setup, Setup), Error> {
        let read = |file: &Path| match file.try_exists() {
            Ok(false) => Ok(Setup::default()),
            _ => Setup::read(file),
        };
        let system = self.system.as_deref().map(read).transpose()?;
        Ok((system.unwrap_or_default(), read(&self.own)?))
    }

    /// What the written file holds now, to be handed to [`VaultFiles::change`]: another word for any other content.
    ///
    /// # Errors
    ///
    /// [`Error`] when it is there and cannot be read.
    pub fn revision(&self) -> Result<String, Error> {
        Ok(revision(held(&self.own)?.as_deref()))
    }

    /// Whether the written file is TOML, and so changed in place; one that is not there is what its name says.
    ///
    /// # Errors
    ///
    /// [`Error`] when it cannot be read, or its format is none.
    pub fn is_toml(&self) -> Result<bool, Error> {
        let before = held(&self.own)?;
        Ok(format_of(&self.own, before.as_deref().unwrap_or_default())? == TOML)
    }

    /// Changes one table of the written file: adds `now` when there is no `was`, removes `was` when there is no `now`, and
    /// with both changes `was` into `now`, under its new name when that differs.
    ///
    /// # Errors
    ///
    /// [`VaultChangeError::Changed`] when the file is not what `revision` was read from; [`VaultChangeError::Taken`],
    /// [`VaultChangeError::NotThere`] and [`VaultChangeError::Systems`] for the names; [`VaultChangeError::NotToml`] for
    /// a file of another format without [`NotToml::WriteWhole`]; [`VaultChangeError::File`] for a file that does not
    /// read or cannot be written. The file is left as it was then.
    pub fn change(
        &self,
        revision_read: &str,
        was: Option<&str>,
        now: Option<(&str, &VaultTable)>,
        otherwise: NotToml,
    ) -> Result<(), VaultChangeError> {
        let before = held(&self.own)?;
        if revision(before.as_deref()) != revision_read {
            return Err(VaultChangeError::Changed(self.own.clone()));
        }
        let bytes = before.as_deref().unwrap_or_default();
        let text =
            std::str::from_utf8(bytes).map_err(|_| refused(&self.own, &"it is not UTF-8"))?;
        let format = format_of(&self.own, bytes)?;
        if format != TOML && otherwise == NotToml::Refuse {
            return Err(VaultChangeError::NotToml(self.own.clone()));
        }
        let (system, own) = self.read()?;
        let name = now.map(|(name, _)| name);
        if let Some(was) = was
            && !own.vault.contains_key(was)
        {
            return Err(match &self.system {
                Some(file) if system.vault.contains_key(was) => VaultChangeError::Systems {
                    file: file.clone(),
                    name: was.to_owned(),
                },
                _ => VaultChangeError::NotThere(was.to_owned()),
            });
        }
        if let Some(name) = name
            && was != Some(name)
            && (own.vault.contains_key(name) || system.vault.contains_key(name))
        {
            return Err(VaultChangeError::Taken(name.to_owned()));
        }

        let table = now
            .map(|(name, table)| Ok::<_, Error>((name, map_of(&self.own, table)?)))
            .transpose()?;
        let table = table.as_ref().map(|(name, table)| (*name, table));
        let after = if format == TOML {
            let kept = was.and_then(|was| own.vault.get(was));
            let kept = kept.map(|kept| map_of(&self.own, kept)).transpose()?;
            in_place(&self.own, text, was, table, kept.as_ref())?
        } else {
            whole(&self.own, &format, before.as_deref(), was, table)?
        };

        let written = self.put(revision_read, &after)?;
        let asked = self.read_back(was, now);
        if asked.is_err() {
            match &before {
                Some(_) => replace(&written, text)?,
                None => {
                    fs::remove_file(&written).map_err(|error| refused(&written, &error.kind()))?
                }
            }
        }
        Ok(asked?)
    }

    /// Puts `text` in place of the written file, which answers where that is: a link stays one.
    fn put(&self, revision_read: &str, text: &str) -> Result<PathBuf, VaultChangeError> {
        let target = fs::canonicalize(&self.own).unwrap_or_else(|_| self.own.clone());
        // Looked at once more, as late as can be.
        if revision(held(&self.own)?.as_deref()) != revision_read {
            return Err(VaultChangeError::Changed(self.own.clone()));
        }
        replace(&target, text)?;
        Ok(target)
    }

    /// The written file must say what was asked of it.
    fn read_back(&self, was: Option<&str>, now: Option<(&str, &VaultTable)>) -> Result<(), Error> {
        let read = Setup::read(&self.own)?;
        let differs = || {
            refused(
                &self.own,
                &"what was written does not read as what was asked, so it is as it was",
            )
        };
        if let Some(was) = was
            && now.is_none_or(|(name, _)| name != was)
            && read.vault.contains_key(was)
        {
            return Err(differs());
        }
        let Some((name, table)) = now else {
            return Ok(());
        };
        let found = read.vault.get(name).ok_or_else(differs)?;
        let same = found.provider == table.provider
            && found.unlock_with == table.unlock_with
            && Value::from(found.settings.clone()).same_pairs(&Value::from(table.settings.clone()));
        if same { Ok(()) } else { Err(differs()) }
    }
}

fn refused(file: &Path, why: &dyn std::fmt::Display) -> Error {
    Error {
        file: file.to_owned(),
        words: why.to_string(),
    }
}

/// The bytes of `file`, or none when it is not there.
fn held(file: &Path) -> Result<Option<Vec<u8>>, Error> {
    match fs::read(file) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(refused(file, &error.kind())),
    }
}

fn revision(held: Option<&[u8]>) -> String {
    held.map_or_else(String::new, |bytes| {
        Sha256::digest(bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    })
}

/// The format of `file` holding `bytes`, as [`Setup`] reads it: by its first line, else by its name.
fn format_of(file: &Path, bytes: &[u8]) -> Result<String, Error> {
    let name = file.to_string_lossy();
    let formats = setup::formats().map_err(|error| refused(file, &error))?;
    let found = formats
        .detect(bytes, Options::new().name(&name))
        .map_err(|error| refused(file, &error))?;
    Ok(found.format.to_owned())
}

/// `table` as the map its file holds.
fn map_of(file: &Path, table: &VaultTable) -> Result<Map, Error> {
    let value = table.to_value().map_err(|error| refused(file, &error))?;
    let map: Option<&Map> = value.try_as_ref();
    map.cloned()
        .ok_or_else(|| refused(file, &"the vault is not a table"))
}

/// The text of a TOML file after the change.
fn in_place(
    file: &Path,
    text: &str,
    was: Option<&str>,
    now: Option<(&str, &Map)>,
    kept: Option<&Map>,
) -> Result<String, Error> {
    let (mark, body) = text
        .strip_prefix('\u{feff}')
        .map_or(("", text), |body| ("\u{feff}", body));
    let mut document: DocumentMut = body.parse().map_err(|error| not_toml(file, body, &error))?;
    match now {
        Some((name, table)) => set(&mut document, was, name, table, kept),
        None => match was {
            Some(was) => remove(&mut document, was),
            None => Ok(()),
        },
    }
    .map_err(|why| refused(file, &why))?;
    let mut after = document.to_string();
    // A file with a system's line ends keeps them.
    if body.contains("\r\n") {
        after = after.replace("\r\n", "\n").replace('\n', "\r\n");
    }
    after.insert_str(0, mark);
    Ok(after)
}

/// The text of a file of another format after the change, written again from what it holds.
fn whole(
    file: &Path,
    format: &str,
    before: Option<&[u8]>,
    was: Option<&str>,
    now: Option<(&str, &Map)>,
) -> Result<String, Error> {
    let formats = setup::formats().map_err(|error| refused(file, &error))?;
    let name = file.to_string_lossy();
    let mut document = match before {
        Some(bytes) => formats
            .from_slice(bytes, Options::new().name(&name))
            .map_err(|error| refused(file, &error))?,
        None => Value::from(Map::new()),
    };
    let not = || refused(file, &NOT_TABLES);
    let root: &mut Map = document.try_as_mut().ok_or_else(not)?;
    let mut vaults = match root.get(HEAD) {
        Some(value) => {
            let map: Option<&Map> = value.try_as_ref();
            map.cloned().ok_or_else(not)?
        }
        None => Map::new(),
    };
    if let Some(was) = was {
        vaults.remove(was);
    }
    if let Some((name, table)) = now {
        vaults.set(name, Value::from(table.clone()));
    }
    root.set(HEAD, Value::from(vaults));
    let extension = file.extension().unwrap_or_default().to_string_lossy();
    // A file whose name says no format says it on its first line.
    let bytes = if extension.eq_ignore_ascii_case("cfg") {
        formats.to_auto_vec(&document, format, "cfg")
    } else {
        formats.to_vec(&document, format)
    };
    let bytes = bytes.map_err(|error| refused(file, &error))?;
    String::from_utf8(bytes).map_err(|_| refused(file, &"it is not UTF-8"))
}

/// Why `body` is not TOML, by its line alone: the parser's words may show what the line holds.
fn not_toml(file: &Path, body: &str, error: &toml_edit::TomlError) -> Error {
    let at = error.span().map_or(0, |span| span.start.min(body.len()));
    let line = body.as_bytes()[..at]
        .iter()
        .filter(|b| **b == b'\n')
        .count()
        + 1;
    refused(file, &format!("line {line} does not read as TOML"))
}

fn replace(file: &Path, text: &str) -> Result<(), Error> {
    guacara::replace_file(file, text).map_err(|error| refused(file, &error))
}

/// The keys of `table` as TOML writes them, in the order it holds them.
fn entries(table: &Map) -> Result<Vec<(String, toml_edit::Value)>, &'static str> {
    const UNWRITTEN: &str = "a setting of the vault has no form in TOML";
    let value = Value::from(table.clone());
    let text = toml::to_string(&value, Presentation::new()).map_err(|_| UNWRITTEN)?;
    let document: DocumentMut = text.parse().map_err(|_| UNWRITTEN)?;
    let mut entries = Vec::new();
    for (key, item) in document.iter() {
        let mut value = item.clone().into_value().map_err(|_| UNWRITTEN)?;
        value.decor_mut().clear();
        entries.push((key.to_owned(), value));
    }
    Ok(entries)
}

/// Makes `table` hold what `now` says, leaving a line whose value does not change from `was` as it is.
fn fill(table: &mut dyn TableLike, now: &Map, was: Option<&Map>) -> Result<(), &'static str> {
    let entries = entries(now)?;
    let gone: Vec<String> = table
        .iter()
        .map(|(key, _)| key.to_owned())
        .filter(|key| entries.iter().all(|(kept, _)| kept != key))
        .collect();
    for key in gone {
        table.remove(&key);
    }
    for (key, mut value) in entries {
        let same = was.is_some_and(|was| {
            matches!((was.get(&key), now.get(&key)), (Some(old), Some(new)) if old.same_pairs(new))
        });
        match table.get_mut(&key) {
            Some(_) if same => {}
            Some(item) => {
                // The comment after a value stays with its line.
                if let Some(old) = item.as_value() {
                    *value.decor_mut() = old.decor().clone();
                }
                *item = Item::Value(value);
            }
            None => {
                table.insert(&key, Item::Value(value));
            }
        }
    }
    Ok(())
}

/// Makes the vault `name` hold `table`: a new one without `was`, else the one named `was`, which keeps its place and its
/// comments under `name`.
fn set(
    document: &mut DocumentMut,
    was: Option<&str>,
    name: &str,
    table: &Map,
    kept: Option<&Map>,
) -> Result<(), &'static str> {
    if !document.contains_key(HEAD) {
        let mut head = Table::new();
        head.set_implicit(true);
        document.insert(HEAD, Item::Table(head));
    }
    let last = last_position(document.as_table());
    if let Some(was) = was {
        let head = document[HEAD].as_table_like_mut().ok_or(NOT_TABLES)?;
        if name != was {
            let item = head.remove(was).ok_or(NOT_TABLES)?;
            head.insert(name, item);
        }
        let item = head.get_mut(name).ok_or(NOT_TABLES)?;
        return fill(item.as_table_like_mut().ok_or(NOT_TABLES)?, table, kept);
    }
    if let Some(head) = document[HEAD].as_inline_table_mut() {
        let mut made = toml_edit::InlineTable::new();
        fill(&mut made, table, None)?;
        head.insert(name, made.into());
        return Ok(());
    }
    let mut made = Table::new();
    fill(&mut made, table, None)?;
    // After every table there is, so that it lands between no two of the person's.
    made.set_position(Some(last.map_or(0, |last| last + 1)));
    // And after what is written at the end of the file, which is about what is there.
    let mut above = document.trailing().as_str().unwrap_or_default().to_owned();
    if !above.trim().is_empty() {
        if !above.ends_with('\n') {
            above.push('\n');
        }
        above.push('\n');
        made.decor_mut().set_prefix(above);
        document.set_trailing("");
    }
    let head = document[HEAD].as_table_mut().ok_or(NOT_TABLES)?;
    head.insert(name, Item::Table(made));
    Ok(())
}

/// Takes the vault `name` out. The comments above its table stay, above what follows it.
fn remove(document: &mut DocumentMut, name: &str) -> Result<(), &'static str> {
    let head = document
        .get_mut(HEAD)
        .and_then(Item::as_table_like_mut)
        .ok_or(NOT_TABLES)?;
    let gone = head.remove(name).ok_or(NOT_TABLES)?;
    keep_above(document, &gone);
    Ok(())
}

fn last_position(table: &Table) -> Option<isize> {
    table
        .iter()
        .filter_map(|(_, item)| item.as_table())
        .flat_map(|table| [table.position(), last_position(table)])
        .flatten()
        .max()
}

/// The comments above a table that is removed go on above what follows it: they may be about more than the table.
fn keep_above(document: &mut DocumentMut, gone: &Item) {
    let Some(table) = gone.as_table() else {
        return;
    };
    let above = table.decor().prefix().and_then(|prefix| prefix.as_str());
    let Some(above) = above.filter(|above| above.contains('#')) else {
        return;
    };
    let Some(at) = table.position() else {
        return;
    };
    match next_after(document.as_table_mut(), at) {
        Some(position) => prefix_at(document.as_table_mut(), position, above),
        None => {
            let trailing = document.trailing().as_str().unwrap_or_default();
            let trailing = format!("{above}{trailing}");
            document.set_trailing(trailing);
        }
    }
}

/// The first place of a table after `at`.
fn next_after(table: &Table, at: isize) -> Option<isize> {
    table
        .iter()
        .filter_map(|(_, item)| item.as_table())
        .flat_map(|table| {
            let own = table.position().filter(|position| *position > at);
            own.into_iter().chain(next_after(table, at))
        })
        .min()
}

/// Writes `above` before the header of the table at `position`.
fn prefix_at(table: &mut Table, position: isize, above: &str) {
    for (_, item) in table.iter_mut() {
        let Some(table) = item.as_table_mut() else {
            continue;
        };
        if table.position() == Some(position) {
            let prefix = table.decor().prefix().and_then(|prefix| prefix.as_str());
            let joined = format!("{above}{}", prefix.unwrap_or("\n"));
            table.decor_mut().set_prefix(joined);
            return;
        }
        prefix_at(table, position, above);
    }
}
