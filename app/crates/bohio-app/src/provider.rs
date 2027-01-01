//! The core as a guatiao provider.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Duration;

use bohio_app_collection::{
    Choices, Collection, Connection, Contents, Guest, Kind, Record, Resolved, Share, Shared, Shelf,
    Typed, others,
};
use guatiao::library::{Object, ProviderError};
use guatiao::{Provider, Secret};

use crate::app::{self, BohioApp, Error};
use crate::kinds::{self, Core, Session};
use crate::model::{
    Area, Clip, Forms, Found, History, News, Open, Protocols, Reply, Served, Serving, Settings,
    TrustedMachines, VaultActing, VaultAnswer, VaultForm, VaultKeeping, VaultList, VaultLogins,
    VaultProviders, VaultRow, VaultSaving, VaultUnlocking,
};
use crate::saved;
use crate::vault::{VaultError, Vaults};

/// The cores in use, by their settings.
///
/// An app's isolates share no objects, so each builds a provider of its own; those with the same settings must be the
/// same core, or one would never hear of the sessions of another.
static CORES: Mutex<Option<HashMap<Settings, Weak<BohioApp>>>> = Mutex::new(None);

/// Serves [`Core`]. Instances with the same [`Settings`] in one process are one core, which ends with the last of them.
#[derive(Provider)]
#[provider(kinds(Core), id = "bohio_app_core", name = "Bohío", config = Settings)]
pub struct CoreProvider {
    core: Arc<BohioApp>,
}

impl TryFrom<Settings> for CoreProvider {
    type Error = ProviderError;

    fn try_from(settings: Settings) -> Result<Self, ProviderError> {
        let mut cores = CORES.lock().unwrap_or_else(PoisonError::into_inner);
        let cores = cores.get_or_insert_default();
        cores.retain(|_, core| core.strong_count() > 0);
        if let Some(core) = cores.get(&settings).and_then(Weak::upgrade) {
            return Ok(Self { core });
        }
        let core = Arc::new(BohioApp::new(&settings)?);
        cores.insert(settings, Arc::downgrade(&core));
        Ok(Self { core })
    }
}

/// A core of its own, which no settings share.
impl From<BohioApp> for CoreProvider {
    fn from(core: BohioApp) -> Self {
        Self {
            core: Arc::new(core),
        }
    }
}

impl From<Error> for ProviderError {
    fn from(error: Error) -> Self {
        let words = error.to_string();
        match error {
            Error::BadRequest(_) => Self::bad_value(&words),
            Error::NoSession(_) | Error::NoQuestion => Self::not_found(&words),
            Error::NotNow => Self::gone(&words),
            Error::NotAllowed | Error::ViewOnly | Error::Key(_) => Self::refused(&words),
            Error::Busy => Self::busy(&words),
            Error::NoCollection(_) | Error::NotServed(_) => Self::refused(&words),
            Error::Thread(_) => Self::internal(&words),
            Error::Unsupported => Self::unsupported(&words),
        }
    }
}

fn refusal(error: &bohio_app_collection::Error) -> ProviderError {
    use bohio_app_collection::Error;
    let words = error.to_string();
    match error {
        Error::BadRecord(_) | Error::Taken => ProviderError::bad_value(&words),
        Error::NotThere(_) => ProviderError::not_found(&words),
        Error::Changed => ProviderError::busy(&words),
        _ => ProviderError::refused(&words),
    }
}

impl From<VaultError> for ProviderError {
    fn from(error: VaultError) -> Self {
        let words = error.to_string();
        match error {
            VaultError::BadRequest(_) => Self::bad_value(&words),
            VaultError::NotThere(_) => Self::not_found(&words),
            VaultError::Changed(_) => Self::busy(&words),
            VaultError::Refused(_) => Self::refused(&words),
        }
    }
}

impl Core for CoreProvider {
    fn client_id(&self) -> Result<String, ProviderError> {
        Ok(self.core.client_id().to_string())
    }

    fn protocols(&self) -> Result<Protocols, ProviderError> {
        Ok(crate::here::protocols())
    }

    fn open(&self, request: Open) -> Result<u64, ProviderError> {
        Ok(self.core.open(request)?)
    }

    fn open_saved(&self, id: &str) -> Result<u64, ProviderError> {
        Ok(self.core.open_saved(id)?)
    }

    fn open_once(&self, connection: Connection) -> Result<u64, ProviderError> {
        Ok(self.core.open_once(&connection)?)
    }

    fn search(&self, provider: &str, watch: bool) -> Result<u64, ProviderError> {
        Ok(self.core.search(provider, watch)?)
    }

    fn search_saved(&self, id: &str, watch: bool) -> Result<u64, ProviderError> {
        Ok(self.core.search_saved(id, watch)?)
    }

    fn address_with_password(&self, id: &str) -> Result<u64, ProviderError> {
        Ok(self.core.address_with_password(id)?)
    }

    fn take_address(&self, number: u64) -> Result<Secret<String>, ProviderError> {
        Ok(self.core.take_address(number)?)
    }

    fn check(&self, ids: Vec<String>) -> Result<u64, ProviderError> {
        Ok(self.core.check(ids)?)
    }

    fn stop_search(&self, number: u64) -> Result<(), ProviderError> {
        self.core.stop_search(number);
        Ok(())
    }

    fn connection_of(&self, request: Open) -> Result<Connection, ProviderError> {
        Ok(self.core.connection_of(&request)?)
    }

    fn collection(&self) -> Result<Object<dyn kinds::Collection>, ProviderError> {
        Ok(kinds::Collection::into_object(Keeper(Arc::clone(
            self.core.collection()?,
        ))))
    }

    fn vaults(&self) -> Result<Object<dyn kinds::Vaults>, ProviderError> {
        let vaults = Arc::clone(self.core.vaults()?);
        Ok(kinds::Vaults::into_object(Held(vaults)))
    }

    fn serve(&self, how: Serving) -> Result<Served, ProviderError> {
        Ok(self.core.serve(&how)?)
    }

    fn stop_serving(&self) -> Result<(), ProviderError> {
        self.core.stop_serving();
        Ok(())
    }

    fn served(&self) -> Result<Option<Served>, ProviderError> {
        Ok(self.core.served())
    }

    fn share(&self, share: Share) -> Result<(), ProviderError> {
        Ok(self.core.share(&share)?)
    }

    fn news(&self, wait_ms: u32) -> Result<News, ProviderError> {
        Ok(News {
            events: self.core.events(Duration::from_millis(wait_ms.into())),
        })
    }

    fn session(&self, id: u64) -> Result<Object<dyn Session>, ProviderError> {
        Ok(Handle(self.core.session(id)?).into_object())
    }
}

/// A session held by an app.
struct Handle(Arc<app::Session>);

impl Session for Handle {
    fn answer(&self, number: u64, reply: Reply) -> Result<(), ProviderError> {
        Ok(self.0.answer(number, reply)?)
    }

    fn write(&self, data: &[u8]) -> Result<(), ProviderError> {
        Ok(self.0.write(data)?)
    }

    fn resize(&self, columns: u16, rows: u16) -> Result<(), ProviderError> {
        Ok(self.0.resize(columns, rows)?)
    }

    fn send_break(&self) -> Result<(), ProviderError> {
        Ok(self.0.send_break()?)
    }

    fn watch(&self, only: bool) -> Result<(), ProviderError> {
        Ok(self.0.watch(only)?)
    }

    fn output_read(&self, bytes: u32) -> Result<(), ProviderError> {
        self.0
            .output_read(usize::try_from(bytes).unwrap_or(usize::MAX));
        Ok(())
    }

    fn key(&self, keysym: u32, code: u32, down: bool) -> Result<(), ProviderError> {
        Ok(self.0.key(keysym, code, down)?)
    }

    fn pointer(&self, x: i32, y: i32, buttons: u16) -> Result<(), ProviderError> {
        Ok(self.0.pointer(x, y, buttons)?)
    }

    fn set_clipboard(&self, clip: Clip) -> Result<(), ProviderError> {
        Ok(self.0.set_clipboard(clip)?)
    }

    fn ask_clipboard(&self) -> Result<(), ProviderError> {
        Ok(self.0.ask_clipboard()?)
    }

    fn refresh(&self) -> Result<(), ProviderError> {
        Ok(self.0.refresh()?)
    }

    fn resize_screen(&self, width: u32, height: u32) -> Result<(), ProviderError> {
        Ok(self.0.resize_screen(width, height)?)
    }

    fn play_sound(&self, on: bool) -> Result<(), ProviderError> {
        Ok(self.0.play_sound(on)?)
    }

    fn sound(&self, wait_ms: u32) -> Result<crate::model::Sound, ProviderError> {
        Ok(self.0.sound(wait_ms)?)
    }

    fn read_picture(
        &self,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
        stride: u32,
        pixels: &mut [u8],
    ) -> Result<(), ProviderError> {
        let area = Area {
            x,
            y,
            width,
            height,
        };
        Ok(self.0.read_picture(area, stride as usize, pixels)?)
    }

    fn end(&self) -> Result<(), ProviderError> {
        self.0.end();
        Ok(())
    }
}

/// The collection held by an app.
struct Keeper(Arc<Collection>);

impl kinds::Collection for Keeper {
    fn contents(&self) -> Result<Contents, ProviderError> {
        let contents = self.0.contents().map_err(|error| refusal(&error))?;
        Ok(contents.resolved())
    }

    fn changes(&self) -> Result<i64, ProviderError> {
        self.0.changes().map_err(|error| refusal(&error))
    }

    fn save(&self, record: Record, revision: Option<i64>) -> Result<i64, ProviderError> {
        self.0
            .save(&record, revision)
            .map_err(|error| refusal(&error))
    }

    fn remove(&self, kind: Kind, id: &str, with_contents: bool) -> Result<(), ProviderError> {
        self.0
            .remove(kind, id, with_contents)
            .map_err(|error| refusal(&error))
    }

    fn resolve(&self, connection: Connection) -> Result<Resolved, ProviderError> {
        let contents = self.0.contents().map_err(|error| refusal(&error))?;
        Ok(Shelf::from(contents).resolve(&connection))
    }

    fn typed(&self, text: &str) -> Result<Typed, ProviderError> {
        saved::typed(text).map_err(|words| ProviderError::bad_value(&words))
    }

    fn uri(&self, connection: Connection) -> Result<String, ProviderError> {
        self.resolve(connection)?
            .uri()
            .map_err(|words| ProviderError::not_found(&words))
    }

    fn forms(&self) -> Result<Forms, ProviderError> {
        saved::forms().map_err(|words| ProviderError::internal(&words))
    }

    fn history(&self) -> Result<History, ProviderError> {
        let openings = self.0.history().map_err(|error| refusal(&error))?;
        Ok(History { openings })
    }

    fn clear_history(&self) -> Result<(), ProviderError> {
        self.0.clear_history().map_err(|error| refusal(&error))
    }

    fn trusted(&self) -> Result<TrustedMachines, ProviderError> {
        let machines = self.0.all_trusted().map_err(|error| refusal(&error))?;
        Ok(TrustedMachines { machines })
    }

    fn forget(&self, machine: &str) -> Result<(), ProviderError> {
        self.0.forget(machine).map_err(|error| refusal(&error))
    }

    fn shared(&self) -> Result<Shared, ProviderError> {
        self.0.shared().map_err(|error| refusal(&error))
    }

    fn let_in(&self, guest: Guest) -> Result<(), ProviderError> {
        self.0.let_in(&guest).map_err(|error| refusal(&error))
    }

    fn turn_away(&self, id: &str) -> Result<(), ProviderError> {
        self.0.turn_away(id).map_err(|error| refusal(&error))
    }

    fn unshare(&self, id: &str) -> Result<(), ProviderError> {
        self.0.unshare(id).map_err(|error| refusal(&error))
    }

    fn choices(&self) -> Result<Choices, ProviderError> {
        self.0.choices().map_err(|error| refusal(&error))
    }

    fn choose(&self, choices: Choices) -> Result<(), ProviderError> {
        self.0.choose(&choices).map_err(|error| refusal(&error))
    }

    fn location(&self) -> Result<String, ProviderError> {
        Ok(self.0.location().to_owned())
    }

    fn export(&self) -> Result<String, ProviderError> {
        let contents = self.0.contents().map_err(|error| refusal(&error))?;
        others::export(contents).map_err(|words| ProviderError::internal(&words))
    }

    fn look(&self, file: Option<String>) -> Result<Found, ProviderError> {
        match file {
            Some(file) => others::file(file.as_ref()),
            None => others::putty_here(),
        }
        .map_err(|error| ProviderError::bad_value(&error.to_string()))
    }

    fn take(&self, records: Vec<Record>) -> Result<u64, ProviderError> {
        self.0.take(&records).map_err(|error| refusal(&error))
    }
}

/// The vaults held by an app.
struct Held(Arc<Vaults>);

impl kinds::Vaults for Held {
    fn providers(&self) -> Result<VaultProviders, ProviderError> {
        Ok(self.0.providers()?)
    }

    fn list(&self) -> Result<VaultList, ProviderError> {
        Ok(self.0.list()?)
    }

    fn vault(&self, name: &str) -> Result<VaultRow, ProviderError> {
        Ok(self.0.vault(name)?)
    }

    fn settings(&self, name: &str) -> Result<VaultForm, ProviderError> {
        Ok(self.0.settings(name)?)
    }

    fn check(&self, saving: VaultSaving) -> Result<(), ProviderError> {
        Ok(self.0.check(&saving)?)
    }

    fn save(&self, saving: VaultSaving) -> Result<(), ProviderError> {
        Ok(self.0.save(&saving)?)
    }

    fn remove(&self, name: &str, revision: &str, write_whole: bool) -> Result<(), ProviderError> {
        Ok(self.0.remove(name, revision, write_whole)?)
    }

    fn unlock(&self, name: &str, unlocking: VaultUnlocking) -> Result<VaultAnswer, ProviderError> {
        Ok(self.0.unlock(name, unlocking)?)
    }

    fn act(&self, name: &str, acting: VaultActing) -> Result<VaultAnswer, ProviderError> {
        Ok(self.0.act(name, acting)?)
    }

    fn keep(&self, name: &str, keeping: VaultKeeping) -> Result<String, ProviderError> {
        Ok(self.0.keep(name, &keeping)?)
    }

    fn lock(&self, name: &str) -> Result<VaultRow, ProviderError> {
        Ok(self.0.lock(name)?)
    }

    fn outline(&self) -> Result<VaultList, ProviderError> {
        Ok(self.0.outline()?)
    }

    fn logins(&self, name: &str) -> Result<VaultLogins, ProviderError> {
        Ok(self.0.logins(name)?)
    }
}
