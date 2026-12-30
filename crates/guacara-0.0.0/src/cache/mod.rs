//! The cache in memory: what a read answered, kept until it must be asked again or must be forgotten; and, behind
//! the feature `cache-file`, its offline copy in a sealed file.
//!
//! An entry holds its fields as `Secret` values, wiped when the entry is dropped. It is keyed by instance, item and
//! field (no field names the item's main field). It ends at the sooner of the provider's `expires_in` (the read's or
//! any field's) and the host's ceiling; `ask_again_in` says when the provider is asked again, and until then the
//! entry answers. Nothing read under a lease is ever kept.
//!
//! While the offline copy is open every change to the entries is written to it, and opening it loads what it holds. When
//! another process wrote it in between, what that one added, changed and forgot is taken over with the next write.
//! An entry loaded from it is asked about again at once unless the settings let it answer while fresh; until its
//! provider answers, it answers only when the provider is unreachable and the settings allow that.

use core::time::Duration;
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use guacara_api::guatiao::Secret;
use guacara_api::{Caller, Field, Outcome, Read};

use crate::error::Error;
use crate::guacara::Guacara;
use crate::settings::CacheSettings;

#[cfg(feature = "cache-file")]
mod file;

/// Where the cache's offline copy stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum CacheState {
    /// There is none: the cache is off, no `cache.file` is set, the host does not allow one
    /// (`cache.file_allowed`), or the library was built without the feature `cache-file`.
    Off,
    /// It is set and not open: nothing is written to it or read from it. Unlocking opens it, and makes it when it
    /// is not there.
    Locked,
    /// It is open: every change to the entries is written to it.
    Open,
}

/// Which read an entry answers.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Key {
    pub(crate) instance: String,
    pub(crate) item: String,
    pub(crate) field: Option<String>,
}

/// What was forgotten at once.
enum Forgotten {
    Key(Key),
    Item { instance: String, item: String },
    Instance(String),
}

impl Forgotten {
    fn covers(&self, key: &Key) -> bool {
        match self {
            Self::Key(gone) => gone == key,
            Self::Item { instance, item } => key.instance == *instance && key.item == *item,
            Self::Instance(instance) => key.instance == *instance,
        }
    }
}

struct Entry {
    fields: Vec<Field>,
    revision: Option<String>,
    ends: Instant,
    ask_again: Option<Instant>,
    // The lifetimes the provider gave, applied again when it answers `unchanged`.
    expires_in: Option<u64>,
    ask_again_in: Option<u64>,
    // Loaded from the offline copy and not answered by its provider since.
    from_file: bool,
    // As the offline copy last had it, not changed since: another process's change to it is then taken.
    #[cfg(feature = "cache-file")]
    written: bool,
}

/// What the cache knows about a read.
pub(crate) enum Lookup {
    /// Nothing, or what there was has ended.
    Miss,
    /// An entry that answers without asking the provider.
    Fresh(Read),
    /// An entry the provider is to be asked about again, by this revision.
    Due(Option<String>),
}

#[derive(Default)]
pub(crate) struct Cache {
    entries: Mutex<HashMap<Key, Entry>>,
    #[cfg(feature = "cache-file")]
    file: file::Shelf,
}

impl core::fmt::Debug for Cache {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Cache").finish_non_exhaustive()
    }
}

impl Cache {
    fn held(&self) -> MutexGuard<'_, HashMap<Key, Entry>> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn lookup(&self, key: &Key, settings: &CacheSettings, now: Instant) -> Lookup {
        let mut held = self.held();
        let Some(entry) = held.get(key) else {
            return Lookup::Miss;
        };
        if now >= entry.ends {
            held.remove(key);
            return Lookup::Miss;
        }
        if entry.from_file && !settings.serve_fresh_from_file {
            return Lookup::Due(entry.revision.clone());
        }
        match entry.ask_again {
            Some(at) if now >= at => Lookup::Due(entry.revision.clone()),
            _ => Lookup::Fresh(entry.answer(now)),
        }
    }

    /// The entry as an answer, when it has not ended: what a provider that is unreachable is answered with.
    pub(crate) fn kept(&self, key: &Key, now: Instant) -> Option<Read> {
        let held = self.held();
        held.get(key)
            .filter(|entry| now < entry.ends)
            .map(|entry| entry.answer(now))
    }

    /// Keeps what `read` answered, replacing any entry; or forgets the key when the answer has no lifetime.
    pub(crate) fn store(&self, key: Key, read: &Read, settings: &CacheSettings, now: Instant) {
        let mut seconds = settings.ceiling;
        if let Some(n) = read.expires_in {
            seconds = seconds.min(n);
        }
        for field in &read.fields {
            if let Some(n) = field.expires_in {
                seconds = seconds.min(n);
            }
        }
        let forgotten = {
            let mut held = self.held();
            if seconds == 0 || read.fields.is_empty() {
                if held.remove(&key).is_none() {
                    return;
                }
                Some(Forgotten::Key(key))
            } else {
                if !held.contains_key(&key) {
                    held.retain(|_, entry| now < entry.ends);
                    if held.len() >= usize::try_from(settings.max_entries).unwrap_or(usize::MAX) {
                        return;
                    }
                }
                let ends = now + Duration::from_secs(seconds);
                let ask_again = read
                    .ask_again_in
                    .map(|n| (now + Duration::from_secs(n)).min(ends));
                held.insert(
                    key,
                    Entry {
                        fields: read.fields.iter().map(Clone::clone).collect(),
                        revision: read.revision.clone(),
                        ends,
                        ask_again,
                        expires_in: read.expires_in,
                        ask_again_in: read.ask_again_in,
                        from_file: false,
                        #[cfg(feature = "cache-file")]
                        written: false,
                    },
                );
                None
            }
        };
        self.changed(forgotten, now);
    }

    /// The provider said `unchanged`: the entry lives on, its times counted from now again.
    pub(crate) fn renew(
        &self,
        key: &Key,
        read: &Read,
        settings: &CacheSettings,
        now: Instant,
    ) -> Option<Read> {
        let answer = {
            let mut held = self.held();
            let entry = held.get_mut(key)?;
            let ceiling = Duration::from_secs(settings.ceiling);
            let expires = read.expires_in.or(entry.expires_in);
            let again = read.ask_again_in.or(entry.ask_again_in);
            let mut seconds = Duration::from_secs(expires.unwrap_or(u64::MAX)).min(ceiling);
            for field in &entry.fields {
                if let Some(n) = field.expires_in {
                    seconds = seconds.min(Duration::from_secs(n));
                }
            }
            let ends = now + seconds;
            entry.ends = ends;
            entry.ask_again = again.map(|n| (now + Duration::from_secs(n)).min(ends));
            entry.expires_in = expires;
            entry.ask_again_in = again;
            entry.from_file = false;
            #[cfg(feature = "cache-file")]
            {
                entry.written = false;
            }
            entry.answer(now)
        };
        self.changed(None, now);
        Some(answer)
    }

    pub(crate) fn forget(&self, key: &Key, now: Instant) {
        self.forget_all_of(Forgotten::Key(key.clone()), now);
    }

    pub(crate) fn forget_item(&self, instance: &str, item: &str, now: Instant) {
        let (instance, item) = (instance.to_owned(), item.to_owned());
        self.forget_all_of(Forgotten::Item { instance, item }, now);
    }

    pub(crate) fn forget_instance(&self, instance: &str, now: Instant) {
        self.forget_all_of(Forgotten::Instance(instance.to_owned()), now);
    }

    fn forget_all_of(&self, forgotten: Forgotten, now: Instant) {
        let removed = {
            let mut held = self.held();
            let before = held.len();
            held.retain(|key, _| !forgotten.covers(key));
            held.len() != before
        };
        if removed {
            self.changed(Some(forgotten), now);
        }
    }

    /// Forgets every entry, in memory only.
    fn forget_all(&self) {
        self.held().clear();
    }

    /// The entries changed: the offline copy, when it is open, is written again.
    #[cfg_attr(not(feature = "cache-file"), allow(clippy::unused_self))]
    fn changed(&self, forgotten: Option<Forgotten>, now: Instant) {
        #[cfg(feature = "cache-file")]
        self.file.write(self, forgotten, now);
        #[cfg(not(feature = "cache-file"))]
        let _ = (forgotten, now);
    }
}

impl Entry {
    fn answer(&self, now: Instant) -> Read {
        let mut read = Read::of(self.fields.iter().map(Clone::clone).collect());
        let left = self.ends.saturating_duration_since(now).as_secs();
        read.revision.clone_from(&self.revision);
        read.expires_in = Some(left);
        read.ask_again_in = self
            .ask_again
            .map(|at| at.saturating_duration_since(now).as_secs());
        read
    }
}

impl Guacara {
    /// Why the offline copy is off, or `None` when the settings turn it on.
    fn cache_file_off(&self) -> Option<&'static str> {
        let settings = &self.cache_settings;
        if !settings.enabled {
            Some("the cache is off")
        } else if settings.file.is_none() {
            Some("no cache.file is set")
        } else if !settings.file_allowed {
            Some("cache.file_allowed does not allow a cache file")
        } else if cfg!(not(feature = "cache-file")) {
            Some("this build has no cache file: the feature `cache-file` is off")
        } else {
            None
        }
    }

    /// Where the cache's offline copy stands. It does not try to open it.
    #[must_use]
    pub fn cache_state(&self) -> CacheState {
        if self.cache_file_off().is_some() {
            return CacheState::Off;
        }
        #[cfg(feature = "cache-file")]
        if self.cache.file.is_open() {
            return CacheState::Open;
        }
        CacheState::Locked
    }

    /// Opens the cache's offline copy with a password, or with no password by the key `cache.file.key` names (read
    /// for `caller`, never through the cache). A file that is not there is made, with a password slot for the
    /// password or a key slot for the key. What it holds is loaded, and what the cache holds is written to it.
    ///
    /// Answers `Done`, or `Refused` when the password or the key opens no slot of the file.
    ///
    /// # Errors
    ///
    /// [`Error::Cache`] when the offline copy is off (the reason is said), when no password is given and no key is
    /// set or the key is not 32 bytes in base64, or when the file cannot be read, made or verified; the errors of
    /// reading the key.
    pub fn cache_unlock(
        &self,
        password: Option<&Secret<String>>,
        caller: &Caller,
    ) -> Result<Outcome, Error> {
        if let Some(why) = self.cache_file_off() {
            return Err(Error::Cache {
                why: why.to_owned(),
            });
        }
        #[cfg(feature = "cache-file")]
        {
            file::unlock(self, password, caller)
        }
        #[cfg(not(feature = "cache-file"))]
        {
            let _ = (password, caller);
            Err(Error::Cache {
                why: "this build has no cache file".to_owned(),
            })
        }
    }

    /// Locks the cache: every entry in memory is wiped and the offline copy is closed. Its key opens it again only
    /// through [`Guacara::cache_unlock`].
    pub fn cache_lock(&self) {
        #[cfg(feature = "cache-file")]
        self.cache.file.close();
        self.cache.forget_all();
    }

    /// Forgets every entry: in memory, and in the offline copy when it is open.
    ///
    /// # Errors
    ///
    /// [`Error::Cache`] when the offline copy is set and locked (memory is cleared all the same), or when it
    /// cannot be written.
    pub fn cache_clear(&self) -> Result<(), Error> {
        self.cache.forget_all();
        match self.cache_state() {
            CacheState::Locked => Err(Error::Cache {
                why: "it is locked: unlock it to clear it".to_owned(),
            }),
            #[cfg(feature = "cache-file")]
            CacheState::Open => self.cache.file.clear(&self.cache),
            _ => Ok(()),
        }
    }

    /// Opens the offline copy by its key, else by the password a person is asked for, each once, the first time the cache is used.
    /// A failure is logged and leaves it locked.
    pub(crate) fn cache_open_first(&self, caller: &Caller) {
        #[cfg(feature = "cache-file")]
        if self.cache_file_off().is_none() {
            file::open_by_key(self, caller);
            file::open_by_asking(self, caller);
        }
        #[cfg(not(feature = "cache-file"))]
        let _ = caller;
    }
}
