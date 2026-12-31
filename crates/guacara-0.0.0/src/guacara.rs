//! The library's front: a [`Guacara`] holds instances built from [`Settings`] and answers every operation.

use alloc::collections::BTreeMap;
use alloc::sync::Arc;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use core::time::Duration;
#[cfg(not(target_family = "wasm"))]
use std::path::Path;
#[cfg(any(
    feature = "installation",
    feature = "share",
    not(target_family = "wasm")
))]
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

use guacara_api::guatiao::library::kind::{KindMismatch, LibraryParts};
use guacara_api::guatiao::library::{Host as LibraryHost, Offer, Registry};
#[cfg(not(target_family = "wasm"))]
use guacara_api::guatiao::library::{LoadReport, Order, ScanRules, SearchPath, scan_path};
use guacara_api::guatiao::schema::{SchemaRef, inline_refs, redact, validate_map};
use guacara_api::guatiao::{Alloc, Map, Secret, Text, TryAsMut, TryAsRef, Value};
use guacara_api::{
    Caller, Host, Outcome, ProviderInfo, Reference, SecretProvider, Stating, VaultInfo, Vaulted,
    Vaulting,
};
use web_time::Instant;

use crate::ask::Asker;
use crate::cache::Cache;
use crate::error::Error;
#[cfg(not(target_family = "wasm"))]
use crate::host::ProcessHost;
use crate::report::{InstanceInfo, ProviderEntry, Report};
use crate::settings::{CacheSettings, InstanceSettings, Settings};
use crate::unlock::Window;

/// What stands for a hidden secret while looking for the places a schema marks sensitive.
const HIDDEN: &str = "\u{1}guacara-hidden";

/// What `visit_sensitive` calls for each sensitive text: its path and the text; a `Some` answer replaces it.
type Visit<'a> = dyn FnMut(&str, &str) -> Result<Option<Secret<String>>, Error> + 'a;

type Clock = Arc<dyn Fn() -> Instant + Send + Sync>;

/// What a program reads its own references in a sensitive setting with.
type SettingsReader = Arc<dyn Fn(&str) -> Result<Secret<String>, String> + Send + Sync>;

pub(crate) struct Slot {
    pub(crate) settings: InstanceSettings,
    built: Mutex<Option<Arc<dyn SecretProvider>>>,
    /// Raised when the instance was removed or replaced on one handle: another may still be using it, and nothing it
    /// reads there is kept.
    gone: AtomicBool,
    /// The secret its `unlock_with` gave last that did not open it, so that it is not sent again and again.
    refused: Mutex<Option<Refused>>,
}

/// A secret that did not open an instance, and what the instance answered to it.
pub(crate) struct Refused {
    pub(crate) secret: Secret<String>,
    pub(crate) outcome: Outcome,
    pub(crate) why: Option<String>,
    pub(crate) needs_person: bool,
}

impl Slot {
    fn new(settings: InstanceSettings) -> Arc<Self> {
        Arc::new(Self {
            settings,
            built: Mutex::new(None),
            gone: AtomicBool::new(false),
            refused: Mutex::new(None),
        })
    }

    pub(crate) fn refused(&self) -> MutexGuard<'_, Option<Refused>> {
        self.refused.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// One way to obtain secrets from many providers.
///
/// Built by [`Guacara::builder`]. Every operation blocks, takes the [`Caller`] that asks, and answers the
/// provider's own model as data: a locked, missing or refused answer is an `Outcome` inside it, and an [`Error`] is
/// for what stopped the library from asking. The library starts no runtime, keeps no process-wide state and never
/// prompts: a person is asked only through the [`Asker`] the host gave, and only for an attended caller.
///
/// Instances are built the first time they are used, because building one may need a secret from another.
///
/// A clone is another handle on the same library: the built instances, their locks and the cache are shared, and each
/// handle has its own asker ([`Guacara::with_asker`]). An instance added, replaced or removed on one handle is not
/// seen by the others, which keep the ones they were cloned with.
#[derive(Clone)]
pub struct Guacara {
    pub(crate) registry: Arc<Mutex<Registry>>,
    /// Those the host shares, looked in after its own.
    lent: Arc<[Arc<Registry>]>,
    /// The ids of the libraries linked in, in the order they were given.
    linked: Arc<[String]>,
    pub(crate) instances: BTreeMap<String, Arc<Slot>>,
    pub(crate) host: Arc<dyn Host>,
    pub(crate) routes: Arc<crate::route::Routes>,
    pub(crate) asker: Option<Arc<dyn Asker>>,
    /// How long a window of the system's is waited for, and who is told.
    pub(crate) window: Option<Arc<Window>>,
    /// Whether a locked instance may be opened for a call.
    pub(crate) unlocks: bool,
    pub(crate) cache: Arc<Cache>,
    pub(crate) cache_settings: CacheSettings,
    pub(crate) clock: Clock,
    settings_reader: Option<SettingsReader>,
    #[cfg(feature = "installation")]
    installation: Option<Arc<crate::installation::Installation>>,
    /// The desktop app that is asked for what is locked here.
    pub(crate) share: Option<Arc<crate::share::Share>>,
    #[cfg(feature = "sign")]
    pub(crate) known_keys: Arc<crate::sign::Known>,
    report: Arc<Report>,
    pub(crate) changes: Changes,
}

/// How many items were written or removed through one library, by any of its handles. A clone counts the same.
#[derive(Debug, Clone, Default)]
pub struct Changes(Arc<AtomicU32>);

impl Changes {
    /// The count now. It only grows (and wraps).
    #[must_use]
    pub fn count(&self) -> u32 {
        self.0.load(Ordering::SeqCst)
    }

    /// Counts one more.
    pub(crate) fn add(&self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

impl core::fmt::Debug for Guacara {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Guacara")
            .field("instances", &self.instances.keys().collect::<Vec<_>>())
            .field("cache", &self.cache_settings.enabled)
            .finish_non_exhaustive()
    }
}

/// A library linked into a program: the function `guatiao::local_providers!` writes, which says what providers it has.
pub type Library = fn(LibraryHost) -> Option<LibraryParts>;

/// Builds a [`Guacara`].
#[must_use]
pub struct Builder {
    registry: Option<Registry>,
    lent: Vec<Arc<Registry>>,
    linked: Vec<(String, Library)>,
    settings: Settings,
    host: Option<Arc<dyn Host>>,
    asker: Option<Arc<dyn Asker>>,
    window: Option<Arc<Window>>,
    clock: Option<Clock>,
    settings_reader: Option<SettingsReader>,
    #[cfg(feature = "installation")]
    installation: Option<PathBuf>,
    #[cfg(feature = "share")]
    share: Option<PathBuf>,
}

impl core::fmt::Debug for Builder {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Builder").finish_non_exhaustive()
    }
}

impl Guacara {
    /// A builder with no settings: no instances, no cache, the default host and no asker.
    pub fn builder() -> Builder {
        Builder {
            registry: None,
            lent: Vec::new(),
            linked: Vec::new(),
            settings: Settings::default(),
            host: None,
            asker: None,
            window: None,
            clock: None,
            settings_reader: None,
            #[cfg(feature = "installation")]
            installation: None,
            #[cfg(feature = "share")]
            share: None,
        }
    }

    /// What loading provider libraries did.
    #[must_use]
    pub fn report(&self) -> &Report {
        &self.report
    }

    /// The count of what is written and removed through this library. A host that shows a list reads it again when the
    /// count moved.
    #[must_use]
    pub fn changes(&self) -> Changes {
        self.changes.clone()
    }

    /// This handle, asking a person through `asker`.
    #[must_use]
    pub fn with_asker(mut self, asker: impl Asker + 'static) -> Self {
        self.asker = Some(Arc::new(asker));
        self
    }

    /// This handle, opening nothing: a locked instance answers `Locked` with `needs_person`, whatever its
    /// `unlock_with` names, whoever could be asked and whether or not the system would show a window.
    #[must_use]
    pub fn without_unlocking(mut self) -> Self {
        self.unlocks = false;
        self
    }

    /// This handle, never asking the desktop app ([`Builder::shares`]).
    #[cfg(feature = "share")]
    #[must_use]
    pub fn without_sharing(mut self) -> Self {
        self.share = None;
        self
    }

    /// Drops what this handle just kept of `name` when another handle removed or replaced it meanwhile.
    pub(crate) fn drop_if_gone(&self, name: &str) {
        if self
            .instances
            .get(name)
            .is_some_and(|slot| slot.gone.load(Ordering::SeqCst))
        {
            self.forget_kept(name);
        }
    }

    fn forget_kept(&self, name: &str) {
        self.cache.forget_instance(name, self.now());
        #[cfg(feature = "sign")]
        self.known_keys.forget_instance(name);
    }

    /// The registries in the order a provider is looked for.
    #[cfg(feature = "routes")]
    pub(crate) fn lent_registries(&self) -> &[Arc<Registry>] {
        &self.lent
    }

    pub(crate) fn registry(&self) -> MutexGuard<'_, Registry> {
        self.registry.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn now(&self) -> Instant {
        (self.clock)()
    }

    /// What the registry offers of the kind: each provider, whether it can run here and, when not, why.
    #[must_use]
    pub fn providers(&self) -> Vec<ProviderEntry> {
        let registry = self.registry();
        let entry = |offer: Offer<dyn SecretProvider>| {
            let why = offer.available().err().map(str::to_owned);
            ProviderEntry {
                id: offer.id().to_owned(),
                name: offer.display_name().to_owned(),
                version: offer.version().to_owned(),
                library: offer.library().map(str::to_owned),
                available: why.is_none(),
                why,
            }
        };
        let mut entries: Vec<ProviderEntry> =
            registry.offers::<dyn SecretProvider>().map(entry).collect();
        let place = |entry: &ProviderEntry| {
            let of = entry.library.as_deref();
            let found = self.linked.iter().position(|id| Some(id.as_str()) == of);
            found.unwrap_or(self.linked.len())
        };
        entries.sort_by_key(place);
        for lent in self.lent.iter() {
            let found = lent.offers::<dyn SecretProvider>().map(entry);
            let hidden = |id: &str| entries.iter().any(|entry| entry.id == id);
            let found: Vec<_> = found.filter(|entry| !hidden(&entry.id)).collect();
            entries.extend(found);
        }
        for (provider, why) in registry.mismatches::<dyn SecretProvider>() {
            entries.push(ProviderEntry {
                id: provider.id().to_owned(),
                name: provider.display_name().to_owned(),
                version: provider.version().to_owned(),
                library: None,
                available: false,
                why: Some(format!("its table does not fit the kind: {why:?}")),
            });
        }
        entries
    }

    #[cfg(feature = "peers")]
    pub(crate) fn names(&self) -> Vec<String> {
        self.instances.keys().cloned().collect()
    }

    /// The configured instances: name, provider, title, whether locked. Never a setting.
    ///
    /// Building an instance may need a secret from another; this never asks a person for it, so an instance that
    /// would need one is listed with the reason instead.
    #[must_use]
    pub fn instances(&self, caller: &Caller) -> Vec<InstanceInfo> {
        let mut caller = caller.clone();
        caller.attended = false;
        self.instances
            .iter()
            .map(|(name, slot)| {
                let mut info = InstanceInfo {
                    name: name.clone(),
                    provider: slot.settings.provider.clone(),
                    title: None,
                    state: None,
                    why: None,
                    unlock_with: slot.settings.unlock_with.as_ref().map(ToString::to_string),
                };
                match self.provider(name, &caller, &mut Vec::new()) {
                    Ok(provider) => {
                        info.title = provider.describe().ok().map(|d| d.title);
                        match provider
                            .state(Stating::new(caller.clone()), &self.lent(name, &caller))
                        {
                            Ok(lock) => {
                                info.state = Some(lock.state);
                                info.why = lock.why;
                            }
                            Err(error) => info.why = Some(Error::fault(name, &error).to_string()),
                        }
                    }
                    Err(error) => info.why = Some(error.to_string()),
                }
                info
            })
            .collect()
    }

    /// The provider of an instance, built on first use. `stack` is the instances being built or unlocked on this
    /// thread, which is how a circle is seen.
    pub(crate) fn provider(
        &self,
        name: &str,
        caller: &Caller,
        stack: &mut Vec<String>,
    ) -> Result<Arc<dyn SecretProvider>, Error> {
        let slot = self
            .instances
            .get(name)
            .ok_or_else(|| Error::UnknownInstance {
                name: name.to_owned(),
            })?;
        if let Some(at) = stack.iter().position(|n| n == name) {
            let mut instances = stack[at..].to_vec();
            instances.push(name.to_owned());
            return Err(Error::Loop { instances });
        }
        let mut built = slot.built.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(provider) = built.as_ref() {
            return Ok(Arc::clone(provider));
        }
        stack.push(name.to_owned());
        let made = self.build(name, &slot.settings, caller, stack);
        stack.pop();
        let provider = made?;
        tracing::debug!(instance = name, provider = %slot.settings.provider, "instance built");
        *built = Some(Arc::clone(&provider));
        Ok(provider)
    }

    fn build(
        &self,
        name: &str,
        config: &InstanceSettings,
        caller: &Caller,
        stack: &mut Vec<String>,
    ) -> Result<Arc<dyn SecretProvider>, Error> {
        let offer = self.offer(name, &config.provider)?;
        let mut settings = config
            .settings
            .clone_in(Alloc::wiping())
            .map(Value::from)
            .map_err(|_| settings_error(name, "the settings could not be copied"))?;
        if let Some(schema) = offer.config_schema() {
            #[cfg(feature = "installation")]
            if let Some(installation) = &self.installation {
                installation.fill(schema, &mut settings);
            }
            visit_sensitive(name, schema, &mut settings, &mut |key, text| {
                let Some(reference) = as_reference(name, key, text)? else {
                    return self.read_setting(name, key, text);
                };
                let read = self.resolve_in(&reference, caller, stack)?;
                if !read.outcome.is_done() {
                    return Err(Error::NotGiven {
                        instance: name.to_owned(),
                        why: format!(
                            "setting {key:?} is read from {:?}, which answered {:?}",
                            reference.instance(),
                            read.outcome
                        ),
                    });
                }
                let field = crate::resolve::field_of(&read, &reference)?;
                Ok(Some(field.value.clone()))
            })?;
        }
        let instance = offer.instantiate(&settings).map_err(|error| {
            let why = match &error {
                guacara_api::guatiao::library::InstantiateError::Invalid(invalid) => {
                    invalid.to_string()
                }
                guacara_api::guatiao::library::InstantiateError::Refused(fault) => {
                    fault.message().to_owned()
                }
                other => format!("{other:?}"),
            };
            settings_error(name, &why)
        })?;
        Ok(Arc::new(instance))
    }

    /// What the program reads for a sensitive setting that is not a `secret:` reference; `None` when it reads none.
    fn read_setting(
        &self,
        instance: &str,
        key: &str,
        text: &str,
    ) -> Result<Option<Secret<String>>, Error> {
        let Some(read) = &self.settings_reader else {
            return Ok(None);
        };
        read(text)
            .map(Some)
            .map_err(|why| settings_error(instance, &format!("setting {key:?}: {why}")))
    }

    /// The provider as the first registry that has it offers it.
    fn offered(&self, provider: &str) -> Option<Result<Offer<dyn SecretProvider>, KindMismatch>> {
        let own = self.registry().offer::<dyn SecretProvider>(provider);
        own.or_else(|| self.lent.iter().find_map(|lent| lent.offer(provider)))
    }

    fn offer(&self, instance: &str, provider: &str) -> Result<Offer<dyn SecretProvider>, Error> {
        let offer = match self.offered(provider) {
            None => {
                return Err(Error::UnknownProvider {
                    instance: instance.to_owned(),
                    provider: provider.to_owned(),
                });
            }
            Some(Err(mismatch)) => {
                return Err(Error::ProviderUnavailable {
                    instance: instance.to_owned(),
                    provider: provider.to_owned(),
                    why: format!("its table does not fit the kind: {mismatch:?}"),
                });
            }
            Some(Ok(offer)) => offer,
        };
        if let Err(why) = offer.available() {
            return Err(Error::ProviderUnavailable {
                instance: instance.to_owned(),
                provider: provider.to_owned(),
                why: why.to_owned(),
            });
        }
        Ok(offer)
    }
}

fn settings_error(instance: &str, why: &str) -> Error {
    Error::Settings {
        instance: instance.to_owned(),
        why: why.to_owned(),
    }
}

/// A sensitive setting's text as a reference: `None` for a text that is not one, an error for one that begins
/// like one and is not.
fn as_reference(instance: &str, key: &str, text: &str) -> Result<Option<Reference>, Error> {
    let Some(rest) = text.strip_prefix(guacara_api::reference::SCHEME) else {
        return Ok(None);
    };
    if !rest.starts_with(':') {
        return Ok(None);
    }
    text.parse::<Reference>().map(Some).map_err(|error| {
        settings_error(
            instance,
            &format!("setting {key:?} begins with `secret:` but is not a reference ({error})"),
        )
    })
}

/// Calls `visit(path, text)` for each text a provider's schema marks sensitive, at any depth; a `Some` answer
/// replaces the text, in wiped memory.
fn visit_sensitive(
    instance: &str,
    schema: &Value,
    settings: &mut Value,
    visit: &mut Visit<'_>,
) -> Result<(), Error> {
    let Ok(inlined) = inline_refs(schema) else {
        return Ok(());
    };
    let Some(reader) = SchemaRef::new(&inlined) else {
        return Ok(());
    };
    let Ok(hidden) = redact(reader, settings, HIDDEN) else {
        return Ok(());
    };
    let mut path = String::new();
    walk(instance, settings, &hidden, &mut path, visit)
}

fn walk(
    instance: &str,
    value: &mut Value,
    hidden: &Value,
    path: &mut String,
    visit: &mut Visit<'_>,
) -> Result<(), Error> {
    if TryAsRef::<str>::try_as_ref(hidden) == Some(HIDDEN) {
        let replacement = match TryAsRef::<str>::try_as_ref(&*value) {
            Some(text) => visit(path, text)?,
            None => None,
        };
        if let Some(new) = replacement {
            let text = Text::new_in(Alloc::wiping(), new.expose())
                .map_err(|_| settings_error(instance, "a secret could not be placed"))?;
            *value = Value::from(text);
        }
        return Ok(());
    }
    if let (Some(map), Some(shown)) = (
        TryAsMut::<Map>::try_as_mut(value),
        TryAsRef::<Map>::try_as_ref(hidden),
    ) {
        for (key, member) in map.iter_mut() {
            if let Some(other) = shown.get(key) {
                let mark = path.len();
                if !path.is_empty() {
                    path.push('.');
                }
                path.push_str(key);
                walk(instance, member, other, path, visit)?;
                path.truncate(mark);
            }
        }
    } else if let (Some(list), Some(shown)) = (
        TryAsMut::<guacara_api::guatiao::List>::try_as_mut(value),
        TryAsRef::<guacara_api::guatiao::List>::try_as_ref(hidden),
    ) {
        for (at, (member, other)) in list.iter_mut().zip(shown.iter()).enumerate() {
            let mark = path.len();
            path.push_str(&format!("[{at}]"));
            walk(instance, member, other, path, visit)?;
            path.truncate(mark);
        }
    }
    Ok(())
}

/// What a sensitive setting that is not a reference is refused with.
fn not_a_reference(instance: &str, key: &str) -> Error {
    settings_error(
        instance,
        &format!(
            "setting {key:?} is sensitive: write a reference to where it is kept \
             (`secret:<instance>/<item>#<field>`), never the secret itself"
        ),
    )
}

impl Guacara {
    /// The schema of a provider's settings as it declares it, `None` for a provider the registry does not offer or
    /// one that declares none. What a form for a new instance is drawn from.
    #[must_use]
    pub fn settings_schema(&self, provider: &str) -> Option<Value> {
        let offer = self.offered(provider)?.ok()?;
        offer
            .config_schema()
            .and_then(|schema| schema.clone_in(Alloc::rust()).ok())
    }

    /// The settings an instance is configured with, as they were given; `None` for an unknown name. They may hold a
    /// secret written in the file: show them only through the provider's schema, redacted.
    #[must_use]
    pub fn instance_settings(&self, instance: &str) -> Option<&InstanceSettings> {
        self.instances.get(instance).map(|slot| &slot.settings)
    }

    /// What an instance's provider says it is and can do, building the instance when it is not built yet.
    ///
    /// # Errors
    ///
    /// The errors of building the instance, and a provider's fault.
    pub fn describe(&self, instance: &str, caller: &Caller) -> Result<ProviderInfo, Error> {
        let provider = self.provider(instance, caller, &mut Vec::new())?;
        provider
            .describe()
            .map_err(|error| Error::fault(instance, &error))
    }

    /// The vaults one instance reaches: itself, named with nothing, or the ones another machine lends it. Nothing is unlocked
    /// for it and nobody is asked. For a provider that does not tell, what `describe` and `state` say.
    ///
    /// # Errors
    ///
    /// [`Error::UnknownInstance`], what building the instance failed with, or the provider's fault.
    pub fn vaults(&self, instance: &str, caller: &Caller) -> Result<Vaulted, Error> {
        let mut caller = caller.clone();
        caller.attended = false;
        let provider = self.provider(instance, &caller, &mut Vec::new())?;
        let fault = |error| Error::fault(instance, &error);
        let info = provider.describe().map_err(fault)?;
        let host = self.lent(instance, &caller);
        if info.can_tell_vaults {
            return provider.vaults(Vaulting::new(caller), &host).map_err(fault);
        }
        let lock = provider.state(Stating::new(caller), &host).map_err(fault)?;
        let writes = [VaultInfo::ADD, VaultInfo::CHANGE, VaultInfo::REMOVE];
        let writes = writes.into_iter().filter(|_| info.can_write);
        let acts = [VaultInfo::READ, VaultInfo::USE].into_iter().chain(writes);
        Ok(Vaulted::of(vec![
            VaultInfo::new("", lock.state).allowing(acts),
        ]))
    }

    /// Whether an instance's items are another machine's: its provider says so, or it cannot be asked.
    #[cfg(feature = "ssh-agent")]
    pub(crate) fn is_relay(&self, instance: &str, caller: &Caller) -> bool {
        self.describe(instance, caller)
            .map_or(true, |info| info.relays)
    }

    /// Whether an instance is kept from peers: its items are another machine's, and its settings do not pass them on.
    #[cfg(feature = "peers")]
    pub(crate) fn is_held_back(&self, instance: &str, caller: &Caller) -> bool {
        let passes_on = |settings: &InstanceSettings| settings.passes_on;
        !self.instance_settings(instance).is_some_and(passes_on) && self.is_relay(instance, caller)
    }

    /// Whether the keys of an instance sign for nobody else: they are another machine's, and are not passed on.
    #[cfg(feature = "ssh-agent")]
    pub(crate) fn holds_back_keys(&self, instance: &str, caller: &Caller) -> bool {
        let passes_on = |settings: &InstanceSettings| settings.passes_on && settings.passes_on_keys;
        !self.instance_settings(instance).is_some_and(passes_on) && self.is_relay(instance, caller)
    }

    /// Whether the settings of an instance let its keys sign with SHA-1.
    pub(crate) fn signs_sha1(&self, instance: &str) -> bool {
        let allowed = |settings: &InstanceSettings| settings.signs_sha1;
        self.instance_settings(instance).is_some_and(allowed)
    }

    /// Checks one instance's settings as [`Guacara::set_instance`] would keep them, without building anything: the
    /// provider is offered and available here, the settings pass its schema, and every setting the schema marks
    /// sensitive is a reference (`secret:<instance>/<item>#<field>`) to another instance, never a value. A program that gave
    /// [`Builder::reads_settings`] has the others read by it instead.
    ///
    /// # Errors
    ///
    /// [`Error::UnknownProvider`], [`Error::ProviderUnavailable`], [`Error::Settings`] naming the key that is
    /// refused (a sensitive one written as a value, a reference that does not parse, one that needs the instance
    /// itself), never its value.
    pub fn check_instance(&self, name: &str, settings: &InstanceSettings) -> Result<(), Error> {
        if name.is_empty() {
            return Err(settings_error(name, "an instance needs a name"));
        }
        if let Some(reference) = &settings.unlock_with
            && reference.instance() == name
        {
            return Err(settings_error(
                name,
                "`unlock_with` names the instance itself",
            ));
        }
        let offer = self.offer(name, &settings.provider)?;
        let schema = offer.config_schema();
        if let Some(route) = &settings.route {
            self.check_way(name, route, schema)?;
        }
        let Some(schema) = schema else {
            return Ok(());
        };
        let mut value = settings
            .settings
            .clone_in(Alloc::wiping())
            .map(Value::from)
            .map_err(|_| settings_error(name, "the settings could not be copied"))?;
        let inlined = inline_refs(schema)
            .map_err(|_| settings_error(name, "the provider's schema could not be read"))?;
        if let Some(reader) = SchemaRef::new(&inlined) {
            validate_map(reader, &value)
                .map_err(|error| settings_error(name, &error.to_string()))?;
        }
        visit_sensitive(
            name,
            schema,
            &mut value,
            &mut |key, text| match as_reference(name, key, text)? {
                None => match self.read_setting(name, key, text)? {
                    Some(_) => Ok(None),
                    None => Err(not_a_reference(name, key)),
                },
                Some(reference) if reference.instance() == name => Err(settings_error(
                    name,
                    &format!("setting {key:?} names the instance itself"),
                )),
                Some(_) => Ok(None),
            },
        )?;
        Ok(())
    }

    /// Adds an instance or replaces the one of that name, after [`Guacara::check_instance`]. The instance is built
    /// on its next use; what the cache held of the old one is dropped, and so is the old one itself, with whatever
    /// unlocked it.
    ///
    /// # Errors
    ///
    /// Those of [`Guacara::check_instance`], and [`Error::Loop`] when the instances would need each other in a
    /// circle; nothing changes then.
    pub fn set_instance(&mut self, name: &str, settings: InstanceSettings) -> Result<(), Error> {
        self.check_instance(name, &settings)?;
        let old = self.instances.insert(name.to_owned(), Slot::new(settings));
        if let Err(error) = self.refuse_circles() {
            match old {
                Some(old) => self.instances.insert(name.to_owned(), old),
                None => self.instances.remove(name),
            };
            return Err(error);
        }
        if let Some(old) = old {
            old.gone.store(true, Ordering::SeqCst);
        }
        self.forget_kept(name);
        Ok(())
    }

    /// Loads the provider libraries at `place`, a folder or a file, into the running library, and answers what that did.
    /// Their providers are offered at once, on every handle; [`Guacara::report`] tells it on this one. The code of a
    /// library runs in this process: load only what is trusted.
    ///
    /// # Errors
    ///
    /// [`Error::Loop`] when the configured instances need each other in a circle through what was loaded, which is then
    /// not offered.
    #[cfg(not(target_family = "wasm"))]
    pub fn load_libraries(&mut self, place: &Path) -> Result<Report, Error> {
        let found = scan(&mut self.registry(), &[place.to_owned()]);
        let keys: Vec<String> = found.loaded.iter().map(|(_, key)| key.clone()).collect();
        if let Err(error) = self.refuse_circles() {
            let mut registry = self.registry();
            for key in &keys {
                let _ = registry.retire(key);
            }
            return Err(error);
        }
        let mut report = Report::default();
        report.absorb(found);
        Arc::make_mut(&mut self.report).join(report.clone());
        Ok(report)
    }

    /// Takes an instance away and answers its settings. An instance whose settings or `unlock_with` name it is
    /// left as it is, and answers [`Error::NotGiven`] when it needs it.
    ///
    /// # Errors
    ///
    /// [`Error::UnknownInstance`] for a name that is not configured.
    pub fn remove_instance(&mut self, name: &str) -> Result<InstanceSettings, Error> {
        let slot = self
            .instances
            .remove(name)
            .ok_or_else(|| Error::UnknownInstance {
                name: name.to_owned(),
            })?;
        slot.gone.store(true, Ordering::SeqCst);
        self.forget_kept(name);
        Ok(slot.settings.clone())
    }
}

impl Builder {
    /// The registry to find providers in. The caller owns what it already holds: libraries it loaded stay. Without
    /// one, an empty registry is made, and the configuration's `libraries` are scanned into it.
    pub fn registry(mut self, registry: Registry) -> Self {
        self.registry = Some(registry);
        self
    }

    /// Looks for providers in `registry` too, after its own and those lent before: for a program that loaded libraries for
    /// itself and goes on using them. Nothing is added to it.
    pub fn lends(mut self, registry: Arc<Registry>) -> Self {
        self.lent.push(registry);
        self
    }

    /// Offers the providers of a library linked into this program, under `name` in the report. The library links none
    /// itself: a provider's crate, or a host over it, writes one with `guatiao::local_providers!`.
    pub fn library(mut self, name: impl Into<String>, library: Library) -> Self {
        self.linked.push((name.into(), library));
        self
    }

    /// [`Builder::library`] for each of `libraries`.
    pub fn libraries<N: Into<String>>(
        mut self,
        libraries: impl IntoIterator<Item = (N, Library)>,
    ) -> Self {
        for (name, library) in libraries {
            self = self.library(name, library);
        }
        self
    }

    /// What to build from.
    pub fn settings(mut self, settings: Settings) -> Self {
        self.settings = settings;
        self
    }

    /// The host lent to every provider call. The default runs programs with `std::process` ([`ProcessHost`]).
    pub fn host(mut self, host: impl Host + 'static) -> Self {
        self.host = Some(Arc::new(host));
        self
    }

    /// How a person is asked. Without one, a locked instance that needs a person answers `Locked` with
    /// `needs_person` and the call returns at once.
    pub fn asker(mut self, asker: impl Asker + 'static) -> Self {
        self.asker = Some(Arc::new(asker));
        self
    }

    /// Waits at most `most` for a window the system shows to open an instance, for an attended caller, after calling `told`
    /// with the instance's name; the call then goes on by itself. The calling thread waits meanwhile. Without this such a
    /// call answers `Waiting` at once, and a later one finds the instance open.
    pub fn waits_for_window(
        mut self,
        most: Duration,
        told: impl Fn(&str) + Send + Sync + 'static,
    ) -> Self {
        self.window = Some(Arc::new(Window {
            most,
            told: Box::new(told),
        }));
        self
    }

    /// Has reads, looks and listings of an instance that is locked here answered by the desktop app of this user, where the
    /// settings say that it answers programs (`serve.programs_in_app`) and the person allowed this one: before
    /// `unlock_with`, the [`Asker`] or a window of the system, and for an attended caller only. The first time, the call
    /// waits while the app asks the person about this program. `identity` is the file with this program's own key, by which
    /// it is known there; it is made when it is not there. Nothing is written this way.
    #[cfg(feature = "share")]
    pub fn shares(mut self, identity: impl Into<PathBuf>) -> Self {
        self.share = Some(identity.into());
        self
    }

    /// Keeps the id this program gives a server that knows its clients by one, in `file`: a UUID, no secret, made there the first
    /// time a provider asks for one ([`guacara_api::SettingUse::InstallationId`]) and given to each instance whose settings have none of
    /// their own. Without this a provider makes one at every start, and its server sees a new device each time.
    #[cfg(feature = "installation")]
    #[cfg_attr(docsrs, doc(cfg(feature = "installation")))]
    pub fn installation(mut self, file: impl Into<PathBuf>) -> Self {
        self.installation = Some(file.into());
        self
    }

    /// How this program reads a sensitive setting that is not a `secret:` reference: what a reference of its own
    /// configuration stands for (a file, a credential), or why it is refused, in words that never hold what was written. It is
    /// called when an instance is built or checked, and what it answers is kept in wiped memory. Without this such a text is
    /// the setting itself.
    pub fn reads_settings(
        mut self,
        read: impl Fn(&str) -> Result<Secret<String>, String> + Send + Sync + 'static,
    ) -> Self {
        self.settings_reader = Some(Arc::new(read));
        self
    }

    /// The clock the cache counts with. For tests of expiry: the default is [`Instant::now`].
    pub fn clock(mut self, clock: impl Fn() -> Instant + Send + Sync + 'static) -> Self {
        self.clock = Some(Arc::new(clock));
        self
    }

    /// Loads the configured libraries, registers the linked providers and checks that no instance needs itself.
    ///
    /// A library that fails to load never fails the build: it is in [`Guacara::report`], and an instance that
    /// names its provider is refused when used.
    ///
    /// # Errors
    ///
    /// [`Error::Loop`] when instances need each other in a circle, through `unlock_with` or through a setting that
    /// is a reference.
    pub fn build(self) -> Result<Guacara, Error> {
        let mut registry = self
            .registry
            .unwrap_or_else(|| Registry::new("guacara", env!("CARGO_PKG_VERSION")));
        let mut report = Report::default();
        let linked = self
            .linked
            .iter()
            .filter_map(|(name, library)| register(&mut registry, &mut report, name, *library))
            .collect();
        #[cfg(not(target_family = "wasm"))]
        if !self.settings.libraries.is_empty() {
            report.absorb(scan(&mut registry, &self.settings.libraries));
        }
        let instances = self
            .settings
            .instances
            .into_iter()
            .map(|(name, settings)| (name, Slot::new(settings)))
            .collect();
        let guacara = Guacara {
            registry: Arc::new(Mutex::new(registry)),
            lent: self.lent.into(),
            linked,
            instances,
            host: self.host.unwrap_or_else(default_host),
            routes: Arc::new(crate::route::Routes::new(self.settings.routes)),
            asker: self.asker,
            window: self.window,
            unlocks: true,
            cache: Arc::default(),
            cache_settings: self.settings.cache,
            clock: self.clock.unwrap_or_else(|| Arc::new(Instant::now)),
            settings_reader: self.settings_reader,
            #[cfg(feature = "installation")]
            installation: self
                .installation
                .map(|file| Arc::new(crate::installation::Installation::new(file))),
            #[cfg(feature = "share")]
            share: self
                .share
                .and_then(|identity| crate::share::Share::new(identity, &self.settings.serve))
                .map(Arc::new),
            #[cfg(not(feature = "share"))]
            share: None,
            #[cfg(feature = "sign")]
            known_keys: Arc::default(),
            report: Arc::new(report),
            changes: Changes::default(),
        };
        guacara.refuse_circles()?;
        Ok(guacara)
    }
}

/// The host of a program that lends none of its own.
#[cfg(not(target_family = "wasm"))]
fn default_host() -> Arc<dyn Host> {
    Arc::new(ProcessHost)
}

/// Where there is no system to run a program on, a program that lends no host has one that offers nothing.
#[cfg(target_family = "wasm")]
fn default_host() -> Arc<dyn Host> {
    struct Nothing;
    impl Host for Nothing {
        fn run(
            &self,
            _: guacara_api::Run,
        ) -> Result<Value, guacara_api::guatiao::library::ProviderError> {
            Err(guacara_api::error::unsupported("no program runs here"))
        }
    }
    Arc::new(Nothing)
}

/// Loads the libraries at `places`, each a folder or a file, that declare the kind of a provider of secrets, or of a route.
#[cfg(not(target_family = "wasm"))]
fn scan(registry: &mut Registry, places: &[PathBuf]) -> LoadReport {
    let mut path = SearchPath::new();
    for place in places {
        path.push(place.clone());
    }
    let secrets = <dyn SecretProvider as guacara_api::guatiao::library::Kind>::NAME;
    let mut scan = |rules: &[String]| {
        let rules = ScanRules::parse(rules).unwrap_or_default();
        scan_path(registry, &path, Order::Ascending, &rules)
    };
    #[allow(unused_mut)]
    let mut report = scan(&[format!("kind={secrets}")]);
    #[cfg(feature = "routes")]
    {
        let route = crate::route::KIND;
        let routes = scan(&[format!("kind={route}"), format!("!kind={secrets}")]);
        let loaded = |file: &Path| routes.loaded.iter().any(|(each, _)| each == file);
        report.skipped.retain(|(file, _)| !loaded(file));
        report.loaded.extend(routes.loaded);
        report.failed.extend(routes.failed);
    }
    report
}

/// Registers a linked library and answers its id, or says in the report that it was skipped or failed.
fn register(
    registry: &mut Registry,
    report: &mut Report,
    name: &str,
    library: Library,
) -> Option<String> {
    use guacara_api::guatiao::library::Loading;
    match registry.register_local(name, library) {
        Ok(Loading::Loaded(loaded)) => return Some(loaded.id.clone()),
        Ok(Loading::Skipped(why)) => report.skipped(&format!("<{name}>"), &why),
        Err(error) => report.failed.push(crate::report::Line {
            source: format!("<{name}>"),
            what: error.to_string(),
        }),
    }
    None
}

impl Guacara {
    /// The instances each instance needs, and an error when they close a circle.
    pub(crate) fn refuse_circles(&self) -> Result<(), Error> {
        let mut needs: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        for (name, slot) in &self.instances {
            let mut wanted = Vec::new();
            if let Some(reference) = &slot.settings.unlock_with {
                wanted.push(reference.instance().to_owned());
            }
            if let Some(route) = &slot.settings.route {
                wanted.extend(self.needs_of_route(route));
            }
            if let Ok(offer) = self.offer(name, &slot.settings.provider)
                && let Some(schema) = offer.config_schema()
                && let Ok(copy) = slot.settings.settings.clone_in(Alloc::rust())
            {
                let mut settings = Value::from(copy);
                visit_sensitive(name, schema, &mut settings, &mut |key, text| {
                    if let Ok(Some(reference)) = as_reference(name, key, text) {
                        wanted.push(reference.instance().to_owned());
                    }
                    Ok(None)
                })?;
            }
            needs.insert(name, wanted);
        }
        // Depth-first from each instance; `path` is the chain being followed.
        fn follow<'a>(
            at: &'a str,
            needs: &'a BTreeMap<&str, Vec<String>>,
            path: &mut Vec<&'a str>,
            done: &mut Vec<&'a str>,
        ) -> Option<Vec<String>> {
            if let Some(start) = path.iter().position(|n| *n == at) {
                let mut circle: Vec<String> =
                    path[start..].iter().map(|n| (*n).to_owned()).collect();
                circle.push(at.to_owned());
                return Some(circle);
            }
            if done.contains(&at) {
                return None;
            }
            path.push(at);
            for next in needs.get(at).into_iter().flatten() {
                if let Some(circle) = follow(next, needs, path, done) {
                    return Some(circle);
                }
            }
            path.pop();
            done.push(at);
            None
        }
        let mut done = Vec::new();
        for name in needs.keys() {
            if let Some(instances) = follow(name, &needs, &mut Vec::new(), &mut done) {
                return Err(Error::Loop { instances });
            }
        }
        Ok(())
    }
}
