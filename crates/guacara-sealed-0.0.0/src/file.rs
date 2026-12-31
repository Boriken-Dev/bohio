//! Where the file is. On disk: read within bounds, written whole through a temporary file and a rename, and one writer at a
//! time through a lock file beside it.
//!
//! A symbolic link at the path is followed: the file it leads to is replaced, or made when it is not there yet, and
//! the link stays.
//!
//! On Unix every file this crate makes is readable by its owner only (0600). On Windows a file takes the default
//! access list of its directory, which in a user's own profile is that user's.

use alloc::sync::Arc;
use core::fmt;
use core::time::Duration;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Instant;

use crate::crypto::{Fill, random};
use crate::error::Error;
use crate::format::MAX_FILE;

/// A place for a sealed file other than a disk, such as the storage of a browser's extension: the file's bytes, whole.
///
/// It has one writer at a time: there is no lock, and a change still finds the file as it was read or answers
/// [`Error::Changed`].
pub trait Kept: fmt::Debug + Send + Sync {
    /// The file's bytes, or none when it is not made yet.
    ///
    /// # Errors
    ///
    /// When the place cannot be read.
    fn read(&self) -> io::Result<Option<Vec<u8>>>;

    /// Puts `bytes` in the place of what is there: all of them, or on an error none.
    ///
    /// # Errors
    ///
    /// When they cannot be kept.
    fn replace(&self, bytes: &[u8]) -> io::Result<()>;
}

/// Where a sealed file is.
#[derive(Debug, Clone)]
pub enum Place {
    /// A file on disk.
    Disk(PathBuf),
    /// Whatever keeps its bytes.
    Kept(Arc<dyn Kept>),
}

impl<P: AsRef<Path>> From<P> for Place {
    fn from(path: P) -> Self {
        Self::Disk(path.as_ref().to_owned())
    }
}

impl Place {
    pub(crate) fn read(&self) -> Result<Vec<u8>, Error> {
        match self {
            Self::Disk(path) => read(path),
            Self::Kept(kept) => {
                let bytes = kept
                    .read()?
                    .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
                if bytes.len() > MAX_FILE {
                    return Err(Error::Malformed {
                        what: "file length",
                    });
                }
                Ok(bytes)
            }
        }
    }

    /// The lock of the file, where more than one may write it.
    pub(crate) fn lock(&self, limit: Duration) -> Result<Option<Lock>, Error> {
        match self {
            Self::Disk(path) => Lock::acquire(path, limit).map(Some),
            Self::Kept(_) => Ok(None),
        }
    }

    pub(crate) fn is_taken(&self) -> Result<bool, Error> {
        match self {
            Self::Disk(path) => Ok(path.symlink_metadata().is_ok()),
            Self::Kept(kept) => Ok(kept.read()?.is_some()),
        }
    }

    pub(crate) fn replace(&self, bytes: &[u8], fill: Fill) -> Result<(), Error> {
        match self {
            Self::Disk(path) => replace(path, bytes, fill),
            Self::Kept(kept) => Ok(kept.replace(bytes)?),
        }
    }
}

/// The whole file at `path`, refused past [`MAX_FILE`] before it is read whole.
///
/// # Errors
///
/// [`Error::Io`] when it cannot be read, [`Error::Malformed`] when it is too large.
pub fn read(path: &Path) -> Result<Vec<u8>, Error> {
    let file = unless_held(|| File::open(path))?;
    let len = file.metadata()?.len();
    let most = u64::try_from(MAX_FILE).unwrap_or(u64::MAX);
    if len > most {
        return Err(Error::Malformed {
            what: "file length",
        });
    }
    let mut bytes = Vec::with_capacity(usize::try_from(len).unwrap_or(0));
    file.take(most + 1).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_FILE {
        return Err(Error::Malformed {
            what: "file length",
        });
    }
    Ok(bytes)
}

/// How long a file that another program has open is tried again.
const HELD: Duration = Duration::from_secs(1);

/// What `step` answers, tried again while another program has the file open for a moment.
fn unless_held<T>(mut step: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let began = Instant::now();
    loop {
        match step() {
            Err(error) if held(&error) && began.elapsed() < HELD => thread::sleep(POLL),
            done => return done,
        }
    }
}

/// Windows refuses to open a file at the moment it is replaced, and to replace one that a program such as a scanner has open
/// without sharing its deletion (`ERROR_ACCESS_DENIED`, `ERROR_SHARING_VIOLATION`). A file this user may not touch
/// answers the same.
#[cfg(windows)]
fn held(error: &io::Error) -> bool {
    matches!(error.raw_os_error(), Some(5 | 32))
}

/// Elsewhere an open file can be replaced, and opened meanwhile.
#[cfg(not(windows))]
fn held(_error: &io::Error) -> bool {
    false
}

/// How many symbolic links are followed from one to the next.
const LINKS: usize = 40;

/// Where writes to `path` land: the file a symbolic link at it leads to, there yet or not, so replacing the file leaves the
/// link in place. What stays held is an error: writers that take the link for the file would not share its lock.
///
/// Links are followed by name and only the folder is made canonical: while a file is replaced, Windows fails to name it or
/// names the place it keeps deleted files in.
pub fn resolve(path: &Path) -> io::Result<PathBuf> {
    let mut file = path.to_owned();
    for _ in 0..LINKS {
        let folder = match file.parent() {
            Some(folder) if !folder.as_os_str().is_empty() => folder,
            _ => Path::new("."),
        };
        match unless_held(|| fs::read_link(&file)) {
            Ok(target) => file = folder.join(target),
            Err(error) if held(&error) => return Err(error),
            // Not a link, or nothing is there yet.
            Err(_) => {
                return match (unless_held(|| fs::canonicalize(folder)), file.file_name()) {
                    (Err(error), _) if held(&error) => Err(error),
                    (Ok(folder), Some(name)) => Ok(folder.join(name)),
                    _ => Ok(file),
                };
            }
        }
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        "too many symbolic links",
    ))
}

/// `path` with `suffix` added to its file name.
fn beside(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().map(OsString::from).unwrap_or_default();
    name.push(suffix);
    path.with_file_name(name)
}

fn options() -> OpenOptions {
    let mut options = OpenOptions::new();
    owner_only(&mut options);
    options
}

#[cfg(unix)]
fn owner_only(options: &mut OpenOptions) {
    std::os::unix::fs::OpenOptionsExt::mode(options, 0o600);
}

/// Windows gives a new file its directory's access list.
#[cfg(not(unix))]
fn owner_only(_options: &mut OpenOptions) {}

/// How long a writer sleeps between tries for a lock another holds.
const POLL: Duration = Duration::from_millis(10);

/// The exclusive lock of the file at a path, held until dropped.
#[derive(Debug)]
pub struct Lock {
    file: File,
}

impl Lock {
    /// Takes the lock of `path`, held through `<path>.lock`, waiting up to `limit` for another writer to let it go;
    /// the lock file stays when the lock is let go, so two writers never race over making it.
    ///
    /// # Errors
    ///
    /// [`Error::Busy`] when another writer still holds it after `limit`; [`Error::Io`] when the lock file cannot
    /// be made or locked.
    pub fn acquire(path: &Path, limit: Duration) -> Result<Self, Error> {
        let beside = beside(&resolve(path)?, ".lock");
        let mut options = options();
        options.read(true).write(true).create(true).truncate(false);
        let file = unless_held(|| options.open(&beside))?;
        let end = Instant::now().checked_add(limit);
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Self { file }),
                Err(TryLockError::Error(error)) => return Err(Error::Io(error)),
                Err(TryLockError::WouldBlock) => {
                    let now = Instant::now();
                    let left = end.map(|end| end.saturating_duration_since(now));
                    if left.is_some_and(|left| left.is_zero()) {
                        return Err(Error::Busy);
                    }
                    thread::sleep(left.map_or(POLL, |left| left.min(POLL)));
                }
            }
        }
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

/// Puts `bytes` at `path` whole: written to a temporary file in the same directory, flushed to disk, then renamed
/// over `path`. A reader sees the old file or the new one, never a part. The caller holds the [`Lock`].
///
/// # Errors
///
/// [`Error::Io`] when the temporary file cannot be written or renamed; it is removed then.
pub fn replace(path: &Path, bytes: &[u8], fill: Fill) -> Result<(), Error> {
    let path = &resolve(path)?;
    let tag: [u8; 8] = random(fill)?;
    let mut suffix = String::from(".");
    for byte in tag {
        suffix.push_str(&format!("{byte:02x}"));
    }
    suffix.push_str(".tmp");
    let temporary = beside(path, &suffix);
    let written = (|| -> io::Result<()> {
        {
            let mut file = options().write(true).create_new(true).open(&temporary)?;
            file.write_all(bytes)?;
            file.sync_all()?;
        }
        unless_held(|| fs::rename(&temporary, path))?;
        sync_directory(path)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written.map_err(Error::Io)
}

/// Makes the rename durable: on Unix the directory entry is flushed too.
#[cfg(unix)]
fn sync_directory(path: &Path) -> io::Result<()> {
    let dir = match path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir,
        _ => Path::new("."),
    };
    File::open(dir)?.sync_all()
}

/// Windows offers no handle to a directory through `std`; the rename is flushed with the volume.
#[cfg(not(unix))]
fn sync_directory(_path: &Path) -> io::Result<()> {
    Ok(())
}
