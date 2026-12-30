use alloc::boxed::Box;
use std::fs::{self, OpenOptions};
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};

use zeroize::Zeroizing;

use super::{Access, Storage, check_name, check_section};
use crate::file;

/// A [`Storage`] in files (feature `folder`): the record `section/name` is the file `name` in the
/// directory `section` of the folder, and processes may share it.
///
/// - A record is written whole to a temporary file beside its own, synced, and given its name:
///   a crash or a concurrent writer leaves no part of one.
/// - [`Access::OwnerOnly`] is mode `0600` on Unix, and [`owner_only`](Folder::owner_only) makes every
///   record so and checks it. On Windows a file inherits its directory's access control list,
///   whichever the access.
/// - Nothing is created until a record is written or a lock taken; the directories are then.
/// - [`lock`](Storage::lock) locks an empty file of that name, which stays, opening it for reading
///   if writing is denied. It returns `None` where the file system has no locks. On such a file
///   system, two programs that change the same file at once may lose one change.
/// - On Unix, where hard links are refused (an Android app's own files, a FAT volume), a
///   [`create`](Storage::create) holds back other creates by a lock on the directory. A
///   [`replace`](Storage::replace) of the same name at that instant can be written over there.
/// - Names of its own temporary files (`<name>.<number>.<number>.<number>.tmp`), which a crash can
///   leave behind, are refused as records and not listed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder {
    directory: PathBuf,
    owner_only: bool,
}

impl Folder {
    /// The storage in `directory`, which need not exist.
    pub fn at(directory: impl Into<PathBuf>) -> Self {
        Self {
            directory: directory.into(),
            owner_only: false,
        }
    }

    /// This storage holding secrets alone: every record is written [`Access::OwnerOnly`], and on
    /// Unix a [`read`](Storage::read) refuses a file that group or others have any access to, with
    /// [`PermissionDenied`](io::ErrorKind::PermissionDenied), as OpenSSH refuses such a key: one they
    /// can write is theirs to replace. For a key file that somebody else may have put there.
    #[must_use]
    pub fn owner_only(mut self) -> Self {
        self.owner_only = true;
        self
    }

    /// What a record is written with when `access` is asked for.
    fn access(&self, access: Access) -> Access {
        if self.owner_only {
            Access::OwnerOnly
        } else {
            access
        }
    }

    /// The folder `path` is in and the file's name in it, for a program whose user names a key
    /// file.
    ///
    /// ```
    /// use coqui_peer::storage::Folder;
    ///
    /// let (folder, name) = Folder::of_file("/etc/app/identity.pem")?;
    /// assert_eq!((folder, &*name), (Folder::at("/etc/app"), "identity.pem"));
    /// # Ok::<(), std::io::Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`InvalidInput`](io::ErrorKind::InvalidInput) when `path` names no file, or one whose name
    /// is not a record's ([`check_name`]) or not UTF-8.
    pub fn of_file(path: impl AsRef<Path>) -> io::Result<(Self, String)> {
        let path = path.as_ref();
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "not a file's path"))?;
        check(name)?;
        let directory = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        Ok((Self::at(directory), name.to_owned()))
    }

    /// The file of the record `name`.
    fn path(&self, name: &str) -> io::Result<PathBuf> {
        check(name)?;
        // Part by part, so that the path has the platform's separators alone.
        Ok(name
            .split('/')
            .fold(self.directory.clone(), |path, part| path.join(part)))
    }
}

fn check(name: &str) -> io::Result<()> {
    check_name(name)?;
    if is_temporary(name) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the name of a temporary file",
        ));
    }
    Ok(())
}

/// Whether `name` is one [`file::temporary_path`] gives.
fn is_temporary(name: &str) -> bool {
    let mut parts = name.rsplit('.');
    parts.next() == Some("tmp")
        && (0..3).all(|_| {
            parts
                .next()
                .is_some_and(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
        })
        && parts.next().is_some()
}

/// `None` for an operation that found no file.
fn found<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// An error when `path` is a directory: renaming one away would succeed, and Windows refuses to
/// open one with the error it gives for a file that is only busy.
fn not_a_directory(path: &Path) -> io::Result<()> {
    if path.is_dir() {
        return Err(io::Error::from(io::ErrorKind::IsADirectory));
    }
    Ok(())
}

/// What the file holds; with `owner_only`, unless group or others have any access to it.
fn contents(path: &Path, owner_only: bool) -> io::Result<Zeroizing<Vec<u8>>> {
    let mut file = file::retried(|| fs::File::open(path))?;
    let metadata = file.metadata()?;
    #[cfg(unix)]
    if owner_only {
        use std::os::unix::fs::PermissionsExt as _;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "the file is open to others than its owner",
            ));
        }
    }
    #[cfg(not(unix))]
    let _ = owner_only;
    let length = usize::try_from(metadata.len()).unwrap_or(0);
    // Room to spare, so that reading does not move the bytes and leave a copy that is not zeroed.
    let mut contents = Zeroizing::new(Vec::with_capacity(length.saturating_add(64)));
    file.read_to_end(&mut contents)?;
    Ok(contents)
}

impl Storage for Folder {
    fn read(&self, name: &str) -> io::Result<Option<Zeroizing<Vec<u8>>>> {
        let path = self.path(name)?;
        not_a_directory(&path)?;
        found(contents(&path, self.owner_only))
    }

    fn create(&self, name: &str, contents: &[u8], access: Access) -> io::Result<bool> {
        let path = self.path(name)?;
        // First, because a file where the directory belongs is `AlreadyExists` too, and is not a
        // record that is there.
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        match file::write_new(&path, contents, self.access(access)) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
            Err(error) => Err(error),
        }
    }

    fn replace(&self, name: &str, contents: &[u8], access: Access) -> io::Result<()> {
        file::replace(&self.path(name)?, contents, self.access(access))
    }

    fn take(&self, name: &str) -> io::Result<Option<Zeroizing<Vec<u8>>>> {
        let path = self.path(name)?;
        not_a_directory(&path)?;
        let claimed = file::temporary_path(&path);
        // Renaming is the claim: only one taker can move the file away.
        if found(file::retried(|| fs::rename(&path, &claimed)))?.is_none() {
            return Ok(None);
        }
        let read = contents(&claimed, false);
        // Removing the claimed file decides the claim. A rename is not enough: on Windows a taker
        // that opened the file before another moved it can still move it again, but a file is
        // removed only once.
        if found(file::retried(|| fs::remove_file(&claimed)))?.is_none() {
            return Ok(None);
        }
        read.map(Some)
    }

    fn list(&self, section: &str) -> io::Result<Vec<String>> {
        check_section(section)?;
        let Some(entries) = found(fs::read_dir(self.directory.join(section)))? else {
            return Ok(Vec::new());
        };
        let mut names = Vec::new();
        for entry in entries {
            // A name that is not UTF-8 is no record's.
            if let Ok(name) = entry?.file_name().into_string()
                && check(&name).is_ok()
            {
                names.push(name);
            }
        }
        Ok(names)
    }

    fn lock(&self, name: &str) -> io::Result<Option<Box<dyn Send>>> {
        let path = self.path(name)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut options = OpenOptions::new();
        options.write(true).create(true).truncate(false);
        let file = file::retried(|| match options.open(&path) {
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                fs::File::open(&path).map_err(|_| error)
            }
            result => result,
        })?;
        match file::lock(&file) {
            Ok(()) => Ok(Some(Box::new(file))),
            Err(error) if file::no_locks(&error) => Ok(None),
            Err(error) => Err(error),
        }
    }
}
