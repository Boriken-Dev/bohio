//! Where the files are: the app's own, so that both see one collection.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::{fs, io};

use bohio_app::model::Settings;
use bohio_app_collection::{Setup, SetupError};

// What the app's runners are built with, which its folder is named after.
const COMPANY: &str = "Boriken Dev";
const PRODUCT: &str = "Bohio";
const APPLICATION: &str = "dev.boriken.bohio";
pub(crate) const BINARY: &str = "bohio-app";

/// The folder with the collection and the app's key, and the files in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Places {
    /// The folder.
    pub folder: PathBuf,
    /// The `bohio-app.cfg` that was named, in place of any other.
    pub config: Option<PathBuf>,
    /// Whether `BOHIO_APP_HOME` named the folder, which then has its own `bohio-app.cfg`.
    pub home: bool,
    /// The folder of the page `web` serves: `web` beside the program, which [`Places::find`] does not know.
    pub web: Option<PathBuf>,
}

impl Places {
    /// The places for `--config` or `BOHIO_APP_CONFIG` as `config`, with the environment read through `var`.
    ///
    /// # Errors
    ///
    /// Why this system says no folder.
    pub fn find(
        config: Option<&OsStr>,
        var: impl Fn(&str) -> Option<OsString>,
    ) -> Result<Self, String> {
        let set = |name: &str| var(name).filter(|value| !value.is_empty());
        let home = set("BOHIO_APP_HOME").map(PathBuf::from);
        let config = config.filter(|file| !file.is_empty()).map(PathBuf::from);
        Ok(Self {
            home: home.is_some(),
            folder: match home {
                Some(folder) => folder,
                None => usual(cfg!(windows), set, |folder| folder.is_dir())?,
            },
            config,
            web: None,
        })
    }

    /// The file the collection is in when no `bohio-app.cfg` names another place.
    #[must_use]
    pub fn collection_file(&self) -> PathBuf {
        self.folder.join("collection.sqlite3")
    }

    fn home_config(&self) -> PathBuf {
        self.folder.join("bohio-app.cfg")
    }

    /// What `bohio-app.cfg` sets, with nothing written.
    pub(crate) fn setup(&self) -> Result<Setup, SetupError> {
        match &self.config {
            Some(file) => Setup::read(file),
            None if !self.home => Setup::find(),
            None => {
                let own = self.home_config();
                if own.exists() {
                    Setup::read(&own)
                } else {
                    Ok(Setup::default())
                }
            }
        }
    }

    /// What a core is built from: the settings the app gives its own.
    #[must_use]
    pub fn settings(&self) -> Settings {
        let config = self
            .config
            .clone()
            .or_else(|| self.home.then(|| self.home_config()));
        Settings::new(self.folder.join("client.key"))
            .collection(self.collection_file(), config)
            .vaults()
    }

    /// Makes the folder, and in a folder of `BOHIO_APP_HOME` the `bohio-app.cfg` the app makes there.
    ///
    /// # Errors
    ///
    /// Why it cannot be made.
    pub fn prepare(&self) -> io::Result<()> {
        fs::create_dir_all(&self.folder)?;
        if self.home && self.config.is_none() {
            let file = self.home_config();
            if !file.exists() {
                fs::write(file, "# collection = 'collection.sqlite3'\n")?;
            }
        }
        Ok(())
    }
}

/// The folder Flutter's `getApplicationSupportDirectory` gives the app.
fn usual(
    windows: bool,
    var: impl Fn(&str) -> Option<OsString>,
    is_dir: impl Fn(&Path) -> bool,
) -> Result<PathBuf, String> {
    let nowhere = |name: &str| format!("{name} is not set; BOHIO_APP_HOME names the folder");
    if windows {
        let roaming = var("APPDATA").ok_or_else(|| nowhere("APPDATA"))?;
        return Ok(PathBuf::from(roaming).join(COMPANY).join(PRODUCT));
    }
    let data = match var("XDG_DATA_HOME") {
        Some(data) => PathBuf::from(data),
        None => PathBuf::from(var("HOME").ok_or_else(|| nowhere("HOME"))?).join(".local/share"),
    };
    let named = data.join(APPLICATION);
    // An earlier build's folder is named after the program, and is kept while it is the only one.
    let before = data.join(BINARY);
    if !is_dir(&named) && is_dir(&before) {
        Ok(before)
    } else {
        Ok(named)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env<'a>(set: &'a [(&str, &str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
        move |name| {
            set.iter()
                .find(|(each, _)| *each == name)
                .map(|(_, value)| OsString::from(value))
        }
    }

    #[test]
    fn the_names_are_the_ones_the_app_is_built_with() {
        let app = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ui");
        let read = |file: &str| fs::read_to_string(app.join(file)).expect(file);
        let windows = read("windows/runner/Runner.rc");
        assert!(windows.contains(&format!("\"CompanyName\", \"{COMPANY}\"")));
        assert!(windows.contains(&format!("\"ProductName\", \"{PRODUCT}\"")));
        let linux = read("linux/CMakeLists.txt");
        assert!(linux.contains(&format!("set(APPLICATION_ID \"{APPLICATION}\")")));
        assert!(linux.contains(&format!("set(BINARY_NAME \"{BINARY}\")")));
    }

    #[test]
    fn the_folder_is_the_apps_on_windows() {
        let folder = usual(true, env(&[("APPDATA", "roaming")]), |_| false);
        let expected = Path::new("roaming").join("Boriken Dev").join("Bohio");
        assert_eq!(folder, Ok(expected));
        assert!(usual(true, env(&[]), |_| false).is_err());
    }

    #[test]
    fn the_folder_is_the_apps_on_linux() {
        let share = Path::new("/home/ana").join(".local/share");
        let home = [("HOME", "/home/ana")];
        assert_eq!(
            usual(false, env(&home), |_| false),
            Ok(share.join(APPLICATION))
        );
        let data = [("HOME", "/home/ana"), ("XDG_DATA_HOME", "/data")];
        assert_eq!(
            usual(false, env(&data), |_| false),
            Ok(Path::new("/data").join(APPLICATION))
        );
        let old = share.join(BINARY);
        assert_eq!(
            usual(false, env(&home), |each| each == old),
            Ok(old.clone())
        );
        assert_eq!(
            usual(false, env(&home), |_| true),
            Ok(share.join(APPLICATION))
        );
    }

    #[test]
    fn the_home_variable_names_the_folder_and_a_named_config_is_the_only_one() {
        let places = Places::find(None, env(&[("BOHIO_APP_HOME", "here")])).expect("found");
        assert!(places.home);
        assert_eq!(places.folder, Path::new("here"));
        assert_eq!(
            places.settings().config,
            Some(Path::new("here").join("bohio-app.cfg"))
        );
        let named = Places::find(
            Some(OsStr::new("my.cfg")),
            env(&[("BOHIO_APP_HOME", "here")]),
        )
        .expect("found");
        assert_eq!(named.settings().config, Some(PathBuf::from("my.cfg")));
    }
}
