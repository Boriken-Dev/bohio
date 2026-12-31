#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

extern crate alloc;

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::sync::Arc;
use core::fmt;
use core::hash::BuildHasher;
use std::collections::hash_map::RandomState;

use guacara_api::error::{bad_value, internal, unsupported};
use guacara_api::guatiao::library::ProviderError;
use guacara_api::guatiao::{Provider, Secret, Value};
use guacara_api::kept::{KeptItem, check_write, remove_conflict, write_conflict};
use guacara_api::{
    Answer, Held, Holding, Holds, Host, Listed, Listing, Lock, Looked, Looking, Outcome,
    ProviderInfo, Read, Reading, Removing, SecretProvider, Stating, Unlocked, Unlocking, VaultInfo,
    Vaulted, Vaulting, Writing, Written,
};
use percent_encoding::utf8_percent_encode;

mod keep;
mod lock;
mod others;
mod platform;
mod real;
mod record;
mod settings;
mod vault;
#[cfg(any(
    test,
    all(
        unix,
        not(any(target_os = "macos", target_os = "ios", target_os = "android"))
    )
))]
mod window;

#[cfg(test)]
mod tests;

pub use real::NO_REAL_STORE;
pub use settings::SystemSettings;

use keep::{Keep, SAFE, id_fits, now_ms};
use others::Other;
use real::Real;
use vault::{Fault, Requested, Standing};

/// The most of a service's escaped form: the store limits how long an entry's name may be.
const LONGEST_SERVICE: usize = 64;
/// What a caller is told when the store is locked: only a person at the system can open it.
const LOCKED: &str = "the system's store is locked: open it in the system";
/// What a caller is told who would change what another program keeps in the store.
const NOT_OURS: &str = "another program keeps this in the system's store: it is changed there";
/// What a caller is told when the system asked the person and got no way in.
const DISMISSED: &str =
    "the system's window was closed, or the password given there was not the store's";
/// What a caller is told when there is no keyring to open: the first password a person gives makes one.
const NO_KEYRING: &str = "the system has no keyring yet: its own window asks for a password when the store is first written";
/// What an attended caller is told when the store cannot be asked to open: the system shows its own prompt when the
/// store is next used.
const BY_USE: &str = "the system's own prompt opens the store when it is next used; this provider cannot ask for it ahead";

/// A provider over the system's own credential store: Credential Manager on Windows, the Keychain on macOS and the
/// Secret Service on Linux.
///
/// Built from [`SystemSettings`]. An item is one entry-set of the store, kept as one encoded record, so its fields,
/// their kinds, its hosts and its title survive.
#[derive(Provider)]
#[provider(
    SecretProvider,
    config = SystemSettings,
    id = "system",
    name = "System store",
    crate = ::guacara_api::guatiao
)]
pub struct System {
    keep: Keep,
    /// Whether what other programs keep in the store is told too.
    others: bool,
}

impl fmt::Debug for System {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("System").finish_non_exhaustive()
    }
}

/// The service as the store sees it: escaped, so it holds none of the characters the entry names are split at.
fn escaped(service: &str) -> String {
    utf8_percent_encode(service, SAFE).to_string()
}

impl TryFrom<SystemSettings> for System {
    type Error = ProviderError;

    fn try_from(settings: SystemSettings) -> Result<Self, ProviderError> {
        let service = settings.service.trim();
        if service.is_empty() || service.chars().any(char::is_control) {
            return Err(bad_value(
                "service must name a namespace, as text with no control character",
            ));
        }
        let escaped = escaped(service);
        if escaped.len() > LONGEST_SERVICE {
            return Err(bad_value("service is too long"));
        }
        // A test process never opens the system's store: it would be a person's own credentials.
        let vault: Arc<dyn vault::Vault> = if cfg!(test) {
            Arc::new(Real::refusing(
                &escaped,
                "the system's store is not opened in a test process",
            ))
        } else {
            Arc::new(Real::new(&escaped))
        };
        Ok(Self {
            keep: Keep::new(vault, &lock::data_dir(), service),
            others: settings.others,
        })
    }
}

/// How a fault of the store reads as the answer to a call: its outcome, what is said, and whether only a person can
/// help. A damaged entry is the provider's fault, not an outcome.
fn trouble(fault: Fault) -> Result<(Outcome, String, bool), ProviderError> {
    Ok(match fault {
        Fault::Locked => (Outcome::Locked, LOCKED.to_owned(), true),
        Fault::Unavailable(why) => (Outcome::Unavailable, why, false),
        Fault::Unreachable => (
            Outcome::Unreachable,
            "the system's store did not answer just now".to_owned(),
            false,
        ),
        Fault::Refused => (
            Outcome::Refused,
            "the system's store refused an entry".to_owned(),
            false,
        ),
        // Not `Locked`, which a host may answer by asking again: the person has just said no.
        Fault::Dismissed => (Outcome::Refused, DISMISSED.to_owned(), false),
        Fault::Damaged(why) => return Err(internal(why)),
    })
}

/// A new item's id: random, so two processes making one at once never pick the same.
fn fresh_id() -> String {
    let (a, b) = (RandomState::new(), RandomState::new());
    format!("item-{:016x}{:016x}", a.hash_one(0u8), b.hash_one(1u8))
}

/// What an unlock answers when the store faulted: the outcome the fault reads as.
fn refused_by(fault: Fault) -> Result<Unlocked, ProviderError> {
    let (outcome, why, person) = trouble(fault)?;
    let mut answer = Unlocked::not(outcome, why);
    answer.needs_person = person;
    Ok(answer)
}

/// How a fault of the store reads as the lock it is in.
fn unfit(fault: Fault) -> Result<Lock, ProviderError> {
    Ok(match fault {
        Fault::Locked | Fault::Dismissed => Lock::locked(LOCKED, false),
        Fault::Damaged(why) => return Err(internal(why)),
        Fault::Unavailable(why) => Lock::unavailable(why),
        Fault::Unreachable | Fault::Refused => {
            Lock::unavailable("the system's store did not answer just now")
        }
    })
}

impl System {
    /// Opens the store with its password, through the program of the system that takes one. That program's own word is not
    /// asked for: the store is looked at again.
    fn unlock_with(&self, password: &Secret<String>) -> Result<Unlocked, ProviderError> {
        if !self.keep.takes_password() {
            return Ok(Unlocked::not(
                Outcome::Refused,
                "the system's store takes no secret from here: it asks the person itself",
            ));
        }
        match self.keep.is_locked() {
            Ok(Standing::Open) => return Ok(Unlocked::done(Lock::unlocked())),
            Ok(_) => {}
            Err(fault) => return refused_by(fault),
        }
        let handed = self.keep.open_with(password.expose());
        Ok(match handed.and_then(|()| self.keep.is_still_locked()) {
            Ok(Standing::Open) => Unlocked::done(Lock::unlocked()),
            Ok(_) => Unlocked::not(
                Outcome::Refused,
                "the store is still locked: that is not its password",
            ),
            Err(fault) => return refused_by(fault),
        })
    }

    /// Asks the system to open its store: done when it is open, `Waiting` at once when its window is up, `Locked`
    /// with `needs_person` when nobody is there to answer a window or the store cannot be asked.
    fn unlock_store(&self, request: &Unlocking) -> Result<Unlocked, ProviderError> {
        if let Some(password) = &request.secret {
            return self.unlock_with(password);
        }
        let standing = match self.keep.is_locked() {
            Ok(standing) => standing,
            Err(fault) => return refused_by(fault),
        };
        if standing == Standing::Open {
            return Ok(Unlocked::done(Lock::unlocked()));
        }
        let shut = |why: &str| {
            let mut answer = Unlocked::not(Outcome::Locked, why);
            answer.needs_person = true;
            answer
        };
        if !request.caller.attended {
            return Ok(shut(match standing {
                Standing::NoKeyring => NO_KEYRING,
                Standing::Unknown => BY_USE,
                _ => LOCKED,
            }));
        }
        Ok(match self.keep.request_unlock() {
            Ok(Requested::Open) => Unlocked::done(Lock::unlocked()),
            Ok(Requested::Asked) => Unlocked::not(
                Outcome::Waiting,
                "the system's window is up: the person opens the store there",
            ),
            Ok(Requested::Dismissed) => Unlocked::not(
                Outcome::Refused,
                "the system's window was closed without opening the store",
            ),
            Ok(Requested::ByUse) => shut(if standing == Standing::NoKeyring {
                NO_KEYRING
            } else {
                BY_USE
            }),
            Err(fault) => return refused_by(fault),
        })
    }

    /// The name another program's entry has in the store, for an item id that says one.
    fn name_of_other<'a>(&self, id: &'a str) -> Option<&'a str> {
        id.strip_prefix(others::PREFIX).filter(|_| self.others)
    }

    /// What `id` names: an item of this vault, or what another program keeps where those are told. The revision is that of
    /// an item of this vault.
    fn held(&self, id: &str) -> Result<Option<(Option<u64>, KeptItem)>, Fault> {
        if let Some((head, item)) = self.keep.read(id)? {
            return Ok(Some((Some(head.revision), item)));
        }
        match self.name_of_other(id) {
            Some(name) => Ok(self.keep.other(name)?.map(|item| (None, item))),
            None => Ok(None),
        }
    }

    fn read_item(&self, request: &Reading) -> Result<Read, ProviderError> {
        let found = match self.held(&request.item) {
            Ok(found) => found,
            Err(fault) => {
                let (outcome, why, person) = trouble(fault)?;
                let read = Read::not(outcome, why);
                return Ok(if person {
                    read.needing_a_person()
                } else {
                    read
                });
            }
        };
        Ok(match found {
            Some((Some(_), item)) => item.read(request),
            Some((None, item)) => {
                let mut request = request.clone();
                request.unless_revision = None;
                let mut read = item.read(&request);
                read.revision = None;
                read
            }
            None => Read::not(Outcome::Missing, "no such item"),
        })
    }

    fn list_items(&self, request: &Listing) -> Result<Listed, ProviderError> {
        // Every item sits at the top, so a place beneath it holds none.
        if request.under.as_ref().is_some_and(|under| !under.is_top()) {
            return Ok(Listed::of(Vec::new(), None));
        }
        let ids = match self.keep.ids() {
            Ok(ids) => ids,
            Err(fault) => return not_listed(fault),
        };
        let others = match self.others.then(|| self.keep.others()).transpose() {
            Ok(others) => others.unwrap_or_default(),
            Err(fault) => return not_listed(fault),
        };
        let others: BTreeMap<String, Other> = others
            .into_iter()
            .map(|other| (other.id(), other))
            .collect();
        // An item of this vault goes before another program's entry that would have its id.
        let ids: BTreeSet<&String> = ids.iter().chain(others.keys()).collect();
        let after = request.after.as_deref();
        let infos = ids
            .into_iter()
            .filter(|id| after.is_none_or(|after| id.as_str() > after))
            .filter_map(|id| match self.keep.read(id) {
                Ok(Some((_, item))) => Some(Ok(item.info(id))),
                Ok(None) if others.contains_key(id) => Some(Ok(others[id].info())),
                // Taken away since the names were listed, or not an item this provider wrote.
                Ok(None) | Err(Fault::Damaged(_)) => None,
                Err(fault) => Some(Err(fault)),
            });
        Listed::page(request, infos).or_else(not_listed)
    }

    fn write_item(&self, request: Writing) -> Result<Written, ProviderError> {
        check_write(&request)?;
        if request.item.as_deref().is_some_and(|id| !id_fits(id)) {
            return Err(bad_value("an item's id is too long for the store"));
        }
        let outcome = (|| {
            let _held = self.keep.locked()?;
            let id = match request.item.clone() {
                Some(id) => id,
                None => loop {
                    let id = fresh_id();
                    if self.keep.head(&id)?.is_none() {
                        break id;
                    }
                },
            };
            let before = self.keep.read(&id)?;
            let current = before.as_ref().map(|(head, _)| head.revision);
            if let Some(kept_back) = self.held_back(&id, request.hold.as_ref(), current)? {
                return Ok(kept_back);
            }
            if let Some(conflict) = write_conflict(&request, current) {
                return Ok(conflict);
            }
            let (head, mut item) = match before {
                Some((head, item)) => (Some(head), item),
                None if self.name_of_other(&id).is_some() => {
                    return Ok(Written::not(Outcome::Refused, NOT_OURS, None));
                }
                None => (None, KeptItem::new(0)),
            };
            item.apply(&request, 0);
            let revision = self.keep.store(&id, &item, head)?;
            Ok(Written::done(Some(id), Some(revision.to_string())))
        })();
        settle(outcome, |outcome, why, person| {
            let mut written = Written::not(outcome, why, None);
            written.needs_person = person;
            written
        })
    }

    /// Why the item `id` is not written or removed under `hold`, or under none. The caller holds the service's lock.
    fn held_back(
        &self,
        id: &str,
        hold: Option<&Secret<String>>,
        revision: Option<u64>,
    ) -> Result<Option<Written>, Fault> {
        let holds = self.keep.holds(id)?;
        let kept_back = holds.keeps_from_writing(hold, now_ms());
        Ok(kept_back.map(|(outcome, why)| {
            Written::not(outcome, why, revision.map(|revision| revision.to_string()))
        }))
    }

    fn hold_item(&self, request: &Holding) -> Result<Held, ProviderError> {
        // A request that is not well made is a fault, which the store's own kind of fault cannot say.
        let mut malformed = None;
        let outcome = (|| {
            let _held = self.keep.locked()?;
            let Some((_, item)) = self.keep.read(&request.item)? else {
                if self.name_of_other(&request.item).is_some() {
                    return Ok(Held::not(Outcome::Refused, NOT_OURS));
                }
                return Ok(Held::not(Outcome::Missing, "no such item"));
            };
            let now = now_ms();
            let mut holds = self.keep.holds(&request.item)?;
            let held = match holds.apply(request, item.uses_at_once(), now, || Ok(fresh_id())) {
                Ok(held) => held,
                Err(error) => {
                    malformed = Some(error);
                    return Ok(Held::done());
                }
            };
            if Holds::changed(&request.act, &held) {
                let kept = (!holds.is_empty(now)).then_some(&holds);
                self.keep.store_holds(&request.item, kept)?;
            }
            Ok(held)
        })();
        if let Some(error) = malformed {
            return Err(error);
        }
        settle(outcome, |outcome, why, person| {
            let mut held = Held::not(outcome, why);
            held.needs_person = person;
            held
        })
    }

    fn remove_item(&self, request: &Removing) -> Result<Written, ProviderError> {
        let outcome = (|| {
            let _held = self.keep.locked()?;
            let Some(head) = self.keep.head(&request.item)? else {
                let missing = Written::not(Outcome::Missing, "no such item", None);
                let Some(name) = self.name_of_other(&request.item) else {
                    return Ok(missing);
                };
                if request.expect.is_some() || request.hold.is_some() {
                    let why = "what another program keeps has no revision, and cannot be held";
                    return Ok(Written::not(Outcome::Conflict, why, None));
                }
                return Ok(if self.keep.forget_other(name)? {
                    Written::done(Some(request.item.clone()), None)
                } else {
                    missing
                });
            };
            let hold = request.hold.as_ref();
            if let Some(kept_back) = self.held_back(&request.item, hold, Some(head.revision))? {
                return Ok(kept_back);
            }
            if let Some(conflict) = remove_conflict(request, head.revision) {
                return Ok(conflict);
            }
            self.keep.erase(&request.item, head)?;
            Ok(Written::done(Some(request.item.clone()), None))
        })();
        settle(outcome, |outcome, why, person| {
            let mut written = Written::not(outcome, why, None);
            written.needs_person = person;
            written
        })
    }
}

/// A listing that could not be made, as the store's fault says.
fn not_listed(fault: Fault) -> Result<Listed, ProviderError> {
    let (outcome, why, person) = trouble(fault)?;
    let mut listed = Listed::not(outcome, why);
    listed.needs_person = person;
    Ok(listed)
}

/// An answer, or the outcome a fault of the store reads as.
fn settle<T>(
    done: Result<T, Fault>,
    not: impl FnOnce(Outcome, String, bool) -> T,
) -> Result<T, ProviderError> {
    match done {
        Ok(answer) => Ok(answer),
        Err(fault) => {
            let (outcome, why, person) = trouble(fault)?;
            Ok(not(outcome, why, person))
        }
    }
}

impl SecretProvider for System {
    fn describe(&self) -> Result<ProviderInfo, ProviderError> {
        let mut info = ProviderInfo::new("System store");
        info.description = Some(
            "Items kept in the system's own credential store: Credential Manager, Keychain or Secret Service"
                .to_owned(),
        );
        info.can_list = self.keep.can_list();
        info.can_look = true;
        info.can_write = true;
        // The system locks its store, not this provider: `unlock` asks the system to open it and `lock` is unsupported.
        info.can_lock = true;
        info.can_tell_vaults = true;
        info.can_hold = true;
        Ok(info)
    }

    fn read(&self, request: Reading, _host: &dyn Host) -> Result<Value, ProviderError> {
        self.read_item(&request)?.to_answer()
    }

    fn state(&self, _request: Stating, _host: &dyn Host) -> Result<Lock, ProviderError> {
        // The lock is read first, by a call that never prompts; only a store known to be open, or one that cannot
        // say, is then asked for an entry.
        let standing = match self.keep.is_locked() {
            Ok(standing) => standing,
            Err(fault) => return unfit(fault),
        };
        Ok(match standing {
            Standing::Locked => Lock::locked(LOCKED, self.keep.takes_password()),
            Standing::NoKeyring => Lock::locked(NO_KEYRING, self.keep.takes_password()),
            Standing::Unknown => Lock::unlocked(),
            Standing::Open => match self.keep.probe() {
                Ok(()) => Lock::unlocked(),
                Err(fault) => unfit(fault)?,
            },
        })
    }

    fn unlock(&self, request: Unlocking, _host: &dyn Host) -> Result<Value, ProviderError> {
        self.unlock_store(&request)?.to_answer()
    }

    fn list(&self, request: Listing, _host: &dyn Host) -> Result<Listed, ProviderError> {
        if !self.keep.can_list() {
            return Err(unsupported("this system's store cannot list its entries"));
        }
        self.list_items(&request)
    }

    fn look(&self, request: Looking, _host: &dyn Host) -> Result<Looked, ProviderError> {
        // The entry of another program is looked for by its name: reading it may have the system ask the person.
        if let Some(name) = self.name_of_other(&request.item)
            && matches!(self.keep.head(&request.item), Ok(None))
            && let Ok(others) = self.keep.others()
        {
            return Ok(match others.iter().find(|other| other.name == name) {
                Some(other) => Looked::of(other.info()),
                None => Looked::not(Outcome::Missing, "no such item"),
            });
        }
        Ok(match self.keep.read(&request.item) {
            Ok(Some((_, item))) => Looked::of(item.info(&request.item)),
            Ok(None) => Looked::not(Outcome::Missing, "no such item"),
            Err(fault) => {
                let (outcome, why, person) = trouble(fault)?;
                let mut looked = Looked::not(outcome, why);
                looked.needs_person = person;
                looked
            }
        })
    }

    fn write(&self, request: Writing, _host: &dyn Host) -> Result<Value, ProviderError> {
        self.write_item(request)?.to_answer()
    }

    fn remove(&self, request: Removing, _host: &dyn Host) -> Result<Written, ProviderError> {
        self.remove_item(&request)
    }

    fn hold(&self, request: Holding, _host: &dyn Host) -> Result<Value, ProviderError> {
        self.hold_item(&request)?.to_answer()
    }

    /// One vault, with no `id`: nothing the system says tells this computer's store from another's for certain.
    fn vaults(&self, request: Vaulting, host: &dyn Host) -> Result<Vaulted, ProviderError> {
        let lock = self.state(Stating::new(request.caller), host)?;
        let vault = VaultInfo::new("", lock.state).allowing([
            VaultInfo::READ,
            VaultInfo::USE,
            VaultInfo::ADD,
            VaultInfo::CHANGE,
            VaultInfo::REMOVE,
        ]);
        Ok(Vaulted::of(vec![vault]))
    }
}
