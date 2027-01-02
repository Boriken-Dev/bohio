//! `bohio-app.cfg`: what is set beside the collection, because it says where that is.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use anycfg::{Formats, Options};
use coqui_db::Location;
use guatiao::{FromValue, Map, Schema, ToValue, Value};
use guatiao_serde::Presentation;

/// The file, beneath the system's and the user's folder for settings.
pub(crate) const NAME: &str = "bohio-app/bohio-app.cfg";

/// What `bohio-app.cfg` sets. It is TOML, or what its first line names: `#!json`, `#!yaml`.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Default)]
#[map(deny_unknown_fields)]
#[non_exhaustive]
pub struct Setup {
    /// Where the collection is: a file, or a location such as `postgres://…`. A relative file is beside `bohio-app.cfg`.
    pub collection: Option<String>,
    /// `[vault.NAME]`: the vaults a password is read from and kept in, by the name a reference (`secret:NAME/ITEM#FIELD`) says.
    #[map(default)]
    pub vault: BTreeMap<String, VaultTable>,
    /// Whether this computer's own store is a vault, `system`, without a table of its own; it is when nothing is said.
    pub system_vault: Option<bool>,
    /// Libraries, or folders of them, with providers of vaults that are not built in. A relative one is beside `bohio-app.cfg`.
    #[map(default)]
    pub vault_libraries: Vec<PathBuf>,
    /// The key that begins an escape in a session of the command line, `ctrl-X` or `none`.
    pub escape: Option<String>,
}

/// One `[vault.NAME]`.
#[derive(ToValue, FromValue, Schema, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct VaultTable {
    /// What reaches it: `file`, `system`, `bitwarden` or `remote`, or a provider of `vault_libraries`.
    pub provider: String,
    /// The secret of another vault that opens this one, as `secret:NAME/ITEM#FIELD`.
    pub unlock_with: Option<String>,
    /// The provider's own settings.
    #[map(rest)]
    pub settings: Map,
}

impl fmt::Debug for VaultTable {
    // A secret somebody wrote among the settings is not to be printed.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VaultTable")
            .field("provider", &self.provider)
            .finish_non_exhaustive()
    }
}

/// Why `bohio-app.cfg` was not used.
#[derive(Debug, thiserror::Error)]
#[error("{}: {words}", file.display())]
pub struct Error {
    /// The file.
    pub file: PathBuf,
    /// What is wrong with it.
    pub words: String,
}

impl Setup {
    /// What the system's `bohio-app.cfg` sets, and the user's over it. Neither has to be there.
    ///
    /// # Errors
    ///
    /// [`Error`] when one is there and cannot be read.
    pub fn find() -> Result<Self, Error> {
        let files = anycfg::default_configs(NAME).map_err(|error| Error {
            file: NAME.into(),
            words: error.to_string(),
        })?;
        let mut setup = Self::default();
        for file in files.into_iter().flatten() {
            let nearer = Self::read(&file)?;
            setup.collection = nearer.collection.or(setup.collection);
            setup.escape = nearer.escape.or(setup.escape);
            setup.system_vault = nearer.system_vault.or(setup.system_vault);
            setup.vault.extend(nearer.vault);
            setup.vault_libraries.extend(nearer.vault_libraries);
        }
        Ok(setup)
    }

    /// What `file` sets.
    ///
    /// # Errors
    ///
    /// [`Error`] when it cannot be read, or sets something this version does not know.
    pub fn read(file: &Path) -> Result<Self, Error> {
        Self::of(file, |formats| formats.load(file, Options::new()))
    }

    /// What `file` would set if it held `bytes`; nothing when there are none.
    pub(crate) fn from_bytes(file: &Path, bytes: &[u8]) -> Result<Self, Error> {
        if bytes.is_empty() {
            return Ok(Self::default());
        }
        let name = file.to_string_lossy();
        Self::of(file, |formats| {
            formats.from_slice(bytes, Options::new().name(&name))
        })
    }

    fn of(
        file: &Path,
        read: impl FnOnce(&Formats<Value>) -> Result<Value, anycfg::Error>,
    ) -> Result<Self, Error> {
        let refused = |words: String| Error {
            file: file.to_owned(),
            words,
        };
        let formats = formats().map_err(|error| refused(error.to_string()))?;
        let value = read(&formats).map_err(|error| refused(error.to_string()))?;
        let mut setup = Self::from_value(&value).map_err(|error| refused(error.to_string()))?;
        let base = file.parent().unwrap_or(Path::new(""));
        for library in &mut setup.vault_libraries {
            *library = base.join(&library);
        }
        if let Some(text) = &setup.collection {
            let location = location(text).map_err(|error| refused(error.to_string()))?;
            setup.collection = Some(location.relative_to(base).as_str().to_owned());
        }
        Ok(setup)
    }

    /// Where the collection is: what is set, else the file `usual`.
    ///
    /// # Errors
    ///
    /// When what is set is no location.
    pub fn collection(&self, usual: &Path) -> Result<Location, coqui_db::Error> {
        match &self.collection {
            Some(text) => location(text),
            None => Ok(Location::file(usual)),
        }
    }
}

/// Makes the file of `location` when it is not there, this user's alone, and the folder it is in.
pub(crate) fn make_private(location: &Location) -> io::Result<()> {
    let Some(file) = location.file_path() else {
        return Ok(());
    };
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    match options.open(file) {
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => Err(error),
        _ => Ok(()),
    }
}

pub(crate) fn formats() -> Result<Formats<Value>, anycfg::Error> {
    let mut formats = Formats::new();
    guatiao_serde::anycfg::register(&mut formats, Presentation::new())?;
    formats.register_auto(["cfg"], "toml")?;
    Ok(formats)
}

/// `text` as a location: one with a scheme as it is, else a file. A drive's letter is no scheme.
fn location(text: &str) -> Result<Location, coqui_db::Error> {
    let scheme = text.split_once(':').map_or("", |(scheme, _)| scheme);
    if scheme.len() > 1 {
        Location::parse(text)
    } else {
        Ok(Location::file(Path::new(text)))
    }
}
