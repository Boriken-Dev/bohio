//! The configuration file, found by the platform's convention or named by the caller. Its first line may name its format
//! (`#!json`); without one it is TOML.

use core::time::Duration;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::thread;
use std::time::Instant;

use anycfg::Formats;
use guacara_api::guatiao::schema::validate_map;
use guacara_api::guatiao::{FromValue, Schema, ToValue, Value};
use guatiao_serde::Presentation;

use crate::error::Error;
use crate::settings::Settings;

/// The file's name, below a folder of its own in the platform's configuration directory.
pub const FILE_NAME: &str = "guacara.cfg";
const FOLDER: &str = "guacara";
const TOML: &str = "toml";

fn formats() -> &'static Formats<Value> {
    static FORMATS: OnceLock<Formats<Value>> = OnceLock::new();
    FORMATS.get_or_init(|| {
        let mut formats = Formats::new();
        let registered = guatiao_serde::anycfg::register(&mut formats, Presentation::new());
        assert!(registered.is_ok(), "the configuration formats register");
        formats
    })
}

/// The format of configuration text and the first line that names it, if one does: `name` says the format by an extension
/// such as `.json`, and for any other the first line.
fn detect<'a>(bytes: &'a [u8], name: &str) -> Result<(&'static str, Option<&'a str>), Error> {
    let options = anycfg::Options::new().name(name).default_format(TOML);
    let found = formats()
        .detect(bytes, options)
        .map_err(|error| config(error.to_string()))?;
    // YAML, in a build that reads it, is written as JSON, which it includes.
    let format = if found.format == TOML { TOML } else { "json" };
    let line = (found.lines_removed == 1)
        .then(|| core::str::from_utf8(bytes).ok()?.lines().next())
        .flatten();
    Ok((format, line.map(|line| line.trim_start_matches('\u{feff}'))))
}

/// Whether configuration text is TOML, which can be edited a line at a time. `name` is the file's.
///
/// # Errors
///
/// [`Error::Config`] when its first line or the extension names no format that is read.
pub fn is_toml(bytes: &[u8], name: &str) -> Result<bool, Error> {
    Ok(detect(bytes, name)?.0 == TOML)
}

fn config(why: impl Into<String>) -> Error {
    Error::Config { why: why.into() }
}

/// What `step` answers, tried again for a second while Windows refuses it: so it does at the moment the file is replaced, and
/// while a program such as a scanner has it open.
fn unless_held<T>(mut step: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let began = Instant::now();
    loop {
        match step() {
            Err(error)
                if cfg!(windows)
                    // ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION
                    && matches!(error.raw_os_error(), Some(5 | 32))
                    && began.elapsed() < Duration::from_secs(1) =>
            {
                thread::sleep(Duration::from_millis(5));
            }
            done => return done,
        }
    }
}

impl Settings {
    /// Where the person's configuration file is by default: `%APPDATA%\guacara\guacara.cfg` on Windows,
    /// `$XDG_CONFIG_HOME/guacara/guacara.cfg` (else `~/.config/guacara/guacara.cfg`) elsewhere.
    ///
    /// # Errors
    ///
    /// [`Error::Config`] when no home directory can be found.
    pub fn default_path() -> Result<PathBuf, Error> {
        anycfg::user_config_path(Some(&Path::new(FOLDER).join(FILE_NAME)))
            .map_err(|_| config("no configuration directory found: name the file"))
    }

    /// Reads a configuration file: a `.cfg` in the format its first line names (`#!json`, `#!toml`), TOML without one; a
    /// `.toml` or `.json` in that format.
    /// The values are checked against [`Settings`]'s schema, and an unknown key is refused. A relative path in
    /// `libraries`, `cache.file.path`, `serve.identity`, `serve.certificate`, `serve.certificate_key` or
    /// `serve.door` is made relative to the file's directory.
    ///
    /// # Errors
    ///
    /// [`Error::Config`] with the path and what was wrong, never a line's content.
    pub fn from_file(path: &Path) -> Result<Self, Error> {
        let shown = path.display();
        let bytes = unless_held(|| std::fs::read(path))
            .map_err(|error| config(format!("{shown}: {}", error.kind())))?;
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(FILE_NAME);
        let mut settings = Self::from_slice(&bytes, name).map_err(|error| match error {
            Error::Config { why } => config(format!("{shown}: {why}")),
            other => other,
        })?;
        if let Some(dir) = path.parent() {
            settings.make_absolute(dir);
        }
        Ok(settings)
    }

    /// Makes the relative paths of a file in `dir` relative to it, as [`Settings::from_file`] does.
    pub fn make_absolute(&mut self, dir: &Path) {
        let file = self.cache.file.as_mut().map(|file| &mut file.path);
        let paths = self.libraries.iter_mut().chain(file);
        let serve = [
            &mut self.serve.identity,
            &mut self.serve.certificate,
            &mut self.serve.certificate_key,
        ];
        for path in paths.chain(serve.into_iter().flatten()) {
            if path.is_relative() {
                *path = dir.join(&*path);
            }
        }
        if let Some(door) = &mut self.serve.door
            && let Some(path) = door.strip_prefix("unix:").map(Path::new)
            && !path.has_root()
        {
            *door = format!("unix:{}", dir.join(path).display());
        }
    }

    /// These settings with each path that `held`, read from a file in `dir` as it stands, writes relative and that still is the
    /// same place, so a folder that is copied or synced goes on naming its own files.
    fn relative_as(&self, held: &Self, dir: &Path) -> Self {
        let mut settings = self.clone();
        let back = |path: &mut PathBuf, was: &PathBuf| {
            if was.is_relative() && *path == dir.join(was) {
                path.clone_from(was);
            }
        };
        for library in &mut settings.libraries {
            for was in &held.libraries {
                back(library, was);
            }
        }
        if let (Some(file), Some(was)) = (&mut settings.cache.file, &held.cache.file) {
            back(&mut file.path, &was.path);
        }
        let (serve, was) = (&mut settings.serve, &held.serve);
        for (path, was) in [
            (&mut serve.identity, &was.identity),
            (&mut serve.certificate, &was.certificate),
            (&mut serve.certificate_key, &was.certificate_key),
        ] {
            if let (Some(path), Some(was)) = (path, was) {
                back(path, was);
            }
        }
        let mut resolved = held.clone();
        resolved.make_absolute(dir);
        if settings.serve.door == resolved.serve.door {
            settings.serve.door.clone_from(&held.serve.door);
        }
        settings
    }

    /// Reads configuration text held in memory; `name` is its file's, which says the format as in [`Settings::from_file`].
    ///
    /// # Errors
    ///
    /// [`Error::Config`] naming the key or the position that was refused.
    pub fn from_slice(bytes: &[u8], name: &str) -> Result<Self, Error> {
        let value = formats()
            .from_slice(
                bytes,
                anycfg::Options::new().name(name).default_format(TOML),
            )
            .map_err(|error| config(error.to_string()))?;
        let schema =
            Self::schema().map_err(|_| config("the settings schema could not be built"))?;
        if let Some(reader) = guacara_api::guatiao::schema::SchemaRef::new(&schema) {
            validate_map(reader, &value).map_err(|error| config(error.to_string()))?;
        }
        Self::from_value(&value).map_err(|error| config(error.to_string()))
    }

    /// The settings as configuration text: JSON when `name` ends in `.json`, else TOML. What
    /// [`Settings::from_slice`] reads back as the same settings.
    ///
    /// # Errors
    ///
    /// [`Error::Config`] when a value has no spelling in the format; the message quotes no value.
    pub fn to_text(&self, name: &str) -> Result<String, Error> {
        self.to_text_like(&[], name)
    }

    /// [`Settings::to_text`] in the format of `held`, what the file `name` holds now, below the first line that names it.
    fn to_text_like(&self, held: &[u8], name: &str) -> Result<String, Error> {
        let (format, line) = detect(held, name)?;
        let value = self
            .to_value()
            .map_err(|_| config("the settings could not be written out"))?;
        let how = Presentation::new();
        let mut text = if format == TOML {
            guatiao_serde::text::toml::to_string(&value, how)
        } else {
            guatiao_serde::text::json::to_string_pretty(&value, how)
        }
        .map_err(|error| config(format!("the settings could not be written out: {error}")))?;
        if let Some(line) = line {
            text.insert_str(0, &format!("{line}\n"));
        }
        if !text.ends_with('\n') {
            text.push('\n');
        }
        Ok(text)
    }

    /// Writes the settings to `path` in the format of the file there, else the one its name says (see
    /// [`Settings::to_text`]), replacing the file whole: the text is written beside it and renamed into place, so a reader sees the old file or the new one.
    /// The folder is made when it is not there. A path the file there writes relative stays so while it is the same place.
    ///
    /// # Errors
    ///
    /// [`Error::Config`] with the path and what failed; what was there stays.
    pub fn write_file(&self, path: &Path) -> Result<(), Error> {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(FILE_NAME);
        let held = match unless_held(|| std::fs::read(path)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            held => {
                held.map_err(|error| config(format!("{}: {}", path.display(), error.kind())))?
            }
        };
        let text = match (Self::from_slice(&held, name), path.parent()) {
            (Ok(was), Some(dir)) => self.relative_as(&was, dir).to_text_like(&held, name),
            _ => self.to_text_like(&held, name),
        }?;
        replace_file(path, &text)
    }
}

/// Replaces the file at `path` with `text` whole: written beside it with the permissions it has, and renamed into place.
///
/// # Errors
///
/// [`Error::Config`] with the path and what failed; what was there stays.
pub fn replace_file(path: &Path, text: &str) -> Result<(), Error> {
    let shown = path.display();
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(FILE_NAME);
    if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)
            .map_err(|error| config(format!("{}: {}", dir.display(), error.kind())))?;
    }
    let beside = path.with_file_name(format!(".{name}.new"));
    let write = || {
        let mut file = std::fs::File::create(&beside)?;
        if let Ok(held) = std::fs::metadata(path) {
            file.set_permissions(held.permissions())?;
        }
        std::io::Write::write_all(&mut file, text.as_bytes())
    };
    write().map_err(|error| config(format!("{}: {}", beside.display(), error.kind())))?;
    unless_held(|| std::fs::rename(&beside, path)).map_err(|error| {
        let _ = std::fs::remove_file(&beside);
        config(format!("{shown}: {}", error.kind()))
    })
}
