//! `bohio-app.cfg`: what is set beside the collection, because it says where that is.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use anycfg::{Formats, Options};
use coqui_db::Location;
use guatiao::{FromValue, Schema, ToValue, Value};
use guatiao_serde::Presentation;

/// The file, beneath the system's and the user's folder for settings.
const NAME: &str = "bohio-app/bohio-app.cfg";

/// What `bohio-app.cfg` sets. It is TOML, or what its first line names: `#!json`, `#!yaml`.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq, Default)]
#[map(deny_unknown_fields)]
#[non_exhaustive]
pub struct Setup {
    /// Where the collection is: a file, or a location such as `postgres://…`. A relative file is beside `bohio-app.cfg`.
    pub collection: Option<String>,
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
        }
        Ok(setup)
    }

    /// What `file` sets.
    ///
    /// # Errors
    ///
    /// [`Error`] when it cannot be read, or sets something this version does not know.
    pub fn read(file: &Path) -> Result<Self, Error> {
        let refused = |words: String| Error {
            file: file.to_owned(),
            words,
        };
        let formats = formats().map_err(|error| refused(error.to_string()))?;
        let value = formats
            .load(file, Options::new())
            .map_err(|error| refused(error.to_string()))?;
        let mut setup = Self::from_value(&value).map_err(|error| refused(error.to_string()))?;
        if let Some(text) = &setup.collection {
            let base = file.parent().unwrap_or(Path::new(""));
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

fn formats() -> Result<Formats<Value>, anycfg::Error> {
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
