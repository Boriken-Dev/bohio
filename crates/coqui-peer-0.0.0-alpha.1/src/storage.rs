//! Where records are kept: the application gives a [`Storage`], and this crate keeps the rules.
//!
//! A [`TrustStore`](crate::TrustStore) and a method crate's identity are records of bytes under
//! short names. Whether those are rows of a database, a phone's key store, files or memory is the
//! application's choice, made by implementing [`Storage`]. Two storages come with the crate:
//! [`Memory`], and `Folder` (feature `folder`), which keeps each record in a file. With feature
//! `storage-rules`, `rules::check` runs every guarantee of the trait against a storage of your own.
//!
//! # Implementing it
//!
//! ```
//! use std::collections::BTreeMap;
//! use std::io;
//! use std::sync::{Mutex, PoisonError};
//!
//! use coqui_peer::TrustStore;
//! use coqui_peer::storage::{Access, Storage, check_name};
//! use zeroize::Zeroizing;
//!
//! /// The application's table: `name` is its primary key. Each method is one transaction.
//! #[derive(Default)]
//! struct Table(Mutex<BTreeMap<String, Zeroizing<Vec<u8>>>>);
//!
//! impl Table {
//!     fn rows(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Zeroizing<Vec<u8>>>> {
//!         self.0.lock().unwrap_or_else(PoisonError::into_inner)
//!     }
//! }
//!
//! impl Storage for Table {
//!     fn read(&self, name: &str) -> io::Result<Option<Zeroizing<Vec<u8>>>> {
//!         check_name(name)?;
//!         Ok(self.rows().get(name).cloned()) // SELECT
//!     }
//!     fn create(&self, name: &str, contents: &[u8], _: Access) -> io::Result<bool> {
//!         check_name(name)?;
//!         let mut rows = self.rows(); // INSERT .. ON CONFLICT DO NOTHING: whether a row was added
//!         if rows.contains_key(name) {
//!             return Ok(false);
//!         }
//!         rows.insert(name.to_owned(), contents.to_vec().into());
//!         Ok(true)
//!     }
//!     fn replace(&self, name: &str, contents: &[u8], _: Access) -> io::Result<()> {
//!         check_name(name)?;
//!         self.rows().insert(name.to_owned(), contents.to_vec().into()); // upsert
//!         Ok(())
//!     }
//!     fn take(&self, name: &str) -> io::Result<Option<Zeroizing<Vec<u8>>>> {
//!         check_name(name)?;
//!         Ok(self.rows().remove(name)) // DELETE .. RETURNING
//!     }
//!     fn list(&self, section: &str) -> io::Result<Vec<String>> {
//!         check_name(section)?;
//!         let prefix = format!("{section}/");
//!         let rows = self.rows();
//!         Ok(rows.keys().filter_map(|name| name.strip_prefix(&prefix)).map(str::to_owned).collect())
//!     }
//! }
//!
//! let store = TrustStore::open(Table::default());
//! assert!(store.accepted()?.is_empty());
//! # Ok::<(), coqui_peer::Error>(())
//! ```
//!
//! # An asynchronous database
//!
//! The trait is synchronous: a TLS verifier, which is synchronous itself, asks
//! [`TrustStore::is_accepted`](crate::TrustStore::is_accepted) in the middle of a handshake. A host
//! whose database is asynchronous keeps a copy of the records in memory and writes changes through,
//! or implements [`PairingStore`](crate::pair::PairingStore) and answers its verifier itself.

#[cfg(feature = "folder")]
mod folder;
#[cfg(feature = "storage-rules")]
pub mod rules;

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::sync::Arc;
use core::fmt;
use std::io;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};

use zeroize::Zeroizing;

#[cfg(feature = "folder")]
pub use folder::Folder;

/// Who may read a record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum Access {
    /// Whoever may read the application's other data.
    #[default]
    Default,
    /// The owner alone: the record holds a secret. A storage may also encrypt it.
    OwnerOnly,
}

/// Records of bytes under names, kept where the application wants them.
///
/// # Names
///
/// A name is `section/name` or `name`. A part is not empty, `.` or `..`, and holds no `/`, `\`,
/// `:` or control character; [`check_name`] says so, and a storage refuses any other name with
/// [`InvalidInput`](io::ErrorKind::InvalidInput). A caller never uses two names that differ only
/// in case or in a trailing dot or space: a file system may take them for one.
///
/// # What a storage guarantees
///
/// Each operation happens as a whole: a reader sees a record's old contents or its new ones, of
/// concurrent [`create`](Storage::create)s of a name exactly one returns `true`, and of concurrent
/// [`take`](Storage::take)s exactly one gets the record. These hold between every thread that uses
/// the storage and, **when several processes share it** (a running host, and a command that accepts
/// or removes a peer), between those processes too. What one process wrote is what the next read of
/// any other gets: the crate keeps no record in memory, so a cache in a storage that shows an old
/// record keeps a removed peer accepted.
///
/// A failure is an error, never an empty answer: `Ok(None)` states that there is no record. After
/// an error a write may have happened or not, and a record being taken may be gone, but nobody else
/// got it. The error is handed on as it is, its kind, text and source included
/// ([`Error::Io`](crate::Error::Io) holds it), so a storage can say that the key store is locked.
///
/// `rules::check` (feature `storage-rules`) tests these within one process.
pub trait Storage: Send + Sync {
    /// The record, or `None` when there is none.
    ///
    /// # Errors
    ///
    /// The storage's own, also when it cannot tell whether there is a record.
    fn read(&self, name: &str) -> io::Result<Option<Zeroizing<Vec<u8>>>>;

    /// Writes a new record; `false`, changing nothing, when one is there. Of concurrent creators
    /// exactly one gets `true`.
    ///
    /// # Errors
    ///
    /// The storage's own. A record that is there is not an error.
    fn create(&self, name: &str, contents: &[u8], access: Access) -> io::Result<bool>;

    /// Writes the record, new or over the one there; a reader sees the old or the new, never a part
    /// and never none between. `access` is the new record's, whatever the old one's was.
    ///
    /// # Errors
    ///
    /// The storage's own.
    fn replace(&self, name: &str, contents: &[u8], access: Access) -> io::Result<()>;

    /// Removes the record and returns it, or `None` when there is none. Of concurrent takers
    /// exactly one gets it.
    ///
    /// # Errors
    ///
    /// The storage's own. The record may be gone, but no taker got it.
    fn take(&self, name: &str) -> io::Result<Option<Zeroizing<Vec<u8>>>>;

    /// The names directly under `section`, in any order and without it; empty when there are none.
    ///
    /// # Errors
    ///
    /// The storage's own.
    fn list(&self, section: &str) -> io::Result<Vec<String>>;

    /// Holds back whoever else locks `name` on this storage, in this process or another, until the
    /// returned value is dropped; `None`, the default, where the storage cannot. The lock holds no
    /// read or write back, and `name` is not a record's. A thread that holds it does not ask again.
    ///
    /// A storage that processes share needs it: with it a peer that is removed cannot be written back by
    /// a rotation another process is recording at that moment ([`TrustStore::remove`]).
    ///
    /// [`TrustStore::remove`]: crate::TrustStore::remove
    ///
    /// # Errors
    ///
    /// The storage's own.
    fn lock(&self, name: &str) -> io::Result<Option<Box<dyn Send>>> {
        check_name(name)?;
        Ok(None)
    }
}

/// Shows no contents.
impl fmt::Debug for dyn Storage + '_ {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Storage")
    }
}

macro_rules! through {
    ($($pointer:ty),*) => {$(
        impl<S: Storage + ?Sized> Storage for $pointer {
            fn read(&self, name: &str) -> io::Result<Option<Zeroizing<Vec<u8>>>> {
                (**self).read(name)
            }
            fn create(&self, name: &str, contents: &[u8], access: Access) -> io::Result<bool> {
                (**self).create(name, contents, access)
            }
            fn replace(&self, name: &str, contents: &[u8], access: Access) -> io::Result<()> {
                (**self).replace(name, contents, access)
            }
            fn take(&self, name: &str) -> io::Result<Option<Zeroizing<Vec<u8>>>> {
                (**self).take(name)
            }
            fn list(&self, section: &str) -> io::Result<Vec<String>> {
                (**self).list(section)
            }
            fn lock(&self, name: &str) -> io::Result<Option<Box<dyn Send>>> {
                (**self).lock(name)
            }
        }
    )*};
}
through!(Arc<S>, Box<S>, &S);

/// Checks that `name` is one a [`Storage`] takes: `section/name` or `name`, each part not empty,
/// `.` or `..` and without `/`, `\`, `:` or control characters. A name that passes cannot leave the
/// place a storage keeps its records in.
///
/// # Errors
///
/// [`InvalidInput`](io::ErrorKind::InvalidInput), without the name.
pub fn check_name(name: &str) -> io::Result<()> {
    let part = |part: &str| {
        !matches!(part, "" | "." | "..")
            && !part
                .chars()
                .any(|c| matches!(c, '/' | '\\' | ':') || c.is_control())
    };
    let valid = match name.split_once('/') {
        Some((section, name)) => part(section) && part(name),
        None => part(name),
    };
    if valid {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a record name",
        ))
    }
}

/// [`check_name`] for a section: one part.
fn check_section(section: &str) -> io::Result<()> {
    check_name(section)?;
    if section.contains('/') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a section name",
        ));
    }
    Ok(())
}

/// How often [`read_or_create`] looks again at a name that is taken but holds no record.
const ATTEMPTS: usize = 16;

/// The record under `name`, or what `make` gives once it is written there: how a method crate opens
/// an identity, making it the first time. Of concurrent callers one creates the record and the
/// others return that one's, so all get the same. `make` runs at most once, and not when there is a
/// record.
///
/// `E` is the caller's own error type, which `make` returns and a storage's error converts into.
/// To read a record without ever making one, call [`Storage::read`], which answers `None`: a
/// method crate keeps such a `read` beside its `open_or_create`.
///
/// ```
/// use std::io;
/// use coqui_peer::storage::{Access, Memory, Storage, read_or_create};
///
/// let storage = Memory::default();
/// assert!(storage.read("identity.pem")?.is_none());
/// let make = || Ok::<_, io::Error>(b"a new key".to_vec().into());
/// let key = read_or_create(&storage, "identity.pem", Access::OwnerOnly, make)?;
/// assert_eq!(storage.read("identity.pem")?, Some(key));
/// # Ok::<(), io::Error>(())
/// ```
///
/// # Errors
///
/// What `make` returns, and the storage's errors as `E`.
pub fn read_or_create<S, E>(
    storage: &S,
    name: &str,
    access: Access,
    make: impl FnOnce() -> Result<Zeroizing<Vec<u8>>, E>,
) -> Result<Zeroizing<Vec<u8>>, E>
where
    S: Storage + ?Sized,
    E: From<io::Error>,
{
    if let Some(contents) = storage.read(name)? {
        return Ok(contents);
    }
    let made = make()?;
    for _ in 0..ATTEMPTS {
        if storage.create(name, &made, access)? {
            return Ok(made);
        }
        // `None` when the winner's record was taken since: the name is free again.
        if let Some(contents) = storage.read(name)? {
            return Ok(contents);
        }
    }
    Err(io::Error::other("the storage neither creates the record nor has it").into())
}

/// A [`Storage`] in this process's memory, gone with it: for tests, and for an application that
/// loads and saves the records itself.
///
/// A clone shares the records. They are zeroed when removed, replaced or dropped, and `Debug` shows
/// how many there are.
#[derive(Clone, Default)]
pub struct Memory(Arc<Shared>);

#[derive(Default)]
struct Shared {
    records: Mutex<BTreeMap<String, Zeroizing<Vec<u8>>>>,
    locked: Mutex<BTreeSet<String>>,
    unlocked: Condvar,
}

impl Memory {
    fn records(&self) -> MutexGuard<'_, BTreeMap<String, Zeroizing<Vec<u8>>>> {
        // Every change is one call on the map, so a panic elsewhere leaves it sound.
        self.0
            .records
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

impl fmt::Debug for Memory {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Memory")
            .field("records", &self.records().len())
            .finish_non_exhaustive()
    }
}

impl Storage for Memory {
    fn read(&self, name: &str) -> io::Result<Option<Zeroizing<Vec<u8>>>> {
        check_name(name)?;
        Ok(self.records().get(name).cloned())
    }

    fn create(&self, name: &str, contents: &[u8], _: Access) -> io::Result<bool> {
        check_name(name)?;
        let mut records = self.records();
        if records.contains_key(name) {
            return Ok(false);
        }
        records.insert(name.to_owned(), Zeroizing::new(contents.to_vec()));
        Ok(true)
    }

    fn replace(&self, name: &str, contents: &[u8], _: Access) -> io::Result<()> {
        check_name(name)?;
        self.records()
            .insert(name.to_owned(), Zeroizing::new(contents.to_vec()));
        Ok(())
    }

    fn take(&self, name: &str) -> io::Result<Option<Zeroizing<Vec<u8>>>> {
        check_name(name)?;
        Ok(self.records().remove(name))
    }

    fn list(&self, section: &str) -> io::Result<Vec<String>> {
        check_section(section)?;
        Ok(self
            .records()
            .keys()
            .filter_map(|name| name.strip_prefix(section)?.strip_prefix('/'))
            .map(str::to_owned)
            .collect())
    }

    fn lock(&self, name: &str) -> io::Result<Option<Box<dyn Send>>> {
        check_name(name)?;
        let shared = Arc::clone(&self.0);
        let locked = shared.locked.lock().unwrap_or_else(PoisonError::into_inner);
        let mut locked = shared
            .unlocked
            .wait_while(locked, |locked| locked.contains(name))
            .unwrap_or_else(PoisonError::into_inner);
        locked.insert(name.to_owned());
        drop(locked);
        Ok(Some(Box::new(Locked {
            shared,
            name: name.to_owned(),
        })))
    }
}

/// A lock of a [`Memory`], given back when dropped.
struct Locked {
    shared: Arc<Shared>,
    name: String,
}

impl Drop for Locked {
    fn drop(&mut self) {
        self.shared
            .locked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.name);
        self.shared.unlocked.notify_all();
    }
}
