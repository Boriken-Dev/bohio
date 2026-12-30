//! Whole-file writes that a crash or a concurrent writer cannot leave half done: the contents
//! go to a temporary file beside the target, are synced, and only then take the target's name.
//! An [`Access::OwnerOnly`] file is mode `0600` on Unix; on Windows a file inherits its
//! directory's access control list.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::storage::Access;

/// Writes `contents` to `path` unless a file is there, atomically: a hard link from a synced
/// temporary file, which fails when `path` exists, so an existing file is never replaced and
/// of two concurrent writers exactly one wins. Parent directories are created.
///
/// Where hard links are refused (an Android app's own files, a FAT volume on Unix) the
/// temporary file is renamed instead, under a lock on the directory that every such writer
/// takes. A program that makes `path` by other means is not held back by that lock.
///
/// # Errors
///
/// `AlreadyExists` when `path` exists; otherwise the filesystem's error. The temporary file
/// is removed either way.
pub fn write_new(path: &Path, contents: &[u8], access: Access) -> io::Result<()> {
    let temporary = written(path, contents, access)?;
    let result = match retried(|| fs::hard_link(&temporary, path)) {
        #[cfg(unix)]
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::PermissionDenied | io::ErrorKind::Unsupported
            ) =>
        {
            rename_new(&temporary, path)
        }
        result => result,
    };
    let _ = fs::remove_file(&temporary);
    result
}

/// Renames `from` to `to` unless a file is there, holding a lock on `to`'s directory between
/// the look and the rename.
#[cfg(unix)]
fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    let parent = match to.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    // Unlocked when it is dropped.
    let directory = fs::File::open(parent)?;
    lock(&directory)?;
    match fs::symlink_metadata(to) {
        Ok(_) => Err(io::ErrorKind::AlreadyExists.into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => fs::rename(from, to),
        Err(error) => Err(error),
    }
}

/// Writes `contents` to `path`, replacing any file there, atomically: a rename of a synced
/// temporary file, so a reader sees the old contents or the new, never part of either. Parent
/// directories are created.
///
/// # Errors
///
/// The filesystem's error; the temporary file is removed then.
pub fn replace(path: &Path, contents: &[u8], access: Access) -> io::Result<()> {
    let temporary = written(path, contents, access)?;
    let result = retried(|| fs::rename(&temporary, path));
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

/// Waits for the only lock on `file`, held until it is dropped.
pub(crate) fn lock(file: &fs::File) -> io::Result<()> {
    // The standard library of Rust 1.89 has no file locks on Android.
    #[cfg(target_os = "android")]
    return Ok(rustix::fs::flock(
        file,
        rustix::fs::FlockOperation::LockExclusive,
    )?);
    #[cfg(not(target_os = "android"))]
    file.lock()
}

pub(crate) fn no_locks(error: &io::Error) -> bool {
    let raw = error.raw_os_error();
    #[cfg(target_os = "android")]
    let enolck = raw == Some(rustix::io::Errno::NOLCK.raw_os_error());
    #[cfg(not(target_os = "android"))]
    let enolck = (cfg!(target_os = "linux") && raw == Some(37))
        || (cfg!(any(
            target_vendor = "apple",
            target_os = "dragonfly",
            target_os = "freebsd",
            target_os = "netbsd",
            target_os = "openbsd",
        )) && raw == Some(77));
    error.kind() == io::ErrorKind::Unsupported || enolck
}

/// Runs `operation`, and on Windows runs it again while it fails with `PermissionDenied`, for
/// up to about a second: a file another handle holds open without delete sharing (a scanner
/// that opens a file just written, a concurrent rename of it) cannot be renamed, linked or
/// removed meanwhile, nor can one that is being removed be opened, and the call fails with
/// `ERROR_ACCESS_DENIED`.
pub(crate) fn retried<T>(mut operation: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let mut wait = core::time::Duration::from_millis(2);
    loop {
        match operation() {
            Err(error)
                if cfg!(windows)
                    && error.kind() == io::ErrorKind::PermissionDenied
                    && wait <= core::time::Duration::from_millis(512) =>
            {
                std::thread::sleep(wait);
                wait *= 2;
            }
            result => return result,
        }
    }
}

/// A synced temporary file beside `path` holding `contents`.
fn written(path: &Path, contents: &[u8], access: Access) -> io::Result<PathBuf> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    if !parent.as_os_str().is_empty() {
        fs::create_dir_all(parent)?;
    }
    let temporary = temporary_path(path);
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if access == Access::OwnerOnly {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(not(unix))]
    let _ = access;
    let mut file = options.open(&temporary)?;
    let result = file.write_all(contents).and_then(|()| file.sync_all());
    drop(file);
    match result {
        Ok(()) => Ok(temporary),
        Err(error) => {
            let _ = fs::remove_file(&temporary);
            Err(error)
        }
    }
}

/// A name beside `path` that no other call of this process uses, and that another process is
/// unlikely to: the process id, the time and a counter.
pub(crate) fn temporary_path(path: &Path) -> PathBuf {
    static NEXT: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
    let count = NEXT.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}.{}.{}.tmp", std::process::id(), nonce, count));
    path.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_unavailable_locks_are_ignored() {
        assert!(no_locks(&io::ErrorKind::Unsupported.into()));
        assert!(!no_locks(&io::ErrorKind::PermissionDenied.into()));
        assert!(!no_locks(&io::ErrorKind::WouldBlock.into()));
        #[cfg(any(target_os = "linux", target_os = "android"))]
        assert!(no_locks(&io::Error::from_raw_os_error(37)));
        #[cfg(any(
            target_vendor = "apple",
            target_os = "dragonfly",
            target_os = "freebsd",
            target_os = "netbsd",
            target_os = "openbsd",
        ))]
        assert!(no_locks(&io::Error::from_raw_os_error(77)));
        #[cfg(windows)]
        for raw in [37, 77] {
            assert!(!no_locks(&io::Error::from_raw_os_error(raw)));
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_rename_never_replaces_and_one_of_many_wins() -> io::Result<()> {
        use alloc::sync::Arc;
        use std::sync::Barrier;

        let directory = tempfile::tempdir()?;
        let path = Arc::new(directory.path().join("once"));
        for round in 0..50 {
            let start = Arc::new(Barrier::new(8));
            let writers: Vec<_> = (0..8u8)
                .map(|writer| {
                    let (path, start) = (Arc::clone(&path), Arc::clone(&start));
                    std::thread::spawn(move || {
                        let from = written(&path, &[writer], Access::OwnerOnly)?;
                        start.wait();
                        let result = rename_new(&from, &path);
                        let _ = fs::remove_file(&from);
                        result.map(|()| writer)
                    })
                })
                .collect();
            let mut winners = Vec::new();
            for writer in writers {
                match writer.join().expect("a writer does not panic") {
                    Ok(writer) => winners.push(writer),
                    Err(error) => assert_eq!(error.kind(), io::ErrorKind::AlreadyExists),
                }
            }
            assert_eq!(winners.len(), 1, "round {round}");
            assert_eq!(fs::read(&*path)?, winners);
            fs::remove_file(&*path)?;
        }
        assert_eq!(fs::read_dir(directory.path())?.count(), 0);
        Ok(())
    }
}
