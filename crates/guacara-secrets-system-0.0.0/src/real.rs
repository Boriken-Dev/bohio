//! The system's own store, through `keyring-core` and the store of the operating system this is built for.

use alloc::sync::Arc;
use core::fmt;
use core::time::Duration;
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use keyring_core::{CredentialStore, Entry, Error as KeyError};
use zeroize::Zeroizing;

use crate::others::Other;
use crate::platform::Native;
use crate::vault::{Fault, Requested, Standing, Vault};

/// The variable that makes every call answer unavailable instead of opening the real store: a host's test harness
/// sets it so no test reaches a person's credentials.
pub const NO_REAL_STORE: &str = "GUACARA_NO_REAL_STORE";

/// How many times a call is made again after the platform failed it, and how long to wait between.
const RETRIES: u32 = 3;
const PAUSE: Duration = Duration::from_millis(150);
/// How long one call to the store may take where a call can wait on a bus, once it is known the store is open.
const CALL_LIMIT: Duration = Duration::from_secs(30);

/// The store this process opened, and the one call being made on it: Credential Manager answers "no such
/// credential" for an entry that is there when two threads call it at once, so one call goes at a time.
static STORE: Mutex<Option<Arc<CredentialStore>>> = Mutex::new(None);

/// The store of the operating system this is built for, under one service.
pub(crate) struct Real {
    /// The service as the store sees it: percent-encoded, so it holds no `.`.
    service: String,
    /// Set when this instance must not open the store at all, and why.
    refusal: Option<&'static str>,
    /// What this instance has learned of the system's store, and the window it asked for.
    native: Native,
}

impl fmt::Debug for Real {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Real")
            .field("service", &self.service)
            .finish_non_exhaustive()
    }
}

impl Real {
    /// The store, opened on the first call.
    pub(crate) fn new(service: &str) -> Self {
        Self {
            service: service.to_owned(),
            refusal: None,
            native: Native::new(),
        }
    }

    /// A store that is never opened: every call answers unavailable with `why`.
    pub(crate) fn refusing(service: &str, why: &'static str) -> Self {
        Self {
            service: service.to_owned(),
            refusal: Some(why),
            native: Native::new(),
        }
    }

    /// Nothing forbids opening the store: this instance is not a refusing one and the variable is not set.
    fn allowed(&self) -> Result<(), Fault> {
        if let Some(why) = self.refusal {
            return Err(Fault::Unavailable(why.to_owned()));
        }
        if std::env::var_os(NO_REAL_STORE).is_some_and(|value| value == "1") {
            return Err(Fault::Unavailable(format!(
                "the system's store is not opened: {NO_REAL_STORE} is set"
            )));
        }
        Ok(())
    }

    /// Runs `call` on the opened store, one call at a time, after checking nothing forbids opening it and that the
    /// store is not locked or missing, which a call would wait on.
    fn with_store<T: Send + 'static>(
        &self,
        call: impl Fn(&Arc<CredentialStore>) -> Result<T, KeyError> + Send + 'static,
    ) -> Result<T, Fault> {
        self.allowed()?;
        self.native.before_call()?;
        let mut held: MutexGuard<'_, Option<Arc<CredentialStore>>> =
            STORE.lock().unwrap_or_else(PoisonError::into_inner);
        if held.is_none() {
            *held = Some(self.native.limited(CALL_LIMIT, open)??);
        }
        let Some(store) = held.as_ref().map(Arc::clone) else {
            return Err(Fault::Unreachable);
        };
        self.native
            .limited(CALL_LIMIT, move || retrying(&store, &call))?
    }
}

/// `call` on `store`, again after a failure of the platform.
fn retrying<T>(
    store: &Arc<CredentialStore>,
    call: &impl Fn(&Arc<CredentialStore>) -> Result<T, KeyError>,
) -> Result<T, Fault> {
    let mut tried = 0;
    loop {
        match call(store) {
            Ok(done) => return Ok(done),
            Err(error)
                if tried < RETRIES
                    && matches!(error, KeyError::PlatformFailure(_))
                    && matches!(fault_of(&error), Fault::Unreachable) =>
            {
                tried += 1;
                std::thread::sleep(PAUSE);
            }
            Err(error) => return Err(fault_of(&error)),
        }
    }
}

/// The entry `user` of `service`.
fn entry(store: &Arc<CredentialStore>, service: &str, user: &str) -> Result<Entry, KeyError> {
    // Windows would keep an entry for the whole enterprise by default; this one stays on this machine.
    let modifiers: HashMap<&str, &str> = if cfg!(windows) {
        HashMap::from([("persistence", "local")])
    } else {
        HashMap::new()
    };
    store.build(service, user, Some(&modifiers))
}

/// Every entry of the store that is not of `service`, with the name to ask for it by. One the store gives no such name is left out.
fn entries_of_others(
    store: &Arc<CredentialStore>,
    service: &str,
) -> Result<Vec<(Other, Entry)>, KeyError> {
    let found = store.search(&HashMap::new())?;
    let named = found.into_iter().filter_map(|entry| {
        let specifiers = entry.get_specifiers();
        if specifiers.as_ref().is_some_and(|(of, _)| of == service) {
            return None;
        }
        // Credential Manager names an entry by its target and tells the user apart; elsewhere the two are its name.
        let mut attributes = if cfg!(windows) {
            entry.get_attributes().unwrap_or_default()
        } else {
            HashMap::new()
        };
        let (name, user) = match (attributes.remove("target_name"), specifiers) {
            (Some(target), _) => (target, attributes.remove("username")),
            (None, Some((of, user))) => (format!("{of}/{user}"), Some(user)),
            (None, None) => return None,
        };
        let fits = !name.is_empty() && !name.chars().any(char::is_control);
        let user = user.filter(|user| !user.is_empty());
        fits.then_some((Other { name, user }, entry))
    });
    Ok(named.collect())
}

fn entry_of_another(
    store: &Arc<CredentialStore>,
    service: &str,
    name: &str,
) -> Result<Option<Entry>, KeyError> {
    let mut entries = entries_of_others(store, service)?.into_iter();
    Ok(entries.find_map(|(other, entry)| (other.name == name).then_some(entry)))
}

/// The store of the system, once, for this process.
fn open() -> Result<Arc<CredentialStore>, Fault> {
    #[cfg(windows)]
    let opened = windows_native_keyring_store::Store::new();
    #[cfg(target_os = "macos")]
    let opened = apple_native_keyring_store::keychain::Store::new();
    #[cfg(all(
        unix,
        not(any(target_os = "macos", target_os = "ios", target_os = "android"))
    ))]
    let opened = zbus_secret_service_keyring_store::Store::new();
    #[cfg(any(windows, all(unix, not(any(target_os = "ios", target_os = "android")))))]
    {
        opened
            .map(|store| store as Arc<CredentialStore>)
            .map_err(|error| match fault_of(&error) {
                Fault::Locked => Fault::Locked,
                _ => Fault::Unavailable("the system's store did not open".to_owned()),
            })
    }
    #[cfg(not(any(windows, all(unix, not(any(target_os = "ios", target_os = "android"))))))]
    {
        Err(Fault::Unavailable(
            "this system has no store this provider knows".to_owned(),
        ))
    }
}

/// What a failure of the Keychain says of the person at the screen, passed on by the store crate as a failure of the
/// platform. Of a locked keychain it is `errSecInteractionNotAllowed` where the session has no window to show, and where the
/// system did ask, `errSecUserCanceled` for a window closed and `errSecAuthFailed` for another password.
#[cfg(target_os = "macos")]
fn of_the_person(error: &KeyError) -> Option<Fault> {
    let KeyError::PlatformFailure(inner) = error else {
        return None;
    };
    match inner
        .downcast_ref::<security_framework::base::Error>()?
        .code()
    {
        INTERACTION_NOT_ALLOWED => Some(Fault::Locked),
        USER_CANCELED | AUTH_FAILED => Some(Fault::Dismissed),
        _ => None,
    }
}

/// Only the Keychain asks the person inside a call.
#[cfg(not(target_os = "macos"))]
fn of_the_person(_: &KeyError) -> Option<Fault> {
    None
}

#[cfg(target_os = "macos")]
const INTERACTION_NOT_ALLOWED: i32 = -25308;
#[cfg(target_os = "macos")]
const USER_CANCELED: i32 = -128;
#[cfg(target_os = "macos")]
const AUTH_FAILED: i32 = -25293;

fn fault_of(error: &KeyError) -> Fault {
    if let Some(fault) = of_the_person(error) {
        return fault;
    }
    match error {
        KeyError::NoStorageAccess(_) => Fault::Locked,
        KeyError::TooLong(..) | KeyError::Invalid(..) => Fault::Refused,
        KeyError::NotSupportedByStore(_) => {
            Fault::Unavailable("the system's store does not do that".to_owned())
        }
        KeyError::BadEncoding(_) => Fault::Damaged("an entry of the store is not bytes"),
        _ => Fault::Unreachable,
    }
}

impl Vault for Real {
    fn get(&self, user: &str) -> Result<Option<Zeroizing<Vec<u8>>>, Fault> {
        let (service, user) = (self.service.clone(), user.to_owned());
        self.with_store(
            move |store| match entry(store, &service, &user)?.get_secret() {
                Ok(bytes) => Ok(Some(Zeroizing::new(bytes))),
                Err(KeyError::NoEntry) => Ok(None),
                Err(error) => Err(error),
            },
        )
    }

    fn set(&self, user: &str, bytes: &[u8]) -> Result<(), Fault> {
        let (service, user) = (self.service.clone(), user.to_owned());
        let bytes = Zeroizing::new(bytes.to_vec());
        self.with_store(move |store| entry(store, &service, &user)?.set_secret(&bytes))
    }

    fn delete(&self, user: &str) -> Result<(), Fault> {
        let (service, user) = (self.service.clone(), user.to_owned());
        self.with_store(
            move |store| match entry(store, &service, &user)?.delete_credential() {
                Ok(()) | Err(KeyError::NoEntry) => Ok(()),
                Err(error) => Err(error),
            },
        )
    }

    fn can_list(&self) -> bool {
        cfg!(any(
            windows,
            target_os = "macos",
            all(unix, not(any(target_os = "ios", target_os = "android")))
        ))
    }

    fn users(&self) -> Result<Vec<String>, Fault> {
        let service = self.service.clone();
        let pattern = format!(r"\.{service}$");
        self.with_store(move |store| {
            let spec: HashMap<&str, &str> = if cfg!(windows) {
                HashMap::from([("pattern", pattern.as_str())])
            } else {
                HashMap::from([("service", service.as_str())])
            };
            let found = store.search(&spec)?;
            Ok(found
                .iter()
                .filter_map(Entry::get_specifiers)
                .filter(|(found, _)| *found == service)
                .map(|(_, user)| user)
                .collect::<Vec<String>>())
        })
    }

    fn others(&self) -> Result<Vec<Other>, Fault> {
        let service = self.service.clone();
        self.with_store(move |store| {
            Ok(entries_of_others(store, &service)?
                .into_iter()
                .map(|(other, _)| other)
                .collect())
        })
    }

    fn other(&self, name: &str) -> Result<Option<Zeroizing<Vec<u8>>>, Fault> {
        let (service, name) = (self.service.clone(), name.to_owned());
        self.with_store(move |store| {
            let Some(entry) = entry_of_another(store, &service, &name)? else {
                return Ok(None);
            };
            match entry.get_secret() {
                Ok(bytes) => Ok(Some(Zeroizing::new(bytes))),
                Err(KeyError::NoEntry) => Ok(None),
                Err(error) => Err(error),
            }
        })
    }

    fn forget_other(&self, name: &str) -> Result<bool, Fault> {
        let (service, name) = (self.service.clone(), name.to_owned());
        self.with_store(move |store| {
            let Some(entry) = entry_of_another(store, &service, &name)? else {
                return Ok(false);
            };
            match entry.delete_credential() {
                Ok(()) => Ok(true),
                Err(KeyError::NoEntry) => Ok(false),
                Err(error) => Err(error),
            }
        })
    }

    fn is_locked(&self) -> Result<Standing, Fault> {
        self.allowed()?;
        self.native.is_locked()
    }

    fn request_unlock(&self) -> Result<Requested, Fault> {
        self.allowed()?;
        self.native.request_unlock()
    }

    fn takes_password(&self) -> bool {
        self.allowed().is_ok() && self.native.takes_password()
    }

    fn open_with(&self, password: &str) -> Result<(), Fault> {
        self.allowed()?;
        self.native.open_with(password)
    }

    fn look_again(&self) {
        self.native.look_again();
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn a_keychain_that_asked_the_person_or_could_not_is_not_tried_again() {
        let refused = KeyError::PlatformFailure(Box::new(
            security_framework::base::Error::from_code(INTERACTION_NOT_ALLOWED),
        ));
        assert_eq!(fault_of(&refused), Fault::Locked);
        let other =
            KeyError::PlatformFailure(Box::new(security_framework::base::Error::from_code(-34018)));
        assert_eq!(fault_of(&other), Fault::Unreachable);
        for code in [USER_CANCELED, AUTH_FAILED] {
            let told = KeyError::PlatformFailure(Box::new(
                security_framework::base::Error::from_code(code),
            ));
            assert_eq!(fault_of(&told), Fault::Dismissed);
        }
    }
}
