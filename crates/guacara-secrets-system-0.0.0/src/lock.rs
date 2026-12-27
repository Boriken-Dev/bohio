//! The lock that makes a check and the write it guards one step across the processes that share a service.

use core::time::Duration;
use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Instant;

use percent_encoding::utf8_percent_encode;

use crate::keep::SAFE;

/// How long a writer waits for another before it gives up.
const PATIENCE: Duration = Duration::from_secs(15);
const PAUSE: Duration = Duration::from_millis(15);

/// The directory the lock files live in: the user's data directory, in a folder of Guácara's own.
pub(crate) fn data_dir() -> PathBuf {
    let var = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    let base = if cfg!(windows) {
        var("LOCALAPPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        var("HOME").map(|home| PathBuf::from(home).join("Library/Application Support"))
    } else {
        var("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| var("HOME").map(|home| PathBuf::from(home).join(".local/share")))
    };
    base.unwrap_or_else(std::env::temp_dir).join("guacara")
}

/// The file one service's writers take turns on. It is empty: nothing a person keeps is ever written to it.
#[derive(Debug, Clone)]
pub(crate) struct ServiceLock {
    path: PathBuf,
}

impl ServiceLock {
    /// The lock of `service` in `dir`, named after the service.
    pub(crate) fn new(dir: &Path, service: &str) -> Self {
        let name = utf8_percent_encode(service, SAFE);
        Self {
            path: dir.join(format!("{name}.lock")),
        }
    }

    /// Waits until no other writer of the service holds the lock, and takes it until the guard drops.
    pub(crate) fn take(&self) -> io::Result<Held> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&self.path)?;
        let until = Instant::now() + PATIENCE;
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Held { file }),
                Err(std::fs::TryLockError::WouldBlock) if Instant::now() < until => {
                    std::thread::sleep(PAUSE);
                }
                Err(std::fs::TryLockError::WouldBlock) => {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                Err(std::fs::TryLockError::Error(error)) => return Err(error),
            }
        }
    }
}

/// The lock, held; released when this drops.
#[derive(Debug)]
pub(crate) struct Held {
    file: File,
}

impl Drop for Held {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}
