//! How a node reaches the system it is for: sources, the providers behind them, and which source serves each capability.
//!
//! A **capability** (terminal, desktop, power, media) is a `guatiao` kind of `bohio-api`. A **source** is a configured
//! instance of a provider; `[source.<name>]` in `bohio.cfg` builds one, `[access]` lists the sources of each capability
//! (the first is the default), and an embedder adds its own with [`Sources::with_terminal`] and its siblings. `native`,
//! this node's own terminal and screen, is a provider like any other, registered with `register_local`.
//!
//! The engines never name a provider: `shell::serve` asks [`Sources::terminal`], `gui` asks [`Sources::desktop`], and a
//! request reaches a source only after the engine has decided the peer's grant.

#[path = "desktop.rs"]
mod desktop;
#[path = "plugins.rs"]
mod plugins;
#[path = "program.rs"]
mod program;
#[cfg_attr(feature = "programs", path = "programs.rs")]
#[cfg_attr(not(feature = "programs"), path = "programs_off.rs")]
mod programs;
#[path = "value.rs"]
pub(in crate::access) mod value;

use super::{NATIVE_ID, native};

#[cfg(feature = "guacara")]
pub(crate) use plugins::load_vault_providers;
pub use plugins::{Library, LibraryState, Report as ProvidersReport};
pub use program::{Program, ProgramState};
use programs::Programs;
#[cfg(feature = "guacara")]
pub(crate) use value::from_table;

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::{Duration, Instant};

use bohio_api::guatiao::library::{InstantiateError, KindMismatch, Registry};
use bohio_api::guatiao::{ToValue, Value};
use bohio_api::{DesktopSource, ExecSource, FilesSource, MediaSource, PowerSource, TerminalSource};
use bohio_proto::info::SourceEntry;
use bohio_proto::{ErrorBody, ErrorCode};

pub use desktop::KindDesktop;

use crate::config::{AccessConfig, NATIVE, SourceTable, SourceTables};
use crate::secret::{self, NoSecrets, Secret, SecretResolver};

/// Calls `$apply!(field)` once for the table of each capability, in the order `info` lists them.
macro_rules! each_table {
    ($apply:ident) => {
        $apply!(terminal);
        $apply!(desktop);
        $apply!(power);
        $apply!(media);
        $apply!(exec);
        $apply!(files);
    };
}

/// What a source gives a node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[non_exhaustive]
pub enum Capability {
    /// A console.
    Terminal,
    /// A screen with input.
    Desktop,
    /// The system's power.
    Power,
    /// Virtual media.
    Media,
    /// Processes.
    Exec,
    /// Files.
    Files,
}

impl Capability {
    /// Every capability, in the order `info` lists them.
    pub const ALL: [Self; 6] = [
        Self::Terminal,
        Self::Desktop,
        Self::Power,
        Self::Media,
        Self::Exec,
        Self::Files,
    ];

    /// The name `[access]` and `info` use.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Terminal => "terminal",
            Self::Desktop => "desktop",
            Self::Power => "power",
            Self::Media => "media",
            Self::Exec => "exec",
            Self::Files => "fs",
        }
    }
}

/// One configured source of a capability: the instance, and whether it is still the one the node was configured with.
pub struct Source<K: ?Sized> {
    name: Arc<str>,
    instance: Arc<K>,
    retired: Arc<AtomicBool>,
    embedded: bool,
}

impl<K: ?Sized> Clone for Source<K> {
    fn clone(&self) -> Self {
        Self {
            name: Arc::clone(&self.name),
            instance: Arc::clone(&self.instance),
            retired: Arc::clone(&self.retired),
            embedded: self.embedded,
        }
    }
}

impl<K: ?Sized> core::fmt::Debug for Source<K> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Source")
            .field("name", &self.name)
            .field("retired", &self.retired.load(Ordering::Relaxed))
            .finish_non_exhaustive()
    }
}

impl<K: ?Sized> Source<K> {
    fn new(name: &str, instance: Arc<K>, embedded: bool) -> Self {
        Self {
            name: Arc::from(name),
            instance,
            retired: Arc::new(AtomicBool::new(false)),
            embedded,
        }
    }

    /// The instance, shared: what a call that may outlive its stream holds.
    #[must_use]
    pub fn arc(&self) -> Arc<K> {
        Arc::clone(&self.instance)
    }

    /// The name `[source.<name>]` gave it.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The provider's instance.
    #[must_use]
    pub fn get(&self) -> &K {
        &self.instance
    }

    /// Whether this is still the instance the node serves: a reconfiguration that changed the source's table retires it,
    /// and what runs on a retired one ends `unavailable`.
    #[must_use]
    pub fn is_current(&self) -> bool {
        !self.retired.load(Ordering::Acquire)
    }
}

/// The sources left out for want of a secret resolver, each with what its provider serves: `[access]` may name one.
type Waiting = BTreeMap<String, Vec<Capability>>;

/// The sources of one capability, and the order `[access]` gave them.
struct Table<K: ?Sized> {
    by_name: BTreeMap<String, Source<K>>,
    order: Vec<String>,
}

impl<K: ?Sized> Table<K> {
    fn empty() -> Self {
        Self {
            by_name: BTreeMap::new(),
            order: Vec::new(),
        }
    }

    fn pick(&self, capability: Capability, name: Option<&str>) -> Result<Source<K>, ErrorBody> {
        let chosen = match name {
            Some(name) => name,
            None => self.order.first().map(String::as_str).ok_or_else(|| {
                ErrorBody::new(
                    ErrorCode::Unsupported,
                    format!(
                        "this node serves no {} ([access] {})",
                        capability.name(),
                        capability.name()
                    ),
                )
            })?,
        };
        self.by_name.get(chosen).cloned().ok_or_else(|| {
            ErrorBody::new(
                ErrorCode::NotFound,
                format!("this node has no {} source of that name", capability.name()),
            )
        })
    }

    fn retire_all(&self) {
        for source in self.by_name.values() {
            source.retired.store(true, Ordering::Release);
        }
    }
}

/// The secrets of a source by setting, each with the reference it was read by.
type Values = BTreeMap<String, (String, Secret)>;

/// What a source's references gave when they were last read.
struct Read {
    /// When they were asked for.
    at: Instant,
    values: Values,
}

struct State {
    terminal: Table<dyn TerminalSource>,
    desktop: Table<dyn DesktopSource>,
    power: Table<dyn PowerSource>,
    media: Table<dyn MediaSource>,
    exec: Table<dyn ExecSource>,
    files: Table<dyn FilesSource>,
    /// The `[source.*]` tables these sources were built from, to tell which a reconfiguration changed.
    tables: SourceTables,
    /// What the references of each source gave; a source without one is not here.
    read: BTreeMap<String, Read>,
}

impl State {
    /// The names of the sources serving `capability`, the default first.
    const fn order(&self, capability: Capability) -> &Vec<String> {
        match capability {
            Capability::Terminal => &self.terminal.order,
            Capability::Desktop => &self.desktop.order,
            Capability::Power => &self.power.order,
            Capability::Media => &self.media.order,
            Capability::Exec => &self.exec.order,
            Capability::Files => &self.files.order,
        }
    }

    fn order_mut(&mut self, capability: Capability) -> &mut Vec<String> {
        match capability {
            Capability::Terminal => &mut self.terminal.order,
            Capability::Desktop => &mut self.desktop.order,
            Capability::Power => &mut self.power.order,
            Capability::Media => &mut self.media.order,
            Capability::Exec => &mut self.exec.order,
            Capability::Files => &mut self.files.order,
        }
    }

    fn empty() -> Self {
        Self {
            terminal: Table::empty(),
            desktop: Table::empty(),
            power: Table::empty(),
            media: Table::empty(),
            exec: Table::empty(),
            files: Table::empty(),
            tables: SourceTables::new(),
            read: BTreeMap::new(),
        }
    }
}

/// The sources of a node. One registry lives as long as anything it offered.
pub struct Sources {
    registry: Mutex<Registry>,
    state: RwLock<State>,
    /// Reads the references a sensitive setting holds, and the most bytes one may be (`[secrets] max_bytes`).
    secrets: Mutex<(Arc<dyn SecretResolver>, usize)>,
    /// How long a secret that was read is used before an opening reads it again (`[secrets] keep`).
    keep: Mutex<Duration>,
    /// Sources whose settings hold a secret reference are left out until a resolver is given.
    deferring: AtomicBool,
    /// `[secrets] allow_literal`: a sensitive setting may hold the secret itself.
    literal: AtomicBool,
    /// The configuration the sources were last built from, to build them again when a resolver arrives.
    last: Mutex<Option<(SourceTables, AccessConfig)>>,
    /// What loading `[providers] paths` did.
    libraries: Mutex<ProvidersReport>,
    /// The provider programs `[[providers.program]]` named.
    programs: Mutex<Arc<Programs>>,
}

/// What a sensitive setting's reference is turned into when a source is built.
enum Resolve<'a> {
    /// The reference's shape is checked and nothing is read: a configuration is validated before anything is opened.
    Shape(bool),
    /// A source with a secret reference is left out: the node has no resolver yet.
    Defer(bool),
    /// The reference is read.
    With(&'a dyn SecretResolver, usize, bool),
}

impl Resolve<'_> {
    /// Whether a sensitive setting may hold the secret itself (`[secrets] allow_literal`).
    const fn literal(&self) -> bool {
        match self {
            Self::Shape(literal) | Self::Defer(literal) | Self::With(_, _, literal) => *literal,
        }
    }
}

impl core::fmt::Debug for Sources {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Sources").finish_non_exhaustive()
    }
}

/// A refusal of a configuration: the key, as written in the file, and what is wrong with it.
pub type Refusal = (String, String);

impl Default for Sources {
    /// Today's node: the `native` source for terminal and desktop, files and processes served.
    fn default() -> Self {
        Self::from_config(&SourceTables::new(), &AccessConfig::default())
            .unwrap_or_else(|_| Self::bare())
    }
}

impl Sources {
    /// No source at all, not even `native`.
    fn bare() -> Self {
        Self {
            registry: Mutex::new(builtin_registry()),
            state: RwLock::new(State::empty()),
            secrets: Mutex::new((
                Arc::new(NoSecrets),
                crate::config::SecretsConfig::default().max_bytes,
            )),
            keep: Mutex::new(Duration::ZERO),
            deferring: AtomicBool::new(false),
            literal: AtomicBool::new(false),
            last: Mutex::new(None),
            libraries: Mutex::new(ProvidersReport::default()),
            programs: Mutex::new(Arc::default()),
        }
    }

    /// Leaves out the sources whose settings hold a secret reference until [`Sources::set_secrets`] gives a resolver:
    /// what a node does when it is built, before its owner has said how references are read.
    pub fn defer_secrets(&self) {
        self.deferring.store(true, Ordering::Release);
    }

    /// Reads the references of sensitive settings with `resolver`, at most `max_bytes` each, and builds the sources that
    /// were left out for want of one.
    ///
    /// They are read again whenever something is opened on the source ([`Sources::set_secret_keep`]): one that gives another
    /// secret serves what is opened from then on, one that can no longer be read refuses the opening, and what already runs
    /// goes on either way.
    ///
    /// # Errors
    ///
    /// As [`Sources::from_config`]: a reference the resolver refuses is the key's refusal (`source.<name>.<key>`), never
    /// quoting the secret.
    pub fn set_secrets(
        &self,
        resolver: Arc<dyn SecretResolver>,
        max_bytes: usize,
    ) -> Result<(), Refusal> {
        *self.secrets.lock().unwrap_or_else(PoisonError::into_inner) = (resolver, max_bytes);
        self.deferring.store(false, Ordering::Release);
        let last = self
            .last
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        match last {
            Some((source, access)) => self.reconfigure(&source, &access),
            None => Ok(()),
        }
    }

    /// Lets a sensitive setting hold the secret itself (`[secrets] allow_literal`); it is refused otherwise.
    pub fn set_allow_literal(&self, allow: bool) {
        self.literal.store(allow, Ordering::Release);
    }

    /// The most bytes of one secret, `[secrets] max_bytes`.
    pub fn set_secret_limit(&self, max_bytes: usize) {
        self.secrets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .1 = max_bytes;
    }

    /// How long a secret that was read is used before an opening reads its reference again, `[secrets] keep`. Zero reads it at
    /// every opening.
    pub fn set_secret_keep(&self, keep: Duration) {
        *self.keep.lock().unwrap_or_else(PoisonError::into_inner) = keep;
    }

    /// Sources with no source at all, not even `native`, and the built-in providers registered: add a provider with
    /// [`Sources::register_library`], then build from a configuration with [`Sources::reconfigure`].
    #[must_use]
    pub fn unconfigured() -> Self {
        Self::bare()
    }

    /// Registers a library the host links (`guatiao::local_providers!` writes its `library`) so `[source.<name>]` can name
    /// its providers, as a provider the node was built with.
    ///
    /// # Errors
    ///
    /// Why the registry refused it (an id already taken).
    pub fn register_library<'a, L: Into<bohio_api::guatiao::library::LocalLibrary<'a>>>(
        &self,
        name: &str,
        describe: impl FnOnce(bohio_api::guatiao::library::Host) -> Option<L>,
    ) -> Result<(), String> {
        let mut registry = self.registry.lock().unwrap_or_else(PoisonError::into_inner);
        registry
            .register_local(name, describe)
            .map(drop)
            .map_err(|error| error.to_string())
    }

    /// Maps the provider libraries `config` names into the registry, so `[source.<name>]` can name their providers, and
    /// remembers what became of each ([`Sources::libraries`]). Nothing loads when `paths` is empty. One library failing does
    /// not stop the others, and a provider id a built-in already holds stays the built-in's.
    ///
    /// A library runs as this process's account once mapped, and stays mapped for as long as the registry lives.
    pub fn load_libraries(&self, config: &crate::config::ProvidersConfig) -> ProvidersReport {
        let mut registry = self.registry.lock().unwrap_or_else(PoisonError::into_inner);
        let (report, hosted) = plugins::load(&mut registry, config);
        let programs = Programs::start(&mut registry, config, &hosted);
        drop(registry);
        *self
            .libraries
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = report;
        *self.programs.lock().unwrap_or_else(PoisonError::into_inner) = Arc::new(programs);
        self.libraries()
    }

    /// What loading `[providers] paths` did, as the node started.
    #[must_use]
    pub fn libraries(&self) -> ProvidersReport {
        let mut report = self
            .libraries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let programs = Arc::clone(&self.programs.lock().unwrap_or_else(PoisonError::into_inner));
        report.programs = programs.report();
        // A library run in a process of its own is reported as the library it is, with how its host fares now.
        for (index, program) in programs.hosted_report() {
            if let Some(library) = report.libraries.get_mut(index) {
                library.state = match program.state {
                    ProgramState::Running => LibraryState::Loaded,
                    ProgramState::Failed => LibraryState::Failed,
                };
                library.detail = format!("in a process of its own: {}", program.detail);
            }
        }
        report
    }

    /// Starts again the provider programs that exited and may be, and builds the sources that name what they offer anew,
    /// since the instances of the old run answer `gone`. A lookup of a source asks for it first.
    fn revive(&self) {
        let programs = Arc::clone(&self.programs.lock().unwrap_or_else(PoisonError::into_inner));
        let offered = programs.restart(&self.registry);
        if offered.is_empty() {
            return;
        }
        let last = self
            .last
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let Some((source, access)) = last else {
            return;
        };
        let names: Vec<String> = source
            .iter()
            .filter(|(_, table)| {
                table
                    .provider
                    .as_deref()
                    .is_some_and(|provider| offered.iter().any(|id| id == provider))
            })
            .map(|(name, _)| name.clone())
            .collect();
        if names.is_empty() {
            return;
        }
        let (resolver, max) = {
            let held = self.secrets.lock().unwrap_or_else(PoisonError::into_inner);
            (Arc::clone(&held.0), held.1)
        };
        let literal = self.literal.load(Ordering::Acquire);
        let mode = if self.deferring.load(Ordering::Acquire) {
            Resolve::Defer(literal)
        } else {
            Resolve::With(resolver.as_ref(), max, literal)
        };
        if let Err((key, message)) = self.apply(&source, &access, &mode, &names) {
            tracing::warn!(
                "a restarted provider program's sources could not be built again: {key} {message}"
            );
        }
    }

    /// The sources `source` and `access` describe, with `native` always among them.
    ///
    /// # Errors
    ///
    /// The key and the reason: an unknown provider (the known ones are listed), a key the provider's schema does not
    /// declare or a value it does not accept (`source.<name>.<key>`), `native` declared with another provider, an
    /// `[access]` list naming a source that does not exist or does not serve that capability.
    pub fn from_config(source: &SourceTables, access: &AccessConfig) -> Result<Self, Refusal> {
        let this = Self::bare();
        this.reconfigure(source, access)?;
        Ok(this)
    }

    /// Builds the sources again from `source` and `access`: a source whose table did not change keeps its instance (and
    /// whatever runs on it), one whose table changed is built anew and the old instance is retired, so what runs on it
    /// ends `unavailable` ("the source was reconfigured"). A library already mapped stays mapped. Sources an embedder
    /// added are kept. Nothing changes when the configuration is refused.
    ///
    /// # Errors
    ///
    /// As [`Sources::from_config`].
    pub fn reconfigure(&self, source: &SourceTables, access: &AccessConfig) -> Result<(), Refusal> {
        let (resolver, max) = {
            let held = self.secrets.lock().unwrap_or_else(PoisonError::into_inner);
            (Arc::clone(&held.0), held.1)
        };
        let literal = self.literal.load(Ordering::Acquire);
        let mode = if self.deferring.load(Ordering::Acquire) {
            Resolve::Defer(literal)
        } else {
            Resolve::With(resolver.as_ref(), max, literal)
        };
        self.apply(source, access, &mode, &[])?;
        *self.last.lock().unwrap_or_else(PoisonError::into_inner) =
            Some((source.clone(), access.clone()));
        Ok(())
    }

    /// Builds the sources, reading references as `mode` says.
    fn apply(
        &self,
        source: &SourceTables,
        access: &AccessConfig,
        mode: &Resolve<'_>,
        rebuild: &[String],
    ) -> Result<(), Refusal> {
        let registry = self.registry.lock().unwrap_or_else(PoisonError::into_inner);
        let old = self.state.read().unwrap_or_else(PoisonError::into_inner);
        let mut fresh = State::empty();
        let mut waiting = Waiting::new();
        let mut tables = source.clone();
        tables.entry(NATIVE.to_owned()).or_default();
        for (name, table) in &tables {
            if old.tables.get(name) == Some(table) && !rebuild.contains(name) {
                // The same table: the same instances, and what runs on them goes on.
                macro_rules! kept {
                    ($field:ident) => {
                        keep(&old.$field, &mut fresh.$field, name)
                    };
                }
                each_table!(kept);
                if let Some(read) = old.read.get(name) {
                    let (at, values) = (read.at, read.values.clone());
                    fresh.read.insert(name.clone(), Read { at, values });
                }
                continue;
            }
            let at = Instant::now();
            let mut values = Values::new();
            let waits = build(&registry, name, table, &mut fresh, mode, &mut values)?;
            if !values.is_empty() {
                fresh.read.insert(name.clone(), Read { at, values });
            }
            if !waits.is_empty() {
                waiting.insert(name.clone(), waits);
            }
        }
        // What an embedder added stays.
        macro_rules! embedded {
            ($field:ident) => {
                for (name, held) in &old.$field.by_name {
                    if held.embedded {
                        fresh.$field.by_name.insert(name.clone(), held.clone());
                    }
                }
            };
        }
        each_table!(embedded);
        macro_rules! ordered {
            ($field:ident, $capability:ident, $names:expr) => {
                fresh.$field.order = order_of(
                    Capability::$capability,
                    $names,
                    &fresh.$field.by_name,
                    &waiting,
                )?;
            };
        }
        ordered!(terminal, Terminal, &access.terminals());
        ordered!(desktop, Desktop, &access.desktops());
        ordered!(power, Power, &access.power);
        ordered!(media, Media, &access.media);
        ordered!(exec, Exec, &access.execs());
        ordered!(files, Files, &access.filesystems());
        // A source left out for want of a secret resolver is built, not kept, when one arrives.
        for name in waiting.keys() {
            tables.remove(name);
        }
        fresh.tables = tables;
        drop(old);
        let mut state = self.state.write().unwrap_or_else(PoisonError::into_inner);
        let previous = std::mem::replace(&mut *state, fresh);
        drop(state);
        // An instance that is not in the new state is retired; one that is, is not.
        let now = self.state_ref();
        macro_rules! retired {
            ($field:ident) => {
                retire_missing(&previous.$field, &now, |state| &state.$field)
            };
        }
        each_table!(retired);
        Ok(())
    }

    fn state_ref(&self) -> std::sync::RwLockReadGuard<'_, State> {
        self.state.read().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes over what `other` holds: its sources, their order and, where one of them needs a secret, the way it reads them. The handle stays the same, so
    /// what already holds it (the node's grants, its desktop state) sees the new sources.
    pub(crate) fn absorb(&self, other: Sources) {
        let mut theirs = other.state.write().unwrap_or_else(PoisonError::into_inner);
        let taken = std::mem::replace(&mut *theirs, State::empty());
        drop(theirs);
        if !taken.read.is_empty() {
            let held = other.secrets.lock().unwrap_or_else(PoisonError::into_inner);
            let reader = Arc::clone(&held.0);
            drop(held);
            self.secrets
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .0 = reader;
            self.deferring.store(false, Ordering::Release);
        }
        let mut ours = self.state_mut();
        let previous = std::mem::replace(&mut *ours, taken);
        drop(ours);
        let now = self.state_ref();
        macro_rules! retired {
            ($field:ident) => {
                retire_missing(&previous.$field, &now, |state| &state.$field)
            };
        }
        each_table!(retired);
        drop(now);
        let registry = std::mem::replace(
            &mut *other
                .registry
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
            builtin_registry(),
        );
        *self.registry.lock().unwrap_or_else(PoisonError::into_inner) = registry;
        let libraries = std::mem::take(
            &mut *other
                .libraries
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        *self
            .libraries
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = libraries;
        let last = other
            .last
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        *self.last.lock().unwrap_or_else(PoisonError::into_inner) = last;
    }

    /// Whether `grant` reaches the source `name`: each capability's default, or one the grant's `sources` names.
    #[must_use]
    pub fn permits(&self, grant: &crate::policy::Grant, name: &str) -> bool {
        grant.permits_source(name) || self.default_names().iter().any(|default| default == name)
    }

    /// The names of each capability's default source, which a peer reaches without being named.
    pub(crate) fn default_names(&self) -> Vec<String> {
        let state = self.state_ref();
        Capability::ALL
            .into_iter()
            .filter_map(|capability| state.order(capability).first())
            .cloned()
            .collect()
    }

    /// Sets which sources serve `capability`, the first being the default. A name no source has is ignored here and refused
    /// by [`Sources::from_config`].
    #[must_use]
    pub fn with_access<'a>(
        self,
        capability: Capability,
        names: impl IntoIterator<Item = &'a str>,
    ) -> Self {
        let names: Vec<String> = names.into_iter().map(str::to_owned).collect();
        {
            *self.state_mut().order_mut(capability) = names;
        }
        self
    }

    /// Makes `name` the default of `capability`, keeping the others after it.
    pub(crate) fn make_default(&self, capability: Capability, name: &str) {
        let mut state = self.state_mut();
        let order = state.order_mut(capability);
        order.retain(|held| held != name);
        order.insert(0, name.to_owned());
    }

    fn state_mut(&self) -> std::sync::RwLockWriteGuard<'_, State> {
        self.state.write().unwrap_or_else(PoisonError::into_inner)
    }

    /// The source `name` of `table`, or its default one, for something to be opened on it: for a peer with `grant` when there is
    /// one, and with its secrets as they are now.
    fn opening<K: ?Sized>(
        &self,
        capability: Capability,
        name: Option<&str>,
        grant: Option<&crate::policy::Grant>,
        table: impl Fn(&State) -> &Table<K>,
    ) -> Result<Source<K>, ErrorBody> {
        self.revive();
        let found = table(&self.state_ref()).pick(capability, name)?;
        // Decided before anything is read: a peer that may not use the source makes nobody look its secrets up.
        if grant.is_some_and(|grant| !self.permits(grant, found.name())) {
            let what = match capability {
                Capability::Files => "files",
                other => other.name(),
            };
            return Err(ErrorBody::new(
                ErrorCode::Denied,
                format!("this peer may not use that {what} source"),
            ));
        }
        if found.embedded || !self.renew(found.name())? {
            return Ok(found);
        }
        table(&self.state_ref()).pick(capability, Some(found.name()))
    }

    /// Reads the secrets of the source `name` again, and makes the source anew when one is another now. What runs on it goes on
    /// with the instance it has. Answers whether the source was made anew.
    fn renew(&self, name: &str) -> Result<bool, ErrorBody> {
        let keep = *self.keep.lock().unwrap_or_else(PoisonError::into_inner);
        let held = match self.state_ref().read.get(name) {
            Some(read) if keep.is_zero() || read.at.elapsed() >= keep => read.values.clone(),
            _ => return Ok(false),
        };
        let (resolver, max) = {
            let held = self.secrets.lock().unwrap_or_else(PoisonError::into_inner);
            (Arc::clone(&held.0), held.1)
        };
        // No lock is held while a store answers: it may be on another machine.
        let at = Instant::now();
        let mut values = Values::new();
        for (key, (reference, _)) in held {
            let read = resolver.resolve(&reference, max).map_err(|error| {
                tracing::warn!("nothing is opened on a source: source.{name}.{key} {error}");
                ErrorBody::new(
                    ErrorCode::Unavailable,
                    format!("the secret of source.{name}.{key} cannot be read"),
                )
            })?;
            values.insert(key, (reference, read));
        }
        // Held to the end, as by whatever else makes sources.
        let registry = self.registry.lock().unwrap_or_else(PoisonError::into_inner);
        let table = {
            let mut state = self.state_mut();
            let same_references = |read: &Read| {
                read.values.len() == values.len()
                    && read.values.iter().all(|(key, (reference, _))| {
                        values.get(key).is_some_and(|(other, _)| other == reference)
                    })
            };
            let Some(read) = state.read.get_mut(name) else {
                return Ok(true);
            };
            // Somebody else read them later than this, or the source was configured anew.
            if read.at > at || !same_references(read) {
                return Ok(true);
            }
            if read.values == values {
                read.at = at;
                return Ok(false);
            }
            state.tables.get(name).cloned().unwrap_or_default()
        };
        let mut fresh = State::empty();
        let mode = Resolve::With(resolver.as_ref(), max, self.literal.load(Ordering::Acquire));
        build(&registry, name, &table, &mut fresh, &mode, &mut values).map_err(
            |(key, message)| {
                tracing::warn!("nothing is opened on a source: {key} {message}");
                ErrorBody::new(
                    ErrorCode::Unavailable,
                    format!("source.{name} cannot be made with the secrets it has now"),
                )
            },
        )?;
        let mut state = self.state_mut();
        // The mark of retirement stays the same one, so that a later configuration also ends what runs on the old instance.
        macro_rules! renewed {
            ($field:ident) => {
                if let Some(source) = fresh.$field.by_name.remove(name)
                    && let Some(held) = state.$field.by_name.get_mut(name)
                    && !held.embedded
                {
                    held.instance = source.instance;
                }
            };
        }
        each_table!(renewed);
        state.read.insert(name.to_owned(), Read { at, values });
        Ok(true)
    }

    /// The names of the sources serving `capability`, the default first.
    #[must_use]
    pub fn names(&self, capability: Capability) -> Vec<String> {
        self.state_ref().order(capability).clone()
    }

    /// Whether the terminal source a peer with `grant` would open as `name` is one that `wanted` holds for, as it was last made:
    /// nothing is opened and no secret is read.
    pub(crate) fn terminal_is(
        &self,
        grant: &crate::policy::Grant,
        name: Option<&str>,
        wanted: impl Fn(&bohio_api::SourceInfo) -> bool,
    ) -> bool {
        self.revive();
        let found = self.state_ref().terminal.pick(Capability::Terminal, name);
        found.is_ok_and(|source| {
            self.permits(grant, source.name())
                && source
                    .get()
                    .describe()
                    .is_ok_and(|described| wanted(&described))
        })
    }

    /// What `info` says of the sources `grant` reaches: each source's name, provider, whether it is the default, and its
    /// `describe`, asked now. Only a peer holding `info` is told, only of a capability whose permission it also holds
    /// (`shell`, `gui.view` or `gui.input`, `power`, `media`, `exec`, `fs.read` or `fs.write`), and a source that cannot
    /// describe itself is listed unavailable with that as the reason. The sources' lock is not held while they describe.
    #[must_use]
    pub fn info(&self, grant: &crate::policy::Grant) -> bohio_proto::info::AccessInfo {
        use crate::policy::Permission;
        type Picked<K> = Vec<(usize, String, Source<K>)>;
        fn picked<K: ?Sized>(
            table: &Table<K>,
            grant: &crate::policy::Grant,
            held: bool,
        ) -> Picked<K> {
            if !held {
                return Vec::new();
            }
            table
                .order
                .iter()
                .enumerate()
                .filter(|(_, name)| grant.permits_source(name))
                .filter_map(|(at, name)| {
                    table
                        .by_name
                        .get(name)
                        .map(|source| (at, name.clone(), source.clone()))
                })
                .collect()
        }
        fn entries<K: ?Sized>(
            picked: Picked<K>,
            describe: impl Fn(
                &K,
            ) -> Result<
                bohio_api::SourceInfo,
                bohio_api::guatiao::library::ProviderError,
            >,
        ) -> Vec<SourceEntry> {
            picked
                .into_iter()
                .map(|(at, name, source)| {
                    let info = describe(source.get()).unwrap_or_else(|error| {
                        bohio_api::SourceInfo::default().unavailable(error.message())
                    });
                    let mut entry = SourceEntry::default();
                    entry.name = name;
                    entry.provider = info.provider;
                    entry.default = at == 0;
                    entry.available = info.available;
                    entry.reason = info.reason;
                    entry.offers = info.offers;
                    entry.lacks = info.lacks;
                    entry
                })
                .collect()
        }
        let holds = |permission| grant.allows(permission);
        let (terminal, desktop, power, media, exec, fs) = {
            let state = self.state_ref();
            (
                picked(&state.terminal, grant, holds(Permission::Shell)),
                picked(
                    &state.desktop,
                    grant,
                    holds(Permission::GuiView) || holds(Permission::GuiInput),
                ),
                picked(&state.power, grant, holds(Permission::Power)),
                picked(&state.media, grant, holds(Permission::Media)),
                picked(&state.exec, grant, holds(Permission::Exec)),
                picked(
                    &state.files,
                    grant,
                    holds(Permission::FsRead) || holds(Permission::FsWrite),
                ),
            )
        };
        let mut access = bohio_proto::info::AccessInfo::default();
        access.terminal = entries(terminal, |source| source.describe());
        access.desktop = entries(desktop, |source| source.describe());
        access.power = entries(power, |source| source.describe());
        access.media = entries(media, |source| source.describe());
        access.exec = entries(exec, |source| source.describe());
        access.fs = entries(fs, |source| source.describe());
        access
    }

    /// Ends every instance: what runs on them ends `unavailable`. A node that stops calls it.
    pub fn retire(&self) {
        let state = self.state_ref();
        macro_rules! retire {
            ($field:ident) => {
                state.$field.retire_all()
            };
        }
        each_table!(retire);
    }
}

/// Writes `<kind>` and `<kind>_for` for each capability: the source to open something on.
macro_rules! openings {
    ($(($field:ident, $source:ident, $capability:ident, $for:ident, $what:literal)),+ $(,)?) => {
        impl Sources {
            $(
                #[doc = concat!("The ", $what, " source `name`, or the default one when `None`, to open something on now.")]
                ///
                /// # Errors
                ///
                #[doc = concat!("`unsupported` when the node serves no ", $what, ", `not_found` for a name it has no such source of, `unavailable`")]
                /// when a secret of the source can no longer be read.
                pub fn $field(&self, name: Option<&str>) -> Result<Source<dyn $source>, ErrorBody> {
                    self.opening(Capability::$capability, name, None, |state| &state.$field)
                }

                #[doc = concat!("As [`Sources::", stringify!($field), "`], for a peer with `grant`: `denied` when it does not reach the source.")]
                pub fn $for(
                    &self,
                    grant: &crate::policy::Grant,
                    name: Option<&str>,
                ) -> Result<Source<dyn $source>, ErrorBody> {
                    self.opening(Capability::$capability, name, Some(grant), |state| &state.$field)
                }
            )+
        }
    };
}

openings! {
    (terminal, TerminalSource, Terminal, terminal_for, "terminal"),
    (desktop, DesktopSource, Desktop, desktop_for, "desktop"),
    (power, PowerSource, Power, power_for, "power"),
    (media, MediaSource, Media, media_for, "media"),
    (exec, ExecSource, Exec, exec_for, "exec"),
    (files, FilesSource, Files, files_for, "files"),
}

/// Writes `with_<kind>` and `add_<kind>` for each kind of source an embedder may add: one pair for every capability.
macro_rules! embedder_sources {
    ($(($field:ident, $source:ident, $with:ident, $add:ident, $what:literal)),+ $(,)?) => {
        impl Sources {
            $(
                #[doc = concat!("Adds ", $what, " source of the embedder's own, as `name`. It is not a default until [`Sources::with_access`] says so.")]
                #[must_use]
                pub fn $with(self, name: &str, source: Arc<dyn $source>) -> Self {
                    self.$add(name, source);
                    self
                }

                #[doc = concat!("As [`Sources::", stringify!($with), "`], on sources already shared.")]
                pub fn $add(&self, name: &str, source: Arc<dyn $source>) {
                    self.state_mut()
                        .$field
                        .by_name
                        .insert(name.to_owned(), Source::new(name, source, true));
                }
            )+
        }
    };
}

embedder_sources! {
    (terminal, TerminalSource, with_terminal, add_terminal, "a terminal"),
    (desktop, DesktopSource, with_desktop, add_desktop, "a desktop"),
    (power, PowerSource, with_power, add_power, "a power"),
    (media, MediaSource, with_media, add_media, "a media"),
    (exec, ExecSource, with_exec, add_exec, "an exec"),
    (files, FilesSource, with_files, add_files, "a files"),
}

fn keep<K: ?Sized>(old: &Table<K>, fresh: &mut Table<K>, name: &str) {
    if let Some(held) = old.by_name.get(name) {
        fresh.by_name.insert(name.to_owned(), held.clone());
    }
}

/// Retires what `previous` held that the node does not serve any more.
fn retire_missing<K: ?Sized>(
    previous: &Table<K>,
    state: &State,
    table: impl Fn(&State) -> &Table<K>,
) {
    let now = table(state);
    for (name, held) in &previous.by_name {
        let same = now
            .by_name
            .get(name)
            .is_some_and(|current| Arc::ptr_eq(&current.retired, &held.retired));
        if !same {
            held.retired.store(true, Ordering::Release);
        }
    }
}

fn order_of<K: ?Sized>(
    capability: Capability,
    names: &[String],
    held: &BTreeMap<String, Source<K>>,
    waiting: &Waiting,
) -> Result<Vec<String>, Refusal> {
    // A name that waits keeps its place, so that no other source is the default in the meantime.
    for name in names {
        let waits = waiting
            .get(name)
            .is_some_and(|serves| serves.contains(&capability));
        if !held.contains_key(name) && !waits {
            return Err((
                format!("access.{}", capability.name()),
                format!(
                    "names `{name}`, which is no source serving {} (a `[source.{name}]` table whose provider offers it)",
                    capability.name()
                ),
            ));
        }
    }
    Ok(names.to_vec())
}

/// The registry every node starts with: its built-in providers, registered the way a loaded one is found.
fn builtin_registry() -> Registry {
    let mut registry = Registry::new("bohio", env!("CARGO_PKG_VERSION"));
    registry
        .register_local("bohio-native", native::library)
        .expect("the native provider registers");
    #[cfg(feature = "serial")]
    registry
        .register_local("bohio-serial", bohio_serial::library)
        .expect("the serial provider registers");
    #[cfg(feature = "ssh")]
    registry
        .register_local("bohio-ssh", bohio_ssh::library)
        .expect("the ssh provider registers");
    #[cfg(feature = "smb")]
    registry
        .register_local("bohio-smb", bohio_smb::library)
        .expect("the smb provider registers");
    #[cfg(feature = "winrm")]
    registry
        .register_local("bohio-winrm", bohio_winrm::library)
        .expect("the winrm provider registers");
    #[cfg(feature = "nt")]
    registry
        .register_local("bohio-nt", bohio_nt::library)
        .expect("the nt provider registers");
    registry
}

/// Builds `[source.<name>]` into `into`, one instance for each kind the provider serves. Answers the capabilities it left
/// out for want of a secret resolver: none when the source is built. A secret in `values` is used as it is, and one that is
/// read is put there.
fn build(
    registry: &Registry,
    name: &str,
    table: &SourceTable,
    into: &mut State,
    mode: &Resolve<'_>,
    values: &mut Values,
) -> Result<Vec<Capability>, Refusal> {
    let key = |setting: &str| format!("source.{name}.{setting}");
    let provider = match (name == NATIVE, table.provider.as_deref()) {
        (true, None | Some(NATIVE)) => NATIVE,
        (true, Some(_)) => {
            return Err((
                key("provider"),
                "must be `native`: the native source is the native provider".to_owned(),
            ));
        }
        (false, Some(provider)) => provider,
        (false, None) => {
            return Err((
                format!("source.{name}"),
                "names no provider (`provider = \"<id>\"`)".to_owned(),
            ));
        }
    };
    let id = if provider == NATIVE {
        NATIVE_ID
    } else {
        provider
    };
    let mut served = 0_usize;
    let mut waits = Vec::new();
    macro_rules! kind {
        ($trait:ty, $field:ident, $capability:ident) => {
            // A provider with no table for a kind simply does not serve it; a table that does not fit is a refusal.
            let offer = match registry.offer::<$trait>(id) {
                None | Some(Err(KindMismatch::NoTable)) => None,
                Some(Ok(offer)) => Some(offer),
                Some(Err(error)) => {
                    return Err((
                        format!("source.{name}"),
                        format!("provider `{id}` does not match this build's kind: {error:?}"),
                    ));
                }
            };
            if let Some(offer) = offer {
                let instance: Option<Arc<$trait>> = if offer.builds_instances() {
                    // `None`: a secret this node cannot read yet.
                    match settings_of(name, &offer, table, mode, values)? {
                        Some(settings) => Some(Arc::new(
                            offer
                                .instantiate(&settings)
                                .map_err(|error| instantiate_refusal(name, &error))?,
                        )),
                        None => None,
                    }
                } else {
                    // A provider a program serves (or a library with no `create`) is its one instance: it is configured where
                    // it runs, so a setting named here has nowhere to go.
                    if let Some(setting) = table.settings.keys().next() {
                        return Err((
                            key(setting),
                            "is not a setting of this provider: it is one instance and takes none here; configure it where it runs".to_owned(),
                        ));
                    }
                    Some(offer.shared().ok_or_else(|| {
                        (
                            format!("source.{name}"),
                            format!("provider `{id}` cannot be used as it stands"),
                        )
                    })?)
                };
                match instance {
                    Some(instance) => {
                        into.$field
                            .by_name
                            .insert(name.to_owned(), Source::new(name, instance, false));
                    }
                    None => waits.push(Capability::$capability),
                }
                served += 1;
            }
        };
    }
    kind!(dyn TerminalSource, terminal, Terminal);
    kind!(dyn DesktopSource, desktop, Desktop);
    kind!(dyn PowerSource, power, Power);
    kind!(dyn MediaSource, media, Media);
    kind!(dyn ExecSource, exec, Exec);
    kind!(dyn FilesSource, files, Files);
    if served == 0 {
        let known: Vec<&str> = registry.all().iter().map(|known| known.id()).collect();
        return Err((
            key("provider"),
            format!(
                "names `{provider}`, which is no provider here (known: {})",
                known.join(", ")
            ),
        ));
    }
    if !waits.is_empty() {
        tracing::info!(source = name, "a source waits for a secret resolver");
    }
    Ok(waits)
}

fn instantiate_refusal(name: &str, error: &InstantiateError) -> Refusal {
    match error {
        InstantiateError::Invalid(invalid) => {
            use bohio_api::guatiao::schema::ValidationError;
            match invalid {
                ValidationError::UnknownOption { key, known } => (
                    format!("source.{name}.{key}"),
                    format!(
                        "is not a setting of this provider (it has: {})",
                        known.join(", ")
                    ),
                ),
                ValidationError::BadValue { key, expected, .. } => (
                    format!("source.{name}.{key}"),
                    format!("must be {expected}"),
                ),
                other => (format!("source.{name}"), other.to_string()),
            }
        }
        InstantiateError::Refused(refused) => {
            (format!("source.{name}"), refused.message().to_string())
        }
        other => (format!("source.{name}"), format!("{other:?}")),
    }
}

/// The settings of `table` as the provider is built from them: a sensitive one must be a reference, read as `mode` says.
/// `None` when a reference cannot be read yet.
fn settings_of<K: ?Sized + bohio_api::guatiao::library::Kind>(
    name: &str,
    offer: &bohio_api::guatiao::library::Offer<K>,
    table: &SourceTable,
    mode: &Resolve<'_>,
    values: &mut Values,
) -> Result<Option<Value>, Refusal> {
    let mut map = value::from_table(&table.settings);
    let sensitive: Vec<String> = offer
        .config_schema()
        .and_then(bohio_api::guatiao::schema::SchemaRef::new)
        .map(|schema| {
            schema
                .fields()
                .filter(bohio_api::guatiao::schema::FieldRef::is_sensitive)
                .map(|field| field.key().to_owned())
                .collect()
        })
        .unwrap_or_default();
    for key in sensitive {
        let Some(setting) = table.settings.get(&key) else {
            continue;
        };
        let at = format!("source.{name}.{key}");
        let reference = setting
            .as_str()
            .filter(|text| secret::split(text).is_some());
        let Some(reference) = reference else {
            if mode.literal() && setting.as_str().is_some() {
                // `[secrets] allow_literal`: the setting is the secret itself.
                continue;
            }
            // Never quote what was written: it may be the secret itself.
            return Err((
                at,
                "is a secret and must name where it is kept (`file:PATH`, `credential:NAME` or `secret:NAME/ITEM#FIELD`), never hold it (`[secrets] allow_literal = true` allows a literal)".to_owned(),
            ));
        };
        let resolved = match mode {
            Resolve::Shape(_) => Secret::new("x"),
            Resolve::Defer(_) => return Ok(None),
            Resolve::With(resolver, max, _) => match values.get(&key) {
                Some((_, held)) => held.clone(),
                None => {
                    let read = resolver
                        .resolve(reference, *max)
                        .map_err(|error| (at.clone(), error.to_string()))?;
                    values.insert(key.clone(), (reference.to_owned(), read.clone()));
                    read
                }
            },
        };
        map.set(key.as_str(), Value::from(resolved.expose()));
    }
    Ok(Some(map.into()))
}

/// Checks a configuration's `[source.*]` and `[access]` without keeping what it builds or reading what it references: the
/// key, and what is wrong.
///
/// # Errors
///
/// As [`Sources::from_config`].
pub fn check(
    source: &SourceTables,
    access: &AccessConfig,
    allow_literal: bool,
) -> Result<(), Refusal> {
    Sources::bare().apply(source, access, &Resolve::Shape(allow_literal), &[])
}

/// A value for a provider that is its own configuration, for tests and embedders that build an instance by hand.
///
/// # Errors
///
/// When the settings are not a value.
pub fn settings_value(settings: &impl ToValue) -> Result<Value, String> {
    settings.to_value().map_err(|error| error.to_string())
}

/// The refusal of a start on a source that hands its programs the node's own display (`x11_forward`) to a peer that does not
/// hold the GUI grants: such a program reads the windows, types into them and sets the clipboard, which `gui.view`,
/// `gui.input` and `gui.clipboard` are for.
///
/// # Errors
///
/// `denied` when `described` says the source forwards the display, or cannot say (the description failed), and `grant`
/// lacks one of the three.
pub(crate) fn refuse_display_forward<E>(
    grant: &crate::policy::Grant,
    described: Result<bohio_api::SourceInfo, E>,
) -> Result<(), bohio_proto::ErrorBody> {
    use crate::policy::Permission;
    // A source that cannot say what it offers is treated as one that forwards the display: a check that cannot decide
    // refuses, since a provider need not be one of this build's own.
    let forwards = described.map_or(true, |described| {
        described
            .offers
            .iter()
            .any(|word| word == bohio_api::vocab::exec::X11_FORWARD)
    });
    if forwards
        && !(grant.allows(Permission::GuiView)
            && grant.allows(Permission::GuiInput)
            && grant.allows(Permission::GuiClipboard))
    {
        return Err(bohio_proto::ErrorBody::new(
            bohio_proto::ErrorCode::Denied,
            "this source gives the programs it starts the node's own display, or cannot say whether it does: a peer needs gui.view, gui.input and gui.clipboard to use it",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod display_forward_tests {
    use super::refuse_display_forward;
    use crate::policy::{Grant, Permission};

    fn described(offers: &[&str]) -> Result<bohio_api::SourceInfo, String> {
        Ok(bohio_api::SourceInfo {
            offers: offers.iter().map(|word| (*word).to_owned()).collect(),
            ..bohio_api::SourceInfo::default()
        })
    }

    #[test]
    fn a_source_whose_description_fails_is_refused_to_a_peer_without_the_gui_grants() {
        let exec_only = Grant::allowing([Permission::Exec]);
        let refused = refuse_display_forward(&exec_only, Err("describe timed out".to_owned()));
        assert_eq!(
            refused.expect_err("refused").code,
            bohio_proto::ErrorCode::Denied
        );
        let all = Grant::allowing([
            Permission::Exec,
            Permission::GuiView,
            Permission::GuiInput,
            Permission::GuiClipboard,
        ]);
        assert!(refuse_display_forward(&all, Err("describe timed out".to_owned())).is_ok());
        assert!(refuse_display_forward(&exec_only, described(&[])).is_ok());
    }
}
