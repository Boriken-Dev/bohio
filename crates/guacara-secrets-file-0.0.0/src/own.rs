//! The instance's own actions: making the file, and adding, changing and removing its passwords.

use guacara_api::error::bad_value;
use guacara_api::guatiao::library::ProviderError;
use guacara_api::guatiao::{FromValue, Schema, Secret};
use guacara_api::{Acted, Acting, ActionInfo, Caller, Outcome};
use guacara_sealed::{Error as SealedError, NewSlot, Place, Sealed, SlotKind, create_within};

use crate::book::Book;
use crate::{FileStore, Opened, RETRIES, State, fault, lock_limit};

/// The action that makes the file, offered while it is not there and `create` is set.
pub const SET_UP: &str = "set_up";
/// The action that adds a password, offered while the file is open.
pub const ADD_PASSWORD: &str = "add_password";
/// The action that changes a password, offered while the file is open.
pub const CHANGE_PASSWORD: &str = "change_password";
/// The action that removes a password, offered while the file is open.
pub const REMOVE_PASSWORD: &str = "remove_password";
/// The label of the password `set_up` makes.
pub const PASSPHRASE: &str = "passphrase";

/// The label of the key slot made for an instance's own key.
pub const KEY: &str = "key";

/// What `set_up` is given.
#[derive(FromValue, Schema)]
#[map(crate = ::guacara_api::guatiao)]
pub(crate) struct SetUp {
    /// The password that opens the file.
    #[schema(
        title = "Password",
        description = "It opens this vault, and nothing else does: if it is lost, so is what is in the vault.",
        format = "new-password"
    )]
    password: Secret<String>,
}

/// What `add_password` is given.
#[derive(FromValue, Schema)]
#[map(crate = ::guacara_api::guatiao)]
pub(crate) struct AddPassword {
    /// The new password's label, which no other slot has (`recovery`, `laptop`).
    #[schema(title = "Label")]
    label: String,
    /// The new password.
    #[schema(title = "Password", format = "new-password")]
    password: Secret<String>,
}

/// What `change_password` is given.
#[derive(FromValue, Schema)]
#[map(crate = ::guacara_api::guatiao)]
pub(crate) struct ChangePassword {
    /// A password that opens the file now; that one is changed.
    #[schema(title = "Current password")]
    current: Secret<String>,
    /// The password it becomes.
    #[schema(title = "New password", format = "new-password")]
    password: Secret<String>,
}

/// What `remove_password` is given.
#[derive(FromValue, Schema)]
#[map(crate = ::guacara_api::guatiao)]
pub(crate) struct RemovePassword {
    /// The label of the password to remove; the last password is never removed.
    #[schema(title = "Label")]
    label: String,
}

fn action(name: &str, title: &str, form: Option<guacara_api::guatiao::Value>) -> ActionInfo {
    let mut action = ActionInfo::default();
    name.clone_into(&mut action.name);
    action.title = Some(title.to_owned());
    action.form = form;
    action
}

/// The actions offered while the file is open.
pub(crate) fn open_actions() -> Vec<ActionInfo> {
    vec![
        action(ADD_PASSWORD, "Add a password", AddPassword::schema().ok()),
        action(
            CHANGE_PASSWORD,
            "Change a password",
            ChangePassword::schema().ok(),
        ),
        action(
            REMOVE_PASSWORD,
            "Remove a password",
            RemovePassword::schema().ok(),
        ),
    ]
}

/// The actions offered while the file is not made.
pub(crate) fn closed_actions() -> Vec<ActionInfo> {
    vec![action(SET_UP, "Make the vault", SetUp::schema().ok())]
}

fn input<T: FromValue>(request: &Acting, what: &'static str) -> Result<T, ProviderError> {
    let input = request.input.as_ref().ok_or_else(|| bad_value(what))?;
    T::from_value(input).map_err(|_| bad_value(what))
}

fn password(secret: &Secret<String>) -> Result<&[u8], ProviderError> {
    let bytes = secret.expose().as_bytes();
    if bytes.is_empty() {
        return Err(bad_value("a password is not empty"));
    }
    Ok(bytes)
}

/// An action that did not happen: how it ended and why.
type Refusal = (Outcome, &'static str);

/// Runs `op` on the open file, reading it again when another writer changed it in between.
fn retried<T>(
    sealed: &mut Sealed,
    mut op: impl FnMut(&mut Sealed) -> Result<Result<T, Refusal>, SealedError>,
) -> Result<Result<T, Refusal>, ProviderError> {
    for _ in 0..RETRIES {
        match op(sealed) {
            Err(SealedError::Changed) => {
                sealed.read().map_err(|error| fault(&error))?;
            }
            Err(error) => return Err(fault(&error)),
            Ok(answer) => return Ok(answer),
        }
    }
    Err(fault(&SealedError::Changed))
}

/// Runs the action `request` names on the open file.
pub(crate) fn act(
    place: Place,
    opened: &mut Opened,
    request: &Acting,
) -> Result<Acted, ProviderError> {
    let sealed = &mut opened.sealed;
    sealed.set_lock_timeout(lock_limit(&request.caller));
    let done = match request.action.as_str() {
        SET_UP => {
            return Ok(Acted::not(
                Outcome::Conflict,
                "the file is already there",
                None,
            ));
        }
        ADD_PASSWORD => {
            let input: AddPassword = input(request, "add_password takes a label and a password")?;
            let new = password(&input.password)?;
            if input.label.is_empty() {
                return Err(bad_value("a label is not empty"));
            }
            retried(sealed, |sealed| {
                if sealed.slots().iter().any(|slot| slot.label == input.label) {
                    return Ok(Err((Outcome::Conflict, "a slot already has that label")));
                }
                sealed.add_password(&input.label, new).map(|_| Ok(()))
            })?
        }
        CHANGE_PASSWORD => {
            let input: ChangePassword = input(
                request,
                "change_password takes the current password and a new one",
            )?;
            let new = password(&input.password)?;
            let opener = guacara_sealed::open(place)
                .and_then(|locked| locked.unlock_password(input.current.expose().as_bytes()));
            let id = match opener {
                Ok(opener) => opener.opened_by(),
                Err(SealedError::Refused) => {
                    return Ok(Acted::not(
                        Outcome::Refused,
                        "the current password does not open the file",
                        None,
                    ));
                }
                Err(error) => return Err(fault(&error)),
            };
            let Some(id) = id else {
                return Ok(Acted::not(
                    Outcome::Refused,
                    "the current password does not open the file",
                    None,
                ));
            };
            retried(sealed, |sealed| sealed.change_password(id, new).map(Ok))?
        }
        REMOVE_PASSWORD => {
            let input: RemovePassword = input(request, "remove_password takes a label")?;
            retried(sealed, |sealed| {
                let slots = sealed.slots();
                let passwords: Vec<_> = slots
                    .iter()
                    .filter(|slot| slot.kind == SlotKind::Password)
                    .collect();
                let Some(slot) = passwords.iter().find(|slot| slot.label == input.label) else {
                    return Ok(Err((Outcome::Missing, "no password has that label")));
                };
                if passwords.len() == 1 {
                    return Ok(Err((
                        Outcome::Refused,
                        "the last password is never removed",
                    )));
                }
                sealed.remove_slot(slot.id).map(Ok)
            })?
        }
        _ => {
            return Err(bad_value(
                "the actions of this provider are set_up, add_password, change_password and remove_password",
            ));
        }
    };
    Ok(match done {
        Ok(()) => Acted::done(None),
        Err((outcome, why)) => Acted::not(outcome, why, None),
    })
}

impl FileStore {
    /// Makes the file's folder where it is missing, its owner's alone where the system has modes.
    fn make_folder(&self) -> Result<(), ProviderError> {
        if self.lent.is_some() {
            return Ok(());
        }
        let Some(folder) = self.path.parent() else {
            return Ok(());
        };
        if folder.as_os_str().is_empty() || folder.is_dir() {
            return Ok(());
        }
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        match builder.create(folder) {
            Err(error) if error.kind() != std::io::ErrorKind::AlreadyExists => {
                Err(fault(&SealedError::Io(error)))
            }
            _ => Ok(()),
        }
    }

    /// Makes the file with the instance's key alone, and opens it. One another writer made meanwhile is opened in place of it.
    pub(crate) fn make_with_key(
        &self,
        state: &mut State,
        caller: &Caller,
    ) -> Result<(), ProviderError> {
        let Some(key) = &self.key else {
            return Ok(());
        };
        self.make_folder()?;
        match create_within(self.place(), NewSlot::key(KEY, key), lock_limit(caller)) {
            Ok(sealed) => {
                state.open = Some(self.opening(sealed));
                Ok(())
            }
            Err(SealedError::Exists) => self.opened(state).map(|_| ()),
            Err(error) => Err(fault(&error)),
        }
    }

    /// Makes the file with one password, and the instance's key when it has one, and opens it.
    pub(crate) fn set_up(
        &self,
        state: &mut State,
        request: &Acting,
    ) -> Result<Acted, ProviderError> {
        let input: SetUp = input(request, "set_up takes a password")?;
        let new = password(&input.password)?;
        self.make_folder()?;
        match create_within(
            self.place(),
            NewSlot::password(PASSPHRASE, new),
            lock_limit(&request.caller),
        ) {
            Ok(mut sealed) => {
                sealed
                    .write(&Book::default().encode()?)
                    .map_err(|error| fault(&error))?;
                if let Some(key) = &self.key {
                    sealed.add_key(KEY, key).map_err(|error| fault(&error))?;
                }
                state.open = Some(self.opening(sealed));
                state.locked_by_hand = false;
                Ok(Acted::done(None))
            }
            Err(SealedError::Exists) => Ok(Acted::not(
                Outcome::Conflict,
                "the file is already there",
                None,
            )),
            Err(error) => Err(fault(&error)),
        }
    }
}
