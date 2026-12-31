#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

extern crate alloc;

use alloc::sync::Arc;
use core::fmt;
use core::time::Duration;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use guacara_api::error::{bad_value, internal};
use guacara_api::guatiao::library::ProviderError;
use guacara_api::guatiao::{Provider, Value};
use guacara_api::{
    Acted, Acting, Answer, Caller, Held, Holding, Host, Listed, Listing, Lock, Locking, Looked,
    Looking, Outcome, Placed, Placing, ProviderInfo, Read, Reading, Removing, SecretProvider,
    Stating, Unlocked, Unlocking, VaultInfo, Vaulted, Vaulting, Writing, Written,
};
use guacara_sealed::{DEFAULT_LOCK_TIMEOUT, Error as SealedError, Place, Sealed};
use web_time::Instant;
use zeroize::Zeroizing;

mod book;
mod kept;
mod own;
mod settings;

pub use own::{ADD_PASSWORD, CHANGE_PASSWORD, KEY, PASSPHRASE, REMOVE_PASSWORD, SET_UP};
pub use settings::FileSettings;

use book::{Book, Changed, What};
use kept::Lent;

/// How many times a write reads the file again after another writer changed it, before it gives up.
const RETRIES: usize = 32;

/// A provider that keeps its items in a sealed file: one master key encrypts them, and each password or key slot of
/// the file wraps that key.
///
/// Built from [`FileSettings`]. The items are read from the file on every call, so an instance sees what another
/// instance or process wrote; a write over another writer's change reads the file again and tries again.
#[derive(Provider)]
#[provider(
    SecretProvider,
    config = FileSettings,
    id = "file",
    name = "File",
    crate = ::guacara_api::guatiao
)]
pub struct FileStore {
    path: PathBuf,
    /// The file while a call lasts, where the host keeps it instead of a disk.
    lent: Option<Arc<Lent>>,
    create: bool,
    locks_after: Option<Duration>,
    key: Option<Zeroizing<[u8; 32]>>,
    state: Mutex<State>,
}

/// What an instance holds: the file while it is open, and whether it was locked by hand.
#[derive(Default)]
struct State {
    open: Option<Opened>,
    locked_by_hand: bool,
}

struct Opened {
    sealed: Sealed,
    until: Option<Instant>,
}

/// Why the instance cannot answer from the file now.
#[derive(Clone, Copy)]
enum Closed {
    /// The file's directory is not there.
    NoDirectory,
    /// The file is not there, and the instance does not make it.
    NoFile,
    /// The file is not there, and `set_up` makes it, or the first write of an instance that has a key.
    NotMade,
    /// The file is there and not open.
    Locked,
}

impl Closed {
    fn outcome(self) -> Outcome {
        match self {
            Self::NoDirectory | Self::NoFile => Outcome::Unavailable,
            Self::NotMade | Self::Locked => Outcome::Locked,
        }
    }

    fn why(self) -> &'static str {
        match self {
            Self::NoDirectory => "the directory of the file named by `path` is not there",
            Self::NoFile => "the file named by `path` is not there",
            Self::NotMade => "the file is not made yet: the action set_up makes it",
            Self::Locked => "locked: its password opens it",
        }
    }
}

impl fmt::Debug for FileStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FileStore")
            .field("path", &self.path)
            .field("create", &self.create)
            .field("locks_after", &self.locks_after)
            .field("key", &self.key.is_some())
            .finish_non_exhaustive()
    }
}

impl TryFrom<FileSettings> for FileStore {
    type Error = ProviderError;

    fn try_from(settings: FileSettings) -> Result<Self, ProviderError> {
        if settings.path.as_os_str().is_empty() {
            return Err(bad_value("path names the file"));
        }
        if settings.locks_after_secs == Some(0) {
            return Err(bad_value("locks_after_secs must be at least 1"));
        }
        let key = settings
            .key
            .as_ref()
            .map(|key| decode_key(key.expose()))
            .transpose()?;
        Ok(Self {
            // A browser has no disk.
            lent: cfg!(target_family = "wasm").then(Arc::default),
            path: settings.path,
            create: settings.create,
            locks_after: settings.locks_after_secs.map(Duration::from_secs),
            key,
            state: Mutex::new(State::default()),
        })
    }
}

/// The 32 bytes `text` holds in base64, in memory that is wiped when dropped.
fn decode_key(text: &str) -> Result<Zeroizing<[u8; 32]>, ProviderError> {
    let refused = || bad_value("key must be 32 bytes in base64");
    let mut buffer = Zeroizing::new([0u8; 64]);
    let len = STANDARD
        .decode_slice(text.trim().as_bytes(), buffer.as_mut_slice())
        .map_err(|_| refused())?;
    if len != 32 {
        return Err(refused());
    }
    let mut key = Zeroizing::new([0u8; 32]);
    key.copy_from_slice(&buffer[..32]);
    Ok(key)
}

/// The fault for a sealed file that could not be used; it names the setting, never a value.
fn fault(error: &SealedError) -> ProviderError {
    match error {
        SealedError::Io(_) => internal("the file named by `path` could not be read or written"),
        SealedError::Damaged => {
            internal("the file named by `path` does not verify: it was altered")
        }
        SealedError::Busy => internal(
            "the file named by `path` is locked by another writer that did not let it go in time",
        ),
        SealedError::RolledBack => internal(
            "an older copy of the file named by `path` was put in its place: lock the instance and unlock it again to take what is there",
        ),
        SealedError::NotSealed
        | SealedError::Unsupported
        | SealedError::Malformed { .. }
        | SealedError::Cost => {
            bad_value("the file named by `path` is not a sealed file this provider opens")
        }
        other => internal(other.to_string()),
    }
}

/// How long a change waits for another writer's lock: the time `caller` gives it, else the library's default.
fn lock_limit(caller: &Caller) -> Duration {
    caller
        .deadline_ms
        .map_or(DEFAULT_LOCK_TIMEOUT, Duration::from_millis)
}

/// Whole seconds from now to `end`, rounded up.
fn seconds_until(end: Instant) -> u64 {
    let left = end.saturating_duration_since(Instant::now());
    left.as_secs() + u64::from(left.subsec_nanos() > 0)
}

impl FileStore {
    /// An instance whose file the host of each call keeps ([`Host::file`]), under the name `path` gives, and not a disk. In a
    /// browser every instance is one.
    ///
    /// # Errors
    ///
    /// As from settings alone.
    pub fn at_the_host(settings: FileSettings) -> Result<Self, ProviderError> {
        let mut store = Self::try_from(settings)?;
        store.lent = Some(Arc::default());
        Ok(store)
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs `job` with what the instance holds, over the file `host` keeps where that is where it is. What `job` wrote counts
    /// only once the host has it.
    fn with<T>(
        &self,
        host: &dyn Host,
        job: impl FnOnce(&mut State) -> Result<T, ProviderError>,
    ) -> Result<T, ProviderError> {
        let mut state = self.state();
        let Some(lent) = &self.lent else {
            return job(&mut state);
        };
        let name = self.path.to_string_lossy();
        lent.take(&name, host)?;
        let answer = job(&mut state);
        lent.give(&name, host).inspect_err(|_| state.open = None)?;
        answer
    }

    /// Where the sealed file is.
    fn place(&self) -> Place {
        match &self.lent {
            Some(lent) => Place::Kept(lent.clone()),
            None => Place::from(&self.path),
        }
    }

    /// Why the file is not open, when it is not there to open.
    fn absent(&self) -> Option<Closed> {
        let there = match &self.lent {
            Some(lent) => lent.is_there(),
            None => self.path.exists(),
        };
        if there {
            return None;
        }
        if self.lent.is_some() {
            return Some(if self.create {
                Closed::NotMade
            } else {
                Closed::NoFile
            });
        }
        let directory = match self.path.parent() {
            Some(dir) if !dir.as_os_str().is_empty() => dir.to_path_buf(),
            _ => PathBuf::from("."),
        };
        // One folder may be made with the file. More that is missing is a disk that is not there, not a new place.
        let can_be_made = |dir: &Path| match dir.parent() {
            Some(above) if above.as_os_str().is_empty() => true,
            Some(above) => above.is_dir(),
            None => false,
        };
        Some(
            if !directory.is_dir() && !(self.create && can_be_made(&directory)) {
                Closed::NoDirectory
            } else if self.create {
                Closed::NotMade
            } else {
                Closed::NoFile
            },
        )
    }

    /// The file open, opening it with the key when the instance has one and was not locked by hand; or why not.
    fn opened<'a>(
        &self,
        state: &'a mut State,
    ) -> Result<Result<&'a mut Opened, Closed>, ProviderError> {
        if state
            .open
            .as_ref()
            .is_some_and(|open| open.until.is_some_and(|until| Instant::now() >= until))
        {
            state.open = None;
        }
        if state.open.is_none() {
            if let Some(closed) = self.absent() {
                return Ok(Err(closed));
            }
            let Some(key) = self.key.as_ref().filter(|_| !state.locked_by_hand) else {
                return Ok(Err(Closed::Locked));
            };
            match guacara_sealed::open(self.place()).and_then(|locked| locked.unlock_key(key)) {
                Ok(sealed) => state.open = Some(self.opening(sealed)),
                Err(SealedError::Refused) => return Ok(Err(Closed::Locked)),
                Err(error) => return Err(fault(&error)),
            }
        }
        Ok(state.open.as_mut().ok_or(Closed::Locked))
    }

    fn opening(&self, sealed: Sealed) -> Opened {
        Opened {
            sealed,
            until: self.locks_after.map(|after| Instant::now() + after),
        }
    }

    /// Whether a file that is not made counts as an empty one, which the first write makes: the instance has the key to open
    /// it with, and nobody locked it.
    fn makes_itself(&self, state: &State) -> bool {
        self.key.is_some() && !state.locked_by_hand
    }

    /// The items as the file holds them now, or why they cannot be had.
    fn load(&self, state: &mut State) -> Result<Result<Book, Closed>, ProviderError> {
        let makes_itself = self.makes_itself(state);
        let opened = match self.opened(state)? {
            Ok(opened) => opened,
            Err(Closed::NotMade) if makes_itself => return Ok(Ok(Book::default())),
            Err(closed) => return Ok(Err(closed)),
        };
        match opened.sealed.read() {
            Ok(plain) => Book::decode(&plain).map(Ok),
            Err(SealedError::Replaced) => {
                state.open = None;
                Ok(Err(Closed::Locked))
            }
            Err(error) => Err(fault(&error)),
        }
    }

    /// Applies `apply` to the items and writes them back when they changed, reading again and applying again when
    /// another writer wrote in between.
    fn change<T>(
        &self,
        state: &mut State,
        caller: &Caller,
        mut apply: impl FnMut(&mut Book) -> Result<Changed<T>, ProviderError>,
    ) -> Result<Result<T, Closed>, ProviderError> {
        for _ in 0..RETRIES {
            let mut book = match self.load(state)? {
                Ok(book) => book,
                Err(closed) => return Ok(Err(closed)),
            };
            let Changed { answer, what } = apply(&mut book)?;
            if what == What::Nothing {
                return Ok(Ok(answer));
            }
            if state.open.is_none() && self.makes_itself(state) {
                self.make_with_key(state, caller)?;
                // Another writer may have made the file and put items in it: the change is applied to what is there.
                continue;
            }
            if what == What::Items {
                book.mark()?;
            }
            let bytes = book.encode()?;
            let Some(opened) = state.open.as_mut() else {
                return Ok(Err(Closed::Locked));
            };
            opened.sealed.set_lock_timeout(lock_limit(caller));
            match opened.sealed.write(&bytes) {
                Ok(()) => return Ok(Ok(answer)),
                Err(SealedError::Changed) => {}
                Err(SealedError::Replaced) => {
                    state.open = None;
                    return Ok(Err(Closed::Locked));
                }
                Err(error) => return Err(fault(&error)),
            }
        }
        Err(internal("the file kept changing under other writers"))
    }

    /// How the instance stands, with its own actions.
    fn standing(&self, state: &mut State) -> Result<Lock, ProviderError> {
        Ok(match self.opened(state)? {
            Ok(opened) => {
                let mut lock = Lock::unlocked().with_actions(own::open_actions());
                lock.locks_in = opened.until.map(seconds_until);
                lock
            }
            Err(Closed::NotMade) => if self.makes_itself(state) {
                Lock::unlocked()
            } else {
                Lock::locked(Closed::NotMade.why(), false)
            }
            .with_actions(own::closed_actions()),
            Err(Closed::Locked) => Lock::locked(Closed::Locked.why(), true),
            Err(closed) => Lock::unavailable(closed.why()),
        })
    }
}

impl SecretProvider for FileStore {
    fn describe(&self) -> Result<ProviderInfo, ProviderError> {
        let mut info = ProviderInfo::new("File");
        info.description = Some("Items kept in an encrypted file".to_owned());
        info.can_list = true;
        info.can_look = true;
        info.can_write = true;
        info.can_lock = true;
        info.can_act = true;
        info.can_place = true;
        info.can_write_places = true;
        info.can_tell_vaults = true;
        info.can_hold = true;
        Ok(info)
    }

    fn read(&self, request: Reading, host: &dyn Host) -> Result<Value, ProviderError> {
        self.with(host, |state| {
            match self.load(state)? {
                Ok(book) => book.read(&request),
                Err(closed) => Read::not(closed.outcome(), closed.why()),
            }
            .to_answer()
        })
    }

    fn state(&self, _request: Stating, host: &dyn Host) -> Result<Lock, ProviderError> {
        self.with(host, |state| self.standing(state))
    }

    /// One vault. Which one it is, and which content, is told only while it is open: both are inside the sealed part.
    fn vaults(&self, _request: Vaulting, host: &dyn Host) -> Result<Vaulted, ProviderError> {
        self.with(host, |state| {
            let lock = self.standing(state)?;
            let vault = VaultInfo::new("", lock.state).allowing([
                VaultInfo::READ,
                VaultInfo::USE,
                VaultInfo::ADD,
                VaultInfo::CHANGE,
                VaultInfo::REMOVE,
            ]);
            let vault = match self.load(state)? {
                Ok(book) => book.told(vault),
                Err(_) => vault,
            };
            Ok(Vaulted::of(vec![vault]))
        })
    }

    fn unlock(&self, request: Unlocking, host: &dyn Host) -> Result<Value, ProviderError> {
        self.with(host, |state| {
            if let Some(closed) = self.absent() {
                return Unlocked::not(closed.outcome(), closed.why()).to_answer();
            }
            let Some(password) = request.secret.as_ref() else {
                return Unlocked::not(Outcome::Refused, "a password opens it").to_answer();
            };
            let opened = guacara_sealed::open(self.place())
                .and_then(|locked| locked.unlock_password(password.expose().as_bytes()));
            match opened {
                Ok(sealed) => {
                    state.open = Some(self.opening(sealed));
                    state.locked_by_hand = false;
                    Unlocked::done(self.standing(state)?).to_answer()
                }
                Err(SealedError::Refused) => {
                    Unlocked::not(Outcome::Refused, "the password does not open the file")
                        .to_answer()
                }
                Err(error) => Err(fault(&error)),
            }
        })
    }

    fn lock(&self, _request: Locking, host: &dyn Host) -> Result<Lock, ProviderError> {
        self.with(host, |state| {
            state.open = None;
            state.locked_by_hand = true;
            self.standing(state)
        })
    }

    fn list(&self, request: Listing, host: &dyn Host) -> Result<Listed, ProviderError> {
        self.with(host, |state| {
            Ok(match self.load(state)? {
                Ok(book) => book.list(&request),
                Err(closed) => Listed::not(closed.outcome(), closed.why()),
            })
        })
    }

    fn look(&self, request: Looking, host: &dyn Host) -> Result<Looked, ProviderError> {
        self.with(host, |state| {
            Ok(match self.load(state)? {
                Ok(book) => book.look(&request.item),
                Err(closed) => Looked::not(closed.outcome(), closed.why()),
            })
        })
    }

    fn places(&self, request: Placing, host: &dyn Host) -> Result<Placed, ProviderError> {
        self.with(host, |state| {
            Ok(match self.load(state)? {
                Ok(book) => book.places(&request),
                Err(closed) => Placed::not(closed.outcome(), closed.why()),
            })
        })
    }

    fn write(&self, request: Writing, host: &dyn Host) -> Result<Value, ProviderError> {
        self.with(host, |state| {
            match self.change(state, &request.caller, |book| book.write(&request))? {
                Ok(written) => written,
                Err(closed) => Written::not(closed.outcome(), closed.why(), None),
            }
            .to_answer()
        })
    }

    fn remove(&self, request: Removing, host: &dyn Host) -> Result<Written, ProviderError> {
        self.with(host, |state| {
            Ok(
                match self.change(state, &request.caller, |book| Ok(book.remove(&request)))? {
                    Ok(written) => written,
                    Err(closed) => Written::not(closed.outcome(), closed.why(), None),
                },
            )
        })
    }

    fn hold(&self, request: Holding, host: &dyn Host) -> Result<Value, ProviderError> {
        self.with(host, |state| {
            match self.change(state, &request.caller, |book| book.hold(&request))? {
                Ok(held) => held,
                Err(closed) => Held::not(closed.outcome(), closed.why()),
            }
            .to_answer()
        })
    }

    fn act(&self, request: Acting, host: &dyn Host) -> Result<Value, ProviderError> {
        self.with(host, |state| {
            let acted = match (request.item.as_ref(), self.opened(state)?) {
                (None, Err(Closed::NotMade)) if request.action == SET_UP => {
                    self.set_up(state, &request)?
                }
                (None, Err(Closed::Locked)) if request.action == SET_UP => {
                    Acted::not(Outcome::Conflict, "the file is already there", None)
                }
                (_, Err(closed)) => Acted::not(closed.outcome(), closed.why(), None),
                (Some(_), Ok(_)) => {
                    return Err(bad_value("the items of this provider have no actions"));
                }
                (None, Ok(opened)) => own::act(self.place(), opened, &request)?,
            };
            acted.to_answer()
        })
    }
}
