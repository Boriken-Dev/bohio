//! Changing one `[vault.NAME]` of `bohio-app.cfg` in place. The person writes the file too: comments, order and every
//! other table stay. A file of another format has no layout to edit, so it is written whole, and only when asked.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use anycfg::{Document, FileUpdate, Options};
use guatiao::{Map, ToValue, TryAsMut, TryAsRef, Value};
use guatiao_serde::{Presentation, Serializable};
use sha2::{Digest, Sha256};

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

impl From<anycfg::Error> for VaultChangeError {
    fn from(error: anycfg::Error) -> Self {
        Self::File(match error {
            anycfg::Error::File { path, cause } => refused(&path, &cause),
            anycfg::Error::Locked { path } => refused(&path, &"another program is changing it"),
            other => refused(Path::new(setup::NAME), &other),
        })
    }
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
        Ok((self.system_setup()?, read_if_there(&self.own)?))
    }

    /// What the written file holds now, to be handed to [`VaultFiles::change`]: another word for any other content, and an
    /// empty one while it holds nothing.
    ///
    /// # Errors
    ///
    /// [`Error`] when it is there and cannot be read.
    pub fn revision(&self) -> Result<String, Error> {
        Ok(revision(&held(&self.own)?))
    }

    /// Whether the written file is TOML, and so changed in place; one that is not there is what its name says.
    ///
    /// # Errors
    ///
    /// [`Error`] when it cannot be read, or its format is none.
    pub fn is_toml(&self) -> Result<bool, Error> {
        let before = held(&self.own)?;
        Ok(format_of(&self.own, &before)? == TOML)
    }

    /// Changes one table of the written file: adds `now` when there is no `was`, removes `was` when there is no `now`, and
    /// with both changes `was` into `now`, under its new name when that differs. A program that changes the file by the same
    /// lock (`.NAME.lock` beside it) waits meanwhile.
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
        let system = self.system_setup()?;
        FileUpdate::new(&self.own).private().run(|bytes| {
            if revision(bytes) != revision_read {
                return Err(VaultChangeError::Changed(self.own.clone()));
            }
            let format = format_of(&self.own, bytes)?;
            if format != TOML && otherwise == NotToml::Refuse {
                return Err(VaultChangeError::NotToml(self.own.clone()));
            }
            let text =
                std::str::from_utf8(bytes).map_err(|_| refused(&self.own, &"it is not UTF-8"))?;
            let own = Setup::from_bytes(&self.own, bytes)?;
            self.check_names(&system, &own, was, now.map(|(name, _)| name))?;
            let table = now
                .map(|(name, table)| Ok::<_, Error>((name, map_of(&self.own, table)?)))
                .transpose()?;
            let table = table.as_ref().map(|(name, table)| (*name, table));
            let after = if format == TOML {
                in_place(&self.own, text, was, table)?.into_bytes()
            } else {
                whole(&self.own, &format, bytes, was, table)?
            };
            self.check_says(&after, was, now)?;
            *bytes = after;
            Ok(())
        })
    }

    fn system_setup(&self) -> Result<Setup, Error> {
        let read = self.system.as_deref().map(read_if_there).transpose()?;
        Ok(read.unwrap_or_default())
    }

    /// The vault to change must be one of the written file, and a new name nobody's.
    fn check_names(
        &self,
        system: &Setup,
        own: &Setup,
        was: Option<&str>,
        name: Option<&str>,
    ) -> Result<(), VaultChangeError> {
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
        match name {
            Some(name)
                if was != Some(name)
                    && (own.vault.contains_key(name) || system.vault.contains_key(name)) =>
            {
                Err(VaultChangeError::Taken(name.to_owned()))
            }
            _ => Ok(()),
        }
    }

    /// What is to be written must say what was asked of it.
    fn check_says(
        &self,
        after: &[u8],
        was: Option<&str>,
        now: Option<(&str, &VaultTable)>,
    ) -> Result<(), Error> {
        let read = Setup::from_bytes(&self.own, after)?;
        let differs = || {
            refused(
                &self.own,
                &"what was to be written does not read as what was asked, so it is as it was",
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

/// What `file` sets: nothing when it is not there.
fn read_if_there(file: &Path) -> Result<Setup, Error> {
    match file.try_exists() {
        Ok(false) => Ok(Setup::default()),
        _ => Setup::read(file),
    }
}

/// The bytes of `file`, none when it is not there.
fn held(file: &Path) -> Result<Vec<u8>, Error> {
    match fs::read(file) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        read => read.map_err(|error| refused(file, &error.kind())),
    }
}

fn revision(held: &[u8]) -> String {
    if held.is_empty() {
        return String::new();
    }
    let hash = Sha256::digest(held);
    hash.iter().map(|byte| format!("{byte:02x}")).collect()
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
) -> Result<String, Error> {
    // By its line alone: the parser's words may show what the line holds.
    let mut document = Document::parse(text).map_err(|error| match error {
        anycfg::Error::Parse {
            line: Some(line), ..
        } => refused(file, &format!("line {line} does not read as TOML")),
        _ => refused(file, &"it does not read as TOML"),
    })?;
    let mut edit = || {
        match (was, now) {
            (Some(was), Some((name, _))) => drop(document.rename(&[HEAD, was], name)?),
            (Some(was), None) => drop(document.remove(&[HEAD, was])?),
            (None, _) => {}
        }
        if let Some((name, table)) = now {
            let table = Value::from(table.clone());
            document.set(
                &[HEAD, name],
                &Serializable::new(&table, Presentation::new()),
            )?;
        }
        document.to_text()
    };
    edit().map_err(|error| match error {
        anycfg::Error::NotATable { .. } => refused(file, &NOT_TABLES),
        other => refused(file, &other),
    })
}

/// The text of a file of another format after the change, written again from what it holds.
fn whole(
    file: &Path,
    format: &str,
    before: &[u8],
    was: Option<&str>,
    now: Option<(&str, &Map)>,
) -> Result<Vec<u8>, Error> {
    let formats = setup::formats().map_err(|error| refused(file, &error))?;
    let name = file.to_string_lossy();
    let mut document = if before.is_empty() {
        Value::from(Map::new())
    } else {
        formats
            .from_slice(before, Options::new().name(&name))
            .map_err(|error| refused(file, &error))?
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
    bytes.map_err(|error| refused(file, &error))
}
