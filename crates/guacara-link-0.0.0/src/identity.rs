//! This machine's identity: one key, made on first use, that every link is proven with.

use core::fmt;
use std::path::{Path, PathBuf};

use cabuya::auth::Method;
use coqui_peer::PeerId;
use coqui_peer::storage::{Folder, Storage};

use crate::Error;

/// This machine's key. Its public half is the [`PeerId`] the other end knows it by.
#[derive(Clone)]
pub struct Identity(pub(crate) cabuya::auth::Identity);

impl fmt::Debug for Identity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Identity").field(&self.peer_id()).finish()
    }
}

fn failed(error: &dyn fmt::Display) -> Error {
    Error::Identity {
        why: error.to_string(),
    }
}

impl Identity {
    /// A new one, kept nowhere.
    ///
    /// # Errors
    ///
    /// [`Error::Identity`] when the system gives no randomness.
    pub fn generate() -> Result<Self, Error> {
        cabuya::auth::Identity::generate(Method::DEFAULT)
            .map(Self)
            .map_err(|error| failed(&error))
    }

    /// Where it is kept when nothing names a file: `guacara/identity.pem` in the user's configuration directory.
    ///
    /// # Errors
    ///
    /// [`Error::Identity`] when the system names no such directory.
    pub fn default_path() -> Result<PathBuf, Error> {
        anycfg::user_config_path(Some(Path::new("guacara")))
            .map(|dir| dir.join("identity.pem"))
            .map_err(|_| failed(&"no configuration directory was found: name the file"))
    }

    /// Where a program's own is kept when nothing names a file: `guacara/programs/NAME.pem` in the user's configuration
    /// directory, by the name of the program's file. Whoever shares vaults on this computer knows the program by it.
    ///
    /// # Errors
    ///
    /// [`Error::Identity`] when the system names no such directory or not the program.
    pub fn program_path() -> Result<PathBuf, Error> {
        let program = std::env::current_exe().map_err(|error| failed(&error.kind()))?;
        let name = program
            .file_stem()
            .ok_or_else(|| failed(&"the program's file has no name: name the file"))?;
        let mut file = name.to_owned();
        file.push(".pem");
        let own = Self::default_path()?;
        Ok(own.with_file_name("programs").join(file))
    }

    /// The one `path` holds, made there when there is none. On Unix the file is its owner's alone, and so is a
    /// directory made for it; elsewhere it is as private as its directory.
    ///
    /// # Errors
    ///
    /// [`Error::Identity`] when the file cannot be read or made, or holds something else.
    pub fn open_or_create(path: &Path) -> Result<Self, Error> {
        if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
            let mut builder = std::fs::DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
            builder
                .create(dir)
                .map_err(|error| failed(&format!("{}: {}", dir.display(), error.kind())))?;
        }
        let named = |error: &dyn fmt::Display| failed(&format!("{}: {error}", path.display()));
        let (folder, name) = Folder::of_file(path).map_err(|error| named(&error))?;
        cabuya::auth::Identity::open_or_create(&folder, &name, Method::DEFAULT)
            .map(Self)
            .map_err(|error| named(&error))
    }

    /// The one `storage` holds under `name`, made there when there is none, for a program that keeps its own records.
    ///
    /// # Errors
    ///
    /// [`Error::Identity`] when the storage fails or holds something else.
    pub fn kept_in<S: Storage + ?Sized>(storage: &S, name: &str) -> Result<Self, Error> {
        cabuya::auth::Identity::open_or_create(storage, name, Method::DEFAULT)
            .map(Self)
            .map_err(|error| failed(&error))
    }

    /// What a peer knows this machine by: `sha256:` and the digest of its public key.
    #[must_use]
    pub fn peer_id(&self) -> PeerId {
        self.0.peer_id()
    }
}
