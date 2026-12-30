//! Changing a file under a lock: read, edited and replaced as one step.

use core::time::Duration;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Instant;

use crate::error::Error;

/// How long [`FileUpdate::run`] waits for another program's change by default.
pub const DEFAULT_LOCK_WAIT: Duration = Duration::from_secs(10);

/// How long a step is tried again while Windows says the file is in use, as it is at the moment
/// it is replaced and while a scanner has it open.
const IN_USE_WAIT: Duration = Duration::from_secs(1);

/// The symbolic links followed from one name before they are taken for a loop.
const MAX_LINKS: usize = 40;

/// One change to a file, guarded by a lock where the file system supports one.
///
/// The lock is the operating system's, on an empty file beside the changed one
/// (`.app.cfg.lock` for `app.cfg`), which stays there. It is let go when the change is done or the
/// process ends, however it ends. It holds back only programs that take it too.
/// On file systems without lock support, updates proceed unlocked and two programs changing the
/// file at once may lose one change.
#[derive(Clone, Debug)]
pub struct FileUpdate {
    path: PathBuf,
    wait: Option<Duration>,
    private: bool,
}

impl FileUpdate {
    /// A change to the file at `path`, which need not exist.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            wait: Some(DEFAULT_LOCK_WAIT),
            private: false,
        }
    }

    /// How long to wait while another program changes the file; [`DEFAULT_LOCK_WAIT`] by default.
    #[must_use]
    pub fn wait(mut self, wait: Duration) -> Self {
        self.wait = Some(wait);
        self
    }

    /// Takes no lock: for a file system that has none, or a caller that holds one of its own.
    #[must_use]
    pub fn without_lock(mut self) -> Self {
        self.wait = None;
        self
    }

    /// Makes a file that is not there for its owner alone (mode `0600`), as one that may hold a
    /// secret should be. A file that is there keeps its permissions. On Windows a new file always
    /// takes those of its folder, and this changes nothing.
    #[must_use]
    pub fn private(mut self) -> Self {
        self.private = true;
        self
    }

    /// The path as it was given.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Gives `edit` the file's bytes, none when there is no file, and replaces the file with what
    /// it leaves there. Bytes left as they were write nothing.
    ///
    /// A reader sees the old file or the new one, never a part: the new bytes are written beside
    /// it and renamed into place. A symbolic link stays one, and what it names is replaced. The
    /// file keeps its permissions, and its owner where the system allows it. A folder that is not
    /// there is made.
    ///
    /// # Errors
    ///
    /// What `edit` returns, with the file as it was; [`Error::Locked`] when the wait is over;
    /// [`Error::File`] naming the path when reading, locking or writing fails.
    pub fn run<T, E: From<Error>>(
        &self,
        edit: impl FnOnce(&mut Vec<u8>) -> Result<T, E>,
    ) -> Result<T, E> {
        let failed = |error: io::Error| Error::File {
            path: self.path.clone(),
            cause: Box::new(Error::Io(error)),
        };
        let target = followed(&self.path).map_err(failed)?;
        // Held to the end of this function.
        let _lock = match self.wait {
            Some(wait) => self.lock(&target, wait)?,
            None => None,
        };
        let held = match unless_in_use(|| fs::read(&target)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            read => read.map_err(failed)?,
        };
        let mut bytes = held.clone();
        let answer = edit(&mut bytes)?;
        if bytes != held {
            replace(&target, &bytes, self.private).map_err(failed)?;
        }
        Ok(answer)
    }

    fn lock(&self, target: &Path, wait: Duration) -> Result<Option<File>, Error> {
        let failed = |error: io::Error| Error::File {
            path: self.path.clone(),
            cause: Box::new(Error::Io(error)),
        };
        make_folder(target).map_err(failed)?;
        let path = beside(target, "lock").map_err(failed)?;
        let file = unless_in_use(|| {
            match OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true)
                .open(&path)
            {
                Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                    File::open(&path).or(Err(error))
                }
                opened => opened,
            }
        })
        .map_err(failed)?;
        let began = Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Some(file)),
                Err(TryLockError::Error(error)) if no_locks(&error) => return Ok(None),
                Err(TryLockError::Error(error)) => return Err(failed(error)),
                Err(TryLockError::WouldBlock) if began.elapsed() < wait => {
                    thread::sleep(Duration::from_millis(10).min(wait));
                }
                Err(TryLockError::WouldBlock) => {
                    return Err(Error::Locked {
                        path: self.path.clone(),
                    });
                }
            }
        }
    }
}

fn no_locks(error: &io::Error) -> bool {
    // ENOLCK differs between Linux and the BSDs.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    if error.raw_os_error() == Some(37) {
        return true;
    }
    #[cfg(any(
        target_vendor = "apple",
        target_os = "dragonfly",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
    ))]
    if error.raw_os_error() == Some(77) {
        return true;
    }
    error.kind() == io::ErrorKind::Unsupported
}

/// The file `path` names once every symbolic link of its last part is followed.
fn followed(path: &Path) -> io::Result<PathBuf> {
    let mut at = path.to_owned();
    for _ in 0..MAX_LINKS {
        match fs::symlink_metadata(&at) {
            Ok(found) if found.is_symlink() => {
                let named = fs::read_link(&at)?;
                at = match at.parent() {
                    Some(folder) => folder.join(named),
                    None => named,
                };
            }
            Ok(_) => return Ok(at),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(at),
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::other("too many symbolic links"))
}

/// `.NAME.what` in the folder of `target`.
fn beside(target: &Path, what: &str) -> io::Result<PathBuf> {
    let name = target
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "the path names no file"))?;
    let mut hidden = std::ffi::OsString::from(".");
    hidden.push(name);
    hidden.push(".");
    hidden.push(what);
    Ok(target.with_file_name(hidden))
}

fn make_folder(target: &Path) -> io::Result<()> {
    match target.parent() {
        Some(folder) if !folder.as_os_str().is_empty() => fs::create_dir_all(folder),
        _ => Ok(()),
    }
}

fn replace(target: &Path, bytes: &[u8], private: bool) -> io::Result<()> {
    make_folder(target)?;
    let new = beside(target, &format!("{}.new", std::process::id()))?;
    let written = write_as(&new, target, bytes, private)
        .and_then(|()| unless_in_use(|| fs::rename(&new, target)));
    if written.is_err() {
        let _ = fs::remove_file(&new);
    }
    written
}

/// Writes `new` with the permissions `target` has, and never more than those while it is written.
/// Where there is no `target`, `private` keeps it to its owner.
fn write_as(new: &Path, target: &Path, bytes: &[u8], private: bool) -> io::Result<()> {
    let held = match fs::metadata(target) {
        Ok(held) => Some(held),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    // What a process of the same number left when it ended half way.
    match fs::remove_file(new) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(not(unix))]
    let _ = private;
    #[cfg(unix)]
    if held.is_some() || private {
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    }
    let mut file = options.open(new)?;
    if let Some(held) = held {
        // Only the administrator may give a file away; anyone else's stays theirs.
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let _ = std::os::unix::fs::fchown(&file, Some(held.uid()), Some(held.gid()));
        }
        file.set_permissions(held.permissions())?;
    }
    file.write_all(bytes)?;
    file.sync_all()
}

/// What `step` answers, tried again for a while when Windows refuses it because the file is in use.
fn unless_in_use<T>(mut step: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let began = Instant::now();
    loop {
        match step() {
            Err(error)
                if cfg!(windows)
                    // ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION
                    && matches!(error.raw_os_error(), Some(5 | 32))
                    && began.elapsed() < IN_USE_WAIT =>
            {
                thread::sleep(Duration::from_millis(5));
            }
            done => return done,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_unsupported_and_enolck_allow_updates_without_a_lock() {
        assert!(no_locks(&io::ErrorKind::Unsupported.into()));
        assert!(!no_locks(&io::ErrorKind::PermissionDenied.into()));
        assert_eq!(
            no_locks(&io::Error::from_raw_os_error(37)),
            cfg!(any(target_os = "linux", target_os = "android"))
        );
        assert_eq!(
            no_locks(&io::Error::from_raw_os_error(77)),
            cfg!(any(
                target_vendor = "apple",
                target_os = "dragonfly",
                target_os = "freebsd",
                target_os = "netbsd",
                target_os = "openbsd",
            ))
        );
    }
}
