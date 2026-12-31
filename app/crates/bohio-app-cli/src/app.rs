//! The app itself, which shows what a console cannot.

use std::env::{self, consts::EXE_SUFFIX};
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use crate::places::BINARY;

/// Starts the app.
pub trait Start {
    /// Starts it with `arguments`, and leaves it running.
    ///
    /// # Errors
    ///
    /// Why it was not started, for a person.
    fn start(&mut self, arguments: &[OsString]) -> Result<(), String>;
}

/// The app as it is installed: beside this program, else on the search path.
pub struct Installed {
    beside: Option<PathBuf>,
    search: Option<OsString>,
}

impl Installed {
    /// The app looked for in the folder `beside`, then in the folders of `search`, which is written as `PATH` is.
    #[must_use]
    pub fn new(beside: Option<PathBuf>, search: Option<OsString>) -> Self {
        Self { beside, search }
    }

    fn find(&self) -> Result<PathBuf, String> {
        let file = format!("{BINARY}{EXE_SUFFIX}");
        let search = self.search.iter().flat_map(env::split_paths);
        let found = self
            .beside
            .iter()
            .cloned()
            // An empty entry would be wherever this was run.
            .chain(search.filter(|folder| !folder.as_os_str().is_empty()))
            .map(|folder| folder.join(&file))
            .find(|app| app.is_file());
        found.ok_or_else(|| {
            let beside = self.beside.as_ref();
            let beside =
                beside.map(|folder| format!("beside this program in {}, or ", folder.display()));
            format!(
                "the Bohío app is not installed: there is no {file} {}on the search path (PATH)",
                beside.unwrap_or_default()
            )
        })
    }
}

impl Start for Installed {
    fn start(&mut self, arguments: &[OsString]) -> Result<(), String> {
        let app = self.find()?;
        let mut command = Command::new(&app);
        command
            .args(arguments)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // What this console does to its programs, Ctrl-C and hanging up, is not for the app.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        command
            .spawn()
            .map(drop)
            .map_err(|error| format!("{} cannot be started: {error}", app.display()))
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn the_app_is_found_beside_this_program_before_the_search_path() {
        let file = format!("{BINARY}{EXE_SUFFIX}");
        let (beside, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let search = env::join_paths([other.path()]).unwrap();
        let app = Installed::new(Some(beside.path().to_owned()), Some(search));
        let words = app.find().unwrap_err();
        assert!(
            words.contains(&beside.path().display().to_string()),
            "{words}"
        );
        assert!(words.contains("PATH"), "{words}");
        fs::write(other.path().join(&file), "").unwrap();
        assert_eq!(app.find(), Ok(other.path().join(&file)));
        fs::write(beside.path().join(&file), "").unwrap();
        assert_eq!(app.find(), Ok(beside.path().join(&file)));
    }
}
