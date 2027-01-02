//! Passwords a person keeps in vaults: a record holds a reference, and the vault it names holds the password. The vaults are
//! the `[vault.NAME]` tables of `bohio-app.cfg`, reached with Guácara's library; no other program's file is read. An app
//! lists, opens and changes them through [`Vaults`].
//!
//! What is kept answers one question of a session in place of the person: the password of the machine and the account the
//! connection names, once, and never on that machine's own words. Everything else goes to the person.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use bohio_api::ask::Question;
use bohio_api::vocab::ask as word;
use bohio_app_collection::{Collection, Kind, Record, Resolved, Setup, VaultFiles, VaultTable};
use guacara::guacara_api::question::{MAX_TEXT, plain};
use guacara::guacara_api::{
    Acting, Caller, Field, ItemInfo, LockState, Looking, Outcome, Reference, VaultInfo, Writing,
};
use guacara::{Ask, Asked, Asker, Guacara, field_of};
use guatiao::{Map, Secret, ToValue, TryAsRef, Value};
use zeroize::Zeroizing;

use crate::app::{Session, setup};
use crate::model::Reply;
use crate::relay::Relayed;

mod manage;

pub use manage::VaultError;

/// How long an answer to a vault's own question is waited for before it is looked again.
const LONGEST_WAIT: Duration = Duration::from_secs(60);
/// The name of the field a vault's one secret is filled in under.
const SECRET: &str = "secret";
/// What an item of this kind holds is good on the machine it was made on alone.
const SESSION: &str = "session";

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The vault a new password goes in, a file beside `bohio-app.cfg` that is made when it is first needed.
const LOCAL: &str = "local";
/// What the file of [`LOCAL`] is called.
const LOCAL_FILE: &str = "vault.sealed";
/// The vault that is this computer's own store, and the provider of it.
const SYSTEM: &str = "system";
/// The action that makes a vault's store.
const SET_UP: &str = "set_up";
/// How often the person is asked for a password a new store takes.
const TRIES: usize = 3;

/// Whether a password of `item` is given to a machine: never that of a session, nor one of which the vault does not say what it
/// is. What another program keeps in the system's store says nothing of itself, and the person who names it knows.
fn may_be_given(item: &ItemInfo) -> bool {
    item.kind != SESSION && (!item.kind.is_empty() || item.foreign)
}

/// A password that was typed and let the person in to `machine`.
struct Typed {
    machine: String,
    account: String,
    value: Secret<String>,
}

/// The vaults of `bohio-app.cfg`, opened when they are first needed.
pub struct Vaults {
    /// The file; the system's and the user's when absent.
    config: Option<PathBuf>,
    /// Whether [`LOCAL`] and [`SYSTEM`] are there without a table. A file that was chosen names all there are.
    with_built_in: bool,
    /// What was typed and was right, until a vault is locked or the program ends. The last one is the newest.
    typed: Mutex<Vec<Typed>>,
    /// The library as it was built. It is kept so that a vault is unlocked once.
    built: Mutex<Option<Built>>,
    /// The tokens of answers that asked for more, by vault and action; an empty action is an unlock.
    held: Mutex<BTreeMap<(String, String), Secret<String>>>,
    /// One change of the file at a time.
    writing: Mutex<()>,
}

/// The library, and what it was built from.
#[derive(Clone)]
struct Built {
    libraries: Vec<PathBuf>,
    /// The vaults it holds.
    applied: BTreeMap<String, guacara::InstanceSettings>,
    library: Guacara,
    /// The vaults it does not take, and why. They are tried again each time.
    broken: BTreeMap<String, String>,
}

impl fmt::Debug for Vaults {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Vaults")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl Vaults {
    pub(crate) fn new(config: Option<PathBuf>) -> Self {
        Self {
            with_built_in: config.is_none(),
            config,
            typed: Mutex::default(),
            built: Mutex::default(),
            held: Mutex::default(),
            writing: Mutex::default(),
        }
    }

    /// The vaults that are there without a table, for the file `own`: [`LOCAL`], and [`SYSTEM`] with what other programs keep
    /// there, where there is such a store and `system` does not turn it off.
    fn built_in(&self, system: Option<bool>, own: &Path) -> Vec<(&'static str, VaultTable)> {
        if !self.with_built_in {
            return Vec::new();
        }
        let mut local = VaultTable::default();
        "file".clone_into(&mut local.provider);
        let file = own.with_file_name(LOCAL_FILE);
        local
            .settings
            .set("path", Value::from(file.to_string_lossy().as_ref()));
        local.settings.set("create", Value::from(true));
        let mut built_in = vec![(LOCAL, local)];
        let there = cfg!(not(any(target_os = "android", target_os = "ios")));
        if there && system != Some(false) {
            let mut store = VaultTable::default();
            SYSTEM.clone_into(&mut store.provider);
            store.settings.set("others", Value::from(true));
            built_in.push((SYSTEM, store));
        }
        built_in
    }

    /// The library over `bohio-app.cfg` as it stands.
    fn library(&self) -> Result<Guacara, String> {
        self.current().map(|built| built.library)
    }

    /// Why the library does not hold the vault `name`, when the file names it.
    fn why_not(&self, name: &str) -> Option<String> {
        lock(&self.built).as_ref()?.broken.get(name).cloned()
    }

    /// The library brought up to `bohio-app.cfg`. A vault whose table did not change is left as it is, open or not; one
    /// that cannot be used costs the others nothing.
    fn current(&self) -> Result<Built, String> {
        let mut setup = match &self.config {
            // Not made yet: the first vault that is kept makes it.
            Some(file) if matches!(file.try_exists(), Ok(false)) => Setup::default(),
            config => {
                setup(config.as_deref()).map_err(|error| plain(&error.to_string(), MAX_TEXT))?
            }
        };
        let files = VaultFiles::find(self.config.as_deref())
            .map_err(|error| plain(&error.to_string(), MAX_TEXT))?;
        for (name, table) in self.built_in(setup.system_vault, &files.own) {
            setup.vault.entry(name.to_owned()).or_insert(table);
        }
        let mut built = lock(&self.built);
        let built = match &mut *built {
            Some(built) if built.libraries == setup.vault_libraries => built,
            other => other.insert(Built {
                library: builder(guacara::Settings {
                    libraries: setup.vault_libraries.clone(),
                    ..guacara::Settings::default()
                })
                .build()
                .map_err(|error| plain(&error.to_string(), MAX_TEXT))?,
                libraries: setup.vault_libraries.clone(),
                applied: BTreeMap::new(),
                broken: BTreeMap::new(),
            }),
        };
        let wanted: BTreeMap<String, Result<guacara::InstanceSettings, String>> = setup
            .vault
            .iter()
            .map(|(name, table)| (name.clone(), instance(name, table)))
            .collect();
        let stale: Vec<String> = built
            .applied
            .iter()
            .filter(|(name, held)| {
                !matches!(wanted.get(*name), Some(Ok(settings)) if settings == *held)
            })
            .map(|(name, _)| name.clone())
            .collect();
        for name in stale {
            built.applied.remove(&name);
            // It is there, as `applied` says.
            let _ = built.library.remove_instance(&name);
            self.forget_tokens(&name);
        }
        built.broken.clear();
        for (name, settings) in wanted {
            let taken = settings.and_then(|settings| {
                if built.applied.contains_key(&name) {
                    return Ok(());
                }
                built
                    .library
                    .set_instance(&name, settings.clone())
                    .map_err(|error| plain(&error.to_string(), MAX_TEXT))?;
                built.applied.insert(name.clone(), settings);
                Ok(())
            });
            if let Err(why) = taken {
                built.broken.insert(name, why);
            }
        }
        Ok(built.clone())
    }

    fn forget_tokens(&self, name: &str) {
        lock(&self.held).retain(|(vault, _), _| vault != name);
    }
}

/// The library over the providers built in and those of `settings`.
fn builder(settings: guacara::Settings) -> guacara::Builder {
    Guacara::builder()
        .libraries(guacara_providers::all())
        .settings(settings)
        .reads_settings(own_setting)
}

/// The longest secret read from a file.
const LONGEST_SECRET: u64 = 64 * 1024;

/// The secret that `text`, a vault's own setting, stands for: `file:PATH`. Anything else may be the secret itself, so it is
/// refused and not quoted.
fn own_setting(text: &str) -> Result<Secret<String>, String> {
    let Some(path) = text.strip_prefix("file:").map(Path::new) else {
        return Err("is a secret: name where it is kept, as secret:NAME/ITEM#FIELD or file:PATH, or leave it out".to_owned());
    };
    let refused = |why: &str| format!("names the file {}, which {why}", path.display());
    let failed = |error: io::Error| refused(&format!("cannot be read: {error}"));
    if !path.is_absolute() {
        return Err(refused("is not a whole path"));
    }
    let file = fs::File::open(path).map_err(failed)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if file.metadata().map_err(failed)?.permissions().mode() & 0o077 != 0 {
            return Err(refused("others can read: `chmod 600` it"));
        }
    }
    let mut read = Zeroizing::new(String::new());
    file.take(LONGEST_SECRET + 1)
        .read_to_string(&mut read)
        .map_err(failed)?;
    if read.len() as u64 > LONGEST_SECRET {
        return Err(refused("is too long"));
    }
    Ok(Secret::new(read.trim_end_matches(['\r', '\n']).to_owned()))
}

/// The table of the vault `name` as the library takes it.
fn instance(name: &str, table: &VaultTable) -> Result<guacara::InstanceSettings, String> {
    let mut instance = guacara::InstanceSettings {
        provider: table.provider.clone(),
        settings: table.settings.clone(),
        ..guacara::InstanceSettings::default()
    };
    if let Some(text) = &table.unlock_with {
        instance.unlock_with = Some(text.parse().map_err(|_| {
            format!("what opens the vault {name} is not written secret:NAME/ITEM#FIELD")
        })?);
    }
    Ok(instance)
}

/// Which machine what is kept is for.
enum For {
    /// The one that is opened, `scheme://HOST:PORT`.
    Opened { scheme: String, address: String },
    /// One that a source's own settings name.
    Named(Vec<String>),
}

/// What a place to keep a password in, `NAME` or `NAME/OTHER`, names first: the vault of `bohio-app.cfg`, whose name holds
/// no slash.
fn instance_of(place: &str) -> &str {
    place.split_once('/').map_or(place, |(name, _)| name)
}

/// Where a password can be kept in the vault `name` now: in itself, or in the open vaults it leads to.
fn places(library: &Guacara, name: &str, caller: &Caller) -> Vec<String> {
    let Ok(told) = library.vaults(name, caller) else {
        return Vec::new();
    };
    let adds = told.vaults.into_iter().filter(|vault| {
        let adds = vault.may.iter().any(|may| may == VaultInfo::ADD);
        adds && (vault.name.is_empty() || vault.state == LockState::Unlocked)
    });
    adds.map(|vault| match vault.name.as_str() {
        "" => name.to_owned(),
        within => format!("{name}/{within}"),
    })
    .collect()
}

/// A password that was given and is the record's from when it let the person in.
struct Given {
    purpose: &'static str,
    what: What,
}

enum What {
    /// It was typed, and goes in this place.
    Typed {
        place: String,
        account: Option<String>,
        value: Secret<String>,
    },
    /// It is in a vault, where this names it.
    Chosen(String),
}

/// What a session of a kept record knows of its passwords.
pub(crate) struct Keeper {
    vaults: Arc<Vaults>,
    collection: Arc<Collection>,
    /// The record a reference is kept in, when what is opened is kept.
    record: Option<(Kind, String)>,
    name: String,
    of: For,
    account: Option<String>,
    references: BTreeMap<String, String>,
    /// The purposes a kept secret was given for already.
    given: Mutex<BTreeSet<&'static str>>,
    new: Mutex<Vec<Given>>,
    /// What was typed for a machine and an account, or given again, and has not let the person in yet.
    tried: Mutex<Option<Typed>>,
    /// Whether what is tried was typed for an earlier session.
    again: AtomicBool,
}

/// What a person who is asked can do with the vaults.
#[derive(Default)]
pub(crate) struct Offered {
    /// Where what they type can be kept.
    pub(crate) places: Vec<String>,
    /// Whether they can choose a login in place of typing.
    pub(crate) from_vault: bool,
}

/// What a question asks for that a vault may hold.
struct Wanted {
    /// What the reference is for.
    purpose: &'static str,
    /// The field the secret goes in.
    secret: String,
    /// The field for the account's name, where that is asked too.
    user: Option<String>,
}

impl Wanted {
    /// The answer with `login`, whose account is `known` where the record says it.
    fn filled(self, login: Login, known: Option<&str>) -> Result<Reply, String> {
        let secret = login.secret.to_value().map_err(|error| error.to_string())?;
        // Marked as a secret in memory too.
        let mut values = vec![(self.secret, secret)];
        if let Some(field) = self.user {
            let user = known.or(login.account.as_deref());
            let user = user.ok_or("its login in the vault says no user name")?;
            values.push((field, Value::from(user)));
        }
        Ok(Reply::filled(values))
    }
}

/// What a vault holds to sign in with.
struct Login {
    account: Option<String>,
    secret: Secret<String>,
}

fn asks_for(question: &Question) -> Option<Wanted> {
    let purpose = match question.kind.as_str() {
        word::PASSWORD => {
            let (secret, user) = login_fields(question)?;
            return Some(Wanted {
                purpose: "password",
                secret,
                user,
            });
        }
        word::PASSPHRASE => "passphrase",
        // The words of `prompts` are the far machine's: only a person can tell what it is after.
        _ => return None,
    };
    let schema = TryAsRef::<Map>::try_as_ref(question.schema.as_ref()?)?;
    let fields = TryAsRef::<Map>::try_as_ref(schema.get("properties")?)?;
    let mut fields = fields.iter();
    let only = fields.next()?;
    if fields.next().is_some() {
        return None;
    }
    let secret = TryAsRef::<Map>::try_as_ref(only.value())?.get("x-sensitive")?;
    let secret = bool::try_from(secret).ok()?;
    secret.then(|| Wanted {
        purpose,
        secret: only.key().to_owned(),
        user: None,
    })
}

/// The fields of a question for the password of an account: the password, and the account's name where that is asked too.
fn login_fields(question: &Question) -> Option<(String, Option<String>)> {
    if question.kind != word::PASSWORD {
        return None;
    }
    let schema = TryAsRef::<Map>::try_as_ref(question.schema.as_ref()?)?;
    let fields = TryAsRef::<Map>::try_as_ref(schema.get("properties")?)?;
    let (mut secret, mut user) = (None, None);
    for field in fields.iter() {
        let sensitive = TryAsRef::<Map>::try_as_ref(field.value())
            .and_then(|schema| bool::try_from(schema.get("x-sensitive")?).ok());
        let place = match sensitive {
            Some(true) => &mut secret,
            _ if field.key() == "username" => &mut user,
            _ => return None,
        };
        if place.replace(field.key().to_owned()).is_some() {
            return None;
        }
    }
    Some((secret?, user))
}

/// Whether `machine`, a host and its port, is the server of `address`, which may say more after it: a node and a number.
fn is_server_of(machine: &str, scheme: &str, address: &str) -> bool {
    let rest = address
        .strip_prefix(scheme)
        .and_then(|rest| rest.strip_prefix("://")?.strip_prefix(machine));
    !machine.is_empty() && rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// The account `resolved` names, and the references it signs in with, by what each is for.
fn account_of(resolved: &Resolved) -> (Option<String>, BTreeMap<String, String>) {
    let account = resolved.username.as_ref().map(|user| user.value.clone());
    let secrets = resolved.secrets.iter();
    let references = secrets.map(|(purpose, said)| (purpose.clone(), said.value.clone()));
    (
        account.filter(|user| !user.is_empty()),
        references.collect(),
    )
}

impl Drop for Keeper {
    /// A machine that ended the session without asking again turned it down.
    fn drop(&mut self) {
        self.forget_tried();
    }
}

impl Keeper {
    /// For the session that opens the connection `id` as `resolved` says, at `address`.
    pub(crate) fn of_connection(
        vaults: &Arc<Vaults>,
        collection: &Arc<Collection>,
        (id, name): (&str, &str),
        resolved: &Resolved,
        address: &str,
    ) -> Self {
        let of = For::Opened {
            scheme: resolved.scheme.clone(),
            address: address.to_owned(),
        };
        Self::new(
            vaults,
            collection,
            (Kind::Connection, id, name),
            resolved,
            of,
        )
    }

    /// For a session that opens `address` with the protocol `scheme`, and is of nothing that is kept: a login can be chosen
    /// for it, and nothing of it is remembered.
    pub(crate) fn of_address(
        vaults: &Arc<Vaults>,
        collection: &Arc<Collection>,
        scheme: &str,
        address: &str,
    ) -> Self {
        Self {
            vaults: Arc::clone(vaults),
            collection: Arc::clone(collection),
            record: None,
            name: address.to_owned(),
            of: For::Opened {
                scheme: scheme.to_owned(),
                address: address.to_owned(),
            },
            account: None,
            references: BTreeMap::new(),
            given: Mutex::default(),
            new: Mutex::default(),
            tried: Mutex::default(),
            again: AtomicBool::new(false),
        }
    }

    /// The same, with what the source `resolved` signs in with, for a machine it found on its own server.
    pub(crate) fn signing_in_as(mut self, resolved: &Resolved) -> Self {
        (self.account, self.references) = account_of(resolved);
        self
    }

    /// For the search with the source `id` that `resolved` says.
    pub(crate) fn of_source(
        vaults: &Arc<Vaults>,
        collection: &Arc<Collection>,
        id: &str,
        resolved: &Resolved,
    ) -> Self {
        let options = resolved.options.values();
        let named = options.filter_map(|option| TryAsRef::<str>::try_as_ref(&option.value));
        let of = For::Named(named.map(str::to_owned).collect());
        Self::new(vaults, collection, (Kind::Source, id, id), resolved, of)
    }

    fn new(
        vaults: &Arc<Vaults>,
        collection: &Arc<Collection>,
        (kind, id, name): (Kind, &str, &str),
        resolved: &Resolved,
        of: For,
    ) -> Self {
        let (account, references) = account_of(resolved);
        Self {
            vaults: Arc::clone(vaults),
            collection: Arc::clone(collection),
            record: Some((kind, id.to_owned())),
            name: name.to_owned(),
            of,
            account,
            references,
            given: Mutex::default(),
            new: Mutex::default(),
            tried: Mutex::default(),
            again: AtomicBool::new(false),
        }
    }

    /// Whether `question` is about the machine and the account the record is for. A passphrase opens a file of this
    /// computer and goes nowhere.
    fn is_for(&self, question: &Question) -> bool {
        if question.kind == word::PASSPHRASE {
            return true;
        }
        let Some(machine) = question.machine.as_deref() else {
            return false;
        };
        let account = question.account.as_deref().filter(|user| !user.is_empty());
        let bound = self.record.is_some() || !self.references.is_empty();
        if bound && account != self.account.as_deref() {
            return false;
        }
        match &self.of {
            For::Opened { scheme, address } => {
                machine == address || is_server_of(machine, scheme, address)
            }
            For::Named(named) => {
                let host = machine.rsplit_once(':').map_or(machine, |(host, _)| host);
                named.iter().any(|named| named == machine || named == host)
            }
        }
    }

    /// Whether [`look_up`] may have something for `question`, or something to say of it.
    pub(crate) fn may_know(&self, question: &Question) -> bool {
        self.may_hold(question)
            || self.typed_before(question).is_some()
            || self.of_another(question).is_some()
    }

    /// Whether a vault may hold what `question` asks for.
    pub(crate) fn may_hold(&self, question: &Question) -> bool {
        asks_for(question).is_some() && self.is_for(question)
    }

    /// What was typed for the machine and the account of `question`, or for the last account there when it asks for one, and was
    /// right.
    fn typed_before(&self, question: &Question) -> Option<Typed> {
        let (_, user) = login_fields(question)?;
        let machine = question.machine.as_deref()?;
        let account = question.account.as_deref().unwrap_or_default();
        let typed = lock(&self.vaults.typed);
        let found = typed.iter().rev().find(|typed| {
            let same = typed.account == account || (account.is_empty() && user.is_some());
            typed.machine == machine && same
        })?;
        Some(Typed {
            machine: found.machine.clone(),
            account: found.account.clone(),
            value: found.value.clone(),
        })
    }

    /// Notes what was typed, to be given again once it let the person in.
    pub(crate) fn typed(&self, question: &Question, values: &BTreeMap<String, Value>) {
        let text = |field: &str| TryAsRef::<str>::try_as_ref(values.get(field)?);
        let typed = login_fields(question).and_then(|(secret, user)| {
            let account = question.account.as_deref().filter(|user| !user.is_empty());
            let account = account.or_else(|| text(user.as_deref()?).map(str::trim));
            Some(Typed {
                machine: question.machine.clone()?,
                account: account.unwrap_or_default().to_owned(),
                value: Secret::new(text(&secret)?.to_owned()),
            })
        });
        if let Some(typed) = typed {
            self.again.store(false, Ordering::Relaxed);
            *lock(&self.tried) = Some(typed);
        }
    }

    /// The answer to `question` that was typed before, once.
    fn give_typed(&self, question: &Question) -> Option<Reply> {
        let mut tried = lock(&self.tried);
        if tried.is_some() {
            return None;
        }
        let typed = self.typed_before(question)?;
        let (secret, user) = login_fields(question)?;
        // Marked as a secret in memory too.
        let mut values = vec![(secret, typed.value.to_value().ok()?)];
        values.extend(user.map(|user| (user, Value::from(typed.account.as_str()))));
        self.again.store(true, Ordering::Relaxed);
        *tried = Some(typed);
        Some(Reply::filled(values))
    }

    /// What was typed and tried was wrong, or was never said to be right.
    fn forget_tried(&self) {
        let tried = lock(&self.tried).take();
        if let Some(tried) = tried.filter(|_| self.again.load(Ordering::Relaxed)) {
            lock(&self.vaults.typed).retain(|typed| {
                typed.machine != tried.machine
                    || typed.account != tried.account
                    || typed.value.expose() != tried.value.expose()
            });
        }
    }

    /// The person was let in: what was typed is given to that machine again.
    pub(crate) fn let_in(&self) {
        if let Some(tried) = lock(&self.tried).take() {
            let mut typed = lock(&self.vaults.typed);
            typed.retain(|typed| typed.machine != tried.machine || typed.account != tried.account);
            typed.push(tried);
        }
    }

    /// Notes what was typed, to be kept once it let the person in.
    pub(crate) fn note(&self, question: &Question, place: &str, values: &BTreeMap<String, Value>) {
        let Some(wanted) = asks_for(question).filter(|_| self.is_for(question)) else {
            return;
        };
        let text = |field: &str| TryAsRef::<str>::try_as_ref(values.get(field)?);
        let typed = text(&wanted.secret);
        let Some(typed) = typed.filter(|typed| !typed.is_empty()) else {
            return;
        };
        let what = What::Typed {
            place: place.to_owned(),
            account: self.account.clone().or_else(|| {
                let user = text(wanted.user.as_deref()?)?.trim();
                (!user.is_empty()).then(|| user.to_owned())
            }),
            value: Secret::new(typed.to_owned()),
        };
        self.gave(wanted.purpose, what);
    }

    /// Notes what was given for `purpose`, in place of what was before.
    fn gave(&self, purpose: &'static str, what: What) {
        self.forget_given(purpose);
        if self.record.is_some() {
            lock(&self.new).push(Given { purpose, what });
        }
    }

    fn forget_given(&self, purpose: &str) {
        lock(&self.new).retain(|given| given.purpose != purpose);
    }

    /// The person was let in, so what is kept was right and may be given again. Whether something new is to be
    /// kept.
    pub(crate) fn settle(&self) -> bool {
        lock(&self.given).clear();
        !lock(&self.new).is_empty()
    }

    fn caller(&self) -> Caller {
        let mut caller = Caller::new("bohio-app");
        caller.attended = true;
        caller.purpose = Some(format!("to open {}", plain(&self.name, MAX_TEXT)));
        caller
    }

    /// The secret `reference` names, and the account it is of; `Err` with words for a person that hold no value.
    fn read(&self, library: &Guacara, reference: &str) -> Result<Login, String> {
        // What does not read as one may be a password somebody wrote there, so it is not quoted.
        let reference: Reference = reference
            .parse()
            .map_err(|_| "what the connection keeps is not a reference".to_owned())?;
        let mut caller = self.caller();
        let said = |error: guacara::Error| match error {
            guacara::Error::UnknownInstance { name } => {
                self.vaults.why_not(&name).unwrap_or_else(|| {
                    let name = plain(&format!("{name:?}"), MAX_TEXT);
                    format!("bohio-app.cfg names no vault {name}")
                })
            }
            error => plain(&error.to_string(), MAX_TEXT),
        };
        let read = library.resolve(&reference, &caller).map_err(said)?;
        if !read.outcome.is_done() {
            let why = match read.outcome {
                Outcome::Missing => "there is no such item",
                Outcome::Locked => "the vault is locked",
                Outcome::Unreachable => "the vault cannot be reached",
                _ => "the vault did not give it",
            };
            return Err(format!("{reference} was not read: {why}"));
        }
        // The vault is open by now, so nobody is asked a second time for the one password.
        caller.attended = false;
        let mut looking = Looking::default();
        looking.item = reference.item().to_owned();
        looking.caller = caller.clone();
        let (instance, item) = (reference.instance(), reference.item());
        // A vault that looks at no single item is searched through its listing.
        let looked = library
            .look(instance, looking)
            .or_else(|_| library.find(instance, item, &caller));
        let account = match looked.ok().and_then(|looked| looked.item) {
            Some(item) if item.kind == SESSION => {
                return Err(format!("{reference} is a session of this computer"));
            }
            Some(item) if may_be_given(&item) => item.username.filter(|user| !user.is_empty()),
            _ => {
                return Err(format!(
                    "{reference} is not used: the vault did not say what it is"
                ));
            }
        };
        let field = field_of(&read, &reference).map_err(said)?;
        if field.encoding.is_some() {
            return Err(format!("{reference} is not text, and so no password"));
        }
        Ok(Login {
            account,
            secret: field.value.clone(),
        })
    }

    /// Why what is kept for `question` is not given: it is of another account. `None` when that is not why.
    fn of_another(&self, question: &Question) -> Option<String> {
        let wanted = asks_for(question).filter(|_| question.kind == word::PASSWORD)?;
        self.references.get(wanted.purpose)?;
        let asked = question
            .account
            .as_deref()
            .filter(|user| !user.is_empty())?;
        let why = match self.account.as_deref() {
            Some(own) if own == asked => return None,
            Some(own) => format!("it is the one of {own}"),
            None => "no user name is set beside it".to_owned(),
        };
        let asked = plain(asked, MAX_TEXT);
        Some(format!("the kept password was not used for {asked}: {why}"))
    }

    /// What a person who is asked can do with the vaults.
    fn offers(&self, library: &Guacara) -> Offered {
        let mut caller = self.caller();
        caller.attended = false;
        let all = library.instances(&caller);
        let from_vault = !all.is_empty();
        let mut places: Vec<String> = match self.record {
            Some(_) => all
                .iter()
                .flat_map(|each| places(library, &each.name, &caller))
                .collect(),
            None => Vec::new(),
        };
        // The first is the one that is offered.
        let chosen = self.collection.choices().ok();
        let chosen = chosen.and_then(|chosen| chosen.keep_in);
        let usual = chosen.as_deref().unwrap_or(LOCAL);
        places.sort_by_key(|place| place != usual);
        Offered { places, from_vault }
    }

    /// Keeps what was typed in its place, and the reference to it or to what was chosen in the record.
    fn keep(&self, library: &Guacara, given: &Given, asks: &Unlocks) -> Result<(), String> {
        let (mut record, revision, elsewhere) = self.record()?;
        let secrets = secrets_of(&mut record).ok_or("its record keeps no password")?;
        let held = secrets.get(given.purpose).cloned();
        let reference = match &given.what {
            What::Chosen(reference) => reference.clone(),
            What::Typed {
                place,
                account,
                value,
            } => {
                asks.make_store(library, instance_of(place), self.caller())?;
                // One the record itself names in this vault is replaced, unless another record names it too.
                let held = held.as_deref().filter(|held| !elsewhere.contains(*held));
                let item = Item {
                    title: &self.name,
                    account: account.as_deref(),
                    secret: value,
                };
                write(library, self.caller(), place, held, &item)?
            }
        };
        if held.as_ref() == Some(&reference) {
            return Ok(());
        }
        secrets.insert(given.purpose.to_owned(), reference.clone());
        let saved = self.collection.save(&record, Some(revision));
        saved.map(drop).map_err(|error| {
            format!("it is in the vault as {reference}, and the connection could not be changed: {error}")
        })
    }

    /// The record as it is kept now, its revision, and the references the other records hold.
    fn record(&self) -> Result<(Record, i64, BTreeSet<String>), String> {
        let contents = self
            .collection
            .contents()
            .map_err(|error| error.to_string())?;
        let (kind, id) = self.record.as_ref().ok_or("it is not kept")?;
        let (own, mut others): (Vec<_>, Vec<_>) =
            contents
                .records
                .into_iter()
                .partition(|kept| match &kept.record {
                    Record::Connection(row) => *kind == Kind::Connection && row.id == *id,
                    Record::Source(row) => *kind == Kind::Source && row.id == *id,
                    _ => false,
                });
        let kept = own.into_iter().next().ok_or("its record is gone")?;
        let others = others
            .iter_mut()
            .filter_map(|kept| secrets_of(&mut kept.record));
        let elsewhere = others.flat_map(|secrets| secrets.values().cloned());
        Ok((kept.record, kept.revision, elsewhere.collect()))
    }
}

fn secrets_of(record: &mut Record) -> Option<&mut BTreeMap<String, String>> {
    match record {
        Record::Folder(row) => Some(&mut row.secrets),
        Record::Host(row) => Some(&mut row.secrets),
        Record::Connection(row) => Some(&mut row.secrets),
        Record::Profile(row) => Some(&mut row.secrets),
        Record::Source(row) => Some(&mut row.secrets),
        _ => None,
    }
}

/// A password, and what its item in a vault says of it.
struct Item<'a> {
    title: &'a str,
    account: Option<&'a str>,
    secret: &'a Secret<String>,
}

/// Writes `item` to `place` and answers the reference to it: `held` when that names something there, which it then takes
/// the place of.
fn write(
    library: &Guacara,
    caller: Caller,
    place: &str,
    held: Option<&str>,
    item: &Item<'_>,
) -> Result<String, String> {
    // In a vault that leads to others an id begins with the one it is in, and with nothing after that it is a new item there.
    let vault = instance_of(place);
    let within = place
        .split_once('/')
        .map(|(_, within)| format!("{within}/"));
    let held = held
        .and_then(|held| held.parse::<Reference>().ok())
        .filter(|held| held.instance() == vault)
        .filter(|held| {
            let within = within.as_deref();
            within.is_none_or(|within| held.item().starts_with(within))
        });
    let field = held.as_ref().and_then(Reference::field);
    let field = field.unwrap_or("password");
    let mut writing = Writing::default();
    writing.caller = caller;
    writing.item = held.as_ref().map(|held| held.item().to_owned()).or(within);
    let mut secret = Field::new(field, item.secret.expose().as_str());
    secret.kind = Some("password".to_owned());
    writing.fields.push(secret);
    if held.is_none() {
        writing.title = Some(item.title.to_owned());
        writing.kind = Some("login".to_owned());
        if let Some(account) = item.account {
            let mut user = Field::new("username", account);
            user.public = true;
            writing.fields.push(user);
        }
    }
    let written = library
        .write(vault, writing)
        .map_err(|error| plain(&error.to_string(), MAX_TEXT))?;
    if !written.outcome.is_done() {
        return Err(match written.why {
            Some(why) => plain(&why, MAX_TEXT),
            None => "the vault did not take it".to_owned(),
        });
    }
    if let Some(held) = &held {
        return Ok(held.to_string());
    }
    let id = written.item.ok_or("the vault did not say where it is")?;
    Reference::new(vault, id)
        .and_then(|reference| reference.with_field(field))
        .map(|reference| reference.to_string())
        .map_err(|error| error.to_string())
}

/// Asks the person of a session what a vault needs to open, for so many milliseconds when there is a limit, and for
/// the relay the password is of when it is one.
#[derive(Clone)]
struct Unlocks(Weak<Session>, Option<u64>, Option<Arc<Relayed>>);

impl Unlocks {
    /// How the person answered `question`, and what they filled in; `None` when nobody is there any more.
    fn put(&self, mut question: Question) -> Option<(&'static str, Map)> {
        let session = self.0.upgrade()?;
        question.time_ms = self.1;
        let number = session.put_for(question, self.2.as_ref())?;
        let outcome = loop {
            if let Some(outcome) = session.outcome(number, LONGEST_WAIT) {
                break outcome;
            }
        };
        let values = session.take_answer(number);
        session.withdraw(number);
        Some((outcome, values))
    }

    /// Makes the store of the vault `name` when it is not there yet, with the password the person chooses for it.
    fn make_store(&self, library: &Guacara, name: &str, caller: Caller) -> Result<(), String> {
        let said = |error: guacara::Error| plain(&error.to_string(), MAX_TEXT);
        let mut unattended = caller.clone();
        unattended.attended = false;
        let stands = library.state(name, &unattended).map_err(said)?;
        if stands.state != LockState::Locked || stands.takes_secret {
            return Ok(());
        }
        let mut actions = stands.actions.into_iter();
        let Some(form) = actions
            .find(|action| action.name == SET_UP)
            .and_then(|action| action.form)
        else {
            return Ok(());
        };
        let mut why = None;
        for _ in 0..TRIES {
            let title = format!("Choose a password for the new vault {name}");
            let detail =
                "It is made to keep the password you typed, and opens with this one from now on";
            let detail = why.as_deref().unwrap_or(detail);
            let mut question = Question::new(word::PASSWORD, &title).detail(detail);
            question.schema = Some(form.clone());
            let values = match self.put(question) {
                Some((word::ANSWERED, values)) => values,
                _ => return Err(format!("no password was chosen for the vault {name}")),
            };
            let mut acting = Acting::default();
            SET_UP.clone_into(&mut acting.action);
            acting.input = Some(values.into());
            acting.caller = caller.clone();
            let made = library.act(name, acting, &caller).map_err(said)?;
            if made.outcome.is_done() {
                return Ok(());
            }
            why = made.why.map(|why| plain(&why, MAX_TEXT));
        }
        Err(why.unwrap_or_else(|| format!("the vault {name} was not made")))
    }
}

impl Asker for Unlocks {
    fn ask(&self, ask: Ask) -> Asked {
        let one = Question::new(word::PASSWORD, &ask.title);
        let whole = TryAsRef::<Map>::try_as_ref(&ask.wants)
            .and_then(|schema| TryAsRef::<str>::try_as_ref(schema.get("type")?));
        let (question, whole) = match whole {
            Some("string") => match one.filling(&[(SECRET, "Password", true)]) {
                Ok(question) => (question, false),
                Err(_) => return Asked::Nobody,
            },
            Some("object") => {
                let mut form = one;
                form.schema = Some(ask.wants);
                (form, true)
            }
            // Nothing this asks for needs a yes.
            _ => return Asked::Nobody,
        };
        let question = question.detail(&format!("The vault {} is locked", ask.instance));
        let Some((outcome, values)) = self.put(question) else {
            return Asked::Cancelled;
        };
        match outcome {
            word::ANSWERED if whole => Asked::Answered(values.into()),
            word::ANSWERED => match values.get(SECRET) {
                Some(value) => Asked::Answered(value.clone()),
                None => Asked::Declined,
            },
            word::DECLINED => Asked::Declined,
            word::TIMED_OUT => Asked::TimedOut,
            _ => Asked::Cancelled,
        }
    }
}

/// Answers the question `number` of `session` from the vaults, or has the person asked. It may wait for a vault, so it runs
/// on a thread of its own.
pub(crate) fn look_up(
    session: &Arc<Session>,
    keeper: &Keeper,
    number: u64,
    question: &Question,
    from: Option<Arc<Relayed>>,
) {
    if question.again {
        keeper.forget_tried();
    } else if let Some(reply) = keeper.give_typed(question) {
        return session.fill(number, reply);
    }
    let Some(wanted) = asks_for(question).filter(|_| keeper.may_hold(question)) else {
        if let Some(why) = keeper.of_another(question).filter(|_| !question.again) {
            session.notice(why);
        }
        return session.hand_over(number, Offered::default());
    };
    let library = match keeper.vaults.library() {
        Ok(library) => library.with_asker(Unlocks(Arc::downgrade(session), question.time_ms, from)),
        Err(why) => {
            session.notice(format!("the vaults cannot be read: {why}"));
            return session.hand_over(number, Offered::default());
        }
    };
    if question.again {
        // What was typed or given before was wrong.
        keeper.forget_given(wanted.purpose);
    } else if let Some(reference) = keeper.references.get(wanted.purpose)
        && lock(&keeper.given).insert(wanted.purpose)
    {
        let read = keeper.read(&library, reference);
        match read.and_then(|login| wanted.filled(login, keeper.account.as_deref())) {
            Ok(reply) => return session.fill(number, reply),
            Err(why) => session.notice(format!("the kept password was not used: {why}")),
        }
    }
    session.hand_over(number, keeper.offers(&library));
}

/// Answers the question `number` of `session` with the password `reference` names, which the person chose, or has them
/// asked again. It may wait for a vault, so it runs on a thread of its own.
pub(crate) fn give(
    session: &Arc<Session>,
    keeper: &Keeper,
    number: u64,
    question: &Question,
    reference: String,
    from: Option<Arc<Relayed>>,
) {
    let Some(wanted) = asks_for(question) else {
        return session.hand_over(number, Offered::default());
    };
    let library = match keeper.vaults.library() {
        Ok(library) => library.with_asker(Unlocks(Arc::downgrade(session), question.time_ms, from)),
        Err(why) => {
            session.notice(format!("the vaults cannot be read: {why}"));
            return session.hand_over(number, Offered::default());
        }
    };
    let purpose = wanted.purpose;
    let read = keeper.read(&library, &reference);
    // The account of the login that was chosen is meant.
    match read.and_then(|login| wanted.filled(login, None)) {
        Ok(reply) => {
            keeper.gave(purpose, What::Chosen(reference));
            session.fill(number, reply);
        }
        Err(why) => {
            session.notice(format!("the login was not used: {why}"));
            session.hand_over(number, keeper.offers(&library));
        }
    }
}

/// The password the record of `keeper` names, which the person of `session` may be asked to unlock.
pub(crate) fn kept_password(
    session: &Arc<Session>,
    keeper: &Keeper,
) -> Result<Secret<String>, String> {
    let library = keeper
        .vaults
        .library()
        .map_err(|why| format!("the vaults cannot be read: {why}"))?
        .with_asker(Unlocks(Arc::downgrade(session), None, None));
    let reference = keeper.references.get("password");
    let login = keeper.read(&library, reference.ok_or("no password is kept for it")?)?;
    Ok(login.secret)
}

/// Keeps what was typed or chosen in `session` and let the person in.
pub(crate) fn keep_typed(session: &Arc<Session>, keeper: &Keeper, from: Option<Arc<Relayed>>) {
    let new = std::mem::take(&mut *lock(&keeper.new));
    if new.is_empty() {
        return;
    }
    let asks = Unlocks(Arc::downgrade(session), None, from);
    let library = match keeper.vaults.library() {
        Ok(library) => library.with_asker(asks.clone()),
        Err(why) => return session.notice(format!("the password was not kept: {why}")),
    };
    for given in &new {
        if let Err(why) = keeper.keep(&library, given, &asks) {
            session.notice(format!("the password was not kept: {why}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use guacara::guacara_api::{
        Answer, Host, ItemInfo, Looked, ProviderInfo, Read, Reading, SecretProvider, Written,
    };
    use guatiao::library::{ProviderError, Registry};
    use guatiao::{FromValue, Provider, Schema};

    use super::*;

    #[test]
    fn a_server_is_that_of_every_machine_behind_it_and_of_no_other() {
        let address = "vnc+pve://pve.lan:8006/one/100";
        assert!(is_server_of("pve.lan:8006", "vnc+pve", address));
        for (machine, scheme) in [
            ("pve.lan:80", "vnc+pve"),
            ("pve.lan", "vnc+pve"),
            ("", "vnc+pve"),
            ("pve.lan:8006", "vnc"),
        ] {
            assert!(!is_server_of(machine, scheme, address), "{machine}");
        }
    }

    fn keeper(of: For) -> Keeper {
        let folder = tempfile::tempdir().unwrap();
        let config = folder.path().join("bohio-app.cfg");
        std::fs::write(&config, "").unwrap();
        let settings = crate::model::Settings::new(folder.path().join("key"))
            .collection(folder.path().join("collection.sqlite3"), Some(config));
        let core = crate::BohioApp::new(&settings).unwrap();
        let collection = Arc::clone(core.collection().unwrap());
        Keeper {
            vaults: Arc::new(Vaults::new(None)),
            collection,
            record: Some((Kind::Connection, "c".to_owned())),
            name: "c".to_owned(),
            of,
            account: Some("ana".to_owned()),
            references: BTreeMap::new(),
            given: Mutex::default(),
            new: Mutex::default(),
            tried: Mutex::default(),
            again: AtomicBool::new(false),
        }
    }

    fn password(
        kind: &str,
        machine: &str,
        account: &str,
        fields: &[(&str, &str, bool)],
    ) -> Question {
        let question = Question::new(kind, "?").at(machine, account);
        question.filling(fields).unwrap()
    }

    #[test]
    fn a_vaults_own_secret_is_read_from_a_file_and_never_taken_or_quoted_as_it_is() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("key");
        std::fs::write(&file, "the key\n").unwrap();
        let named = format!("file:{}", file.display());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode =
                |mode| std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode));
            mode(0o644).unwrap();
            assert!(own_setting(&named).unwrap_err().contains("others"));
            mode(0o600).unwrap();
        }
        assert_eq!(own_setting(&named).unwrap().expose(), "the key");
        assert!(!own_setting("hunter2").unwrap_err().contains("hunter2"));
        assert!(own_setting("file:key").unwrap_err().contains("whole path"));
        assert!(own_setting(&format!("{named}s")).is_err());
    }

    const ONE: &[(&str, &str, bool)] = &[("password", "Password", true)];

    #[test]
    fn only_a_password_of_the_machine_and_the_account_that_are_kept_is_known() {
        let keeper = keeper(For::Opened {
            scheme: "ssh".to_owned(),
            address: "ssh://[::1]:22".to_owned(),
        });
        let knows = |question: Question| keeper.may_know(&question);
        assert!(knows(password("password", "[::1]:22", "ana", ONE)));
        assert!(!knows(password("password", "[::1]:23", "ana", ONE)));
        assert!(!knows(password("password", "[::1]:22", "root", ONE)));
        assert!(!knows(password("password", "[::1]:22", "", ONE)));
        // What the far machine words itself, and what asks for two secrets or for none.
        assert!(!knows(password("prompts", "[::1]:22", "ana", ONE)));
        let two = [("username", "User name", false), ONE[0]];
        assert!(knows(password("password", "[::1]:22", "ana", &two)));
        let code = [ONE[0], ("code", "Code", true)];
        assert!(!knows(password("password", "[::1]:22", "ana", &code)));
        let open = [("password", "Password", false)];
        assert!(!knows(password("password", "[::1]:22", "ana", &open)));
        assert!(!knows(Question::new("password", "?").filling(ONE).unwrap()));
    }

    const AWAY: &str = "away";
    /// Another program's item, of no kind.
    const THEIRS: &str = "theirs";

    #[derive(Default, ToValue, FromValue, Schema)]
    #[map(default)]
    struct Told {
        /// The kind it says its item is; [`AWAY`] when it cannot look at it.
        kind: String,
    }

    /// A vault that reads its one item, and says what kind it is or fails to.
    #[derive(Provider)]
    #[provider(SecretProvider, id = "told", name = "Told", config = Told)]
    struct Vault(Told);

    impl TryFrom<Told> for Vault {
        type Error = ProviderError;
        fn try_from(told: Told) -> Result<Self, ProviderError> {
            Ok(Self(told))
        }
    }

    impl SecretProvider for Vault {
        fn describe(&self) -> Result<ProviderInfo, ProviderError> {
            Ok(ProviderInfo::default())
        }

        fn read(&self, _: Reading, _: &dyn Host) -> Result<Value, ProviderError> {
            Read::of(vec![Field::new("password", "held")]).to_answer()
        }

        fn write(&self, writing: Writing, _: &dyn Host) -> Result<Value, ProviderError> {
            let item = writing.item.unwrap_or_default();
            Written::done(Some(format!("{item}new")), None).to_answer()
        }

        fn look(&self, looking: Looking, _: &dyn Host) -> Result<Looked, ProviderError> {
            if self.0.kind == AWAY {
                return Err(ProviderError::refused("it is away"));
            }
            if self.0.kind == THEIRS {
                let mut info = ItemInfo::new(looking.item, "");
                info.foreign = true;
                return Ok(Looked::of(info));
            }
            Ok(Looked::of(ItemInfo::new(
                looking.item,
                self.0.kind.as_str(),
            )))
        }
    }

    guatiao::local_providers!(id = "told", version = "0", providers = [Vault]);

    #[test]
    fn what_a_vault_does_not_say_the_kind_of_is_not_given() {
        let keeper = keeper(For::Named(Vec::new()));
        let read = |kind: &str| keeper.read(&told(kind), "secret:home/box#password");
        for kind in ["login", THEIRS] {
            assert_eq!(read(kind).unwrap().secret.expose(), "held", "{kind}");
        }
        for kind in ["", AWAY, SESSION] {
            assert!(!read(kind).err().unwrap().contains("held"), "{kind}");
        }
    }

    /// What the vaults of `text` are with those that are there without a table: by name, whether each is one of these.
    fn with_built_in(text: &str) -> (Vaults, tempfile::TempDir) {
        let folder = tempfile::tempdir().unwrap();
        let config = folder.path().join("bohio-app.cfg");
        std::fs::write(&config, text).unwrap();
        let mut vaults = Vaults::new(Some(config));
        vaults.with_built_in = true;
        (vaults, folder)
    }

    fn outlined(vaults: &Vaults) -> Vec<(String, bool)> {
        let rows = vaults.outline().unwrap().vaults;
        rows.into_iter()
            .map(|row| (row.name, row.built_in))
            .collect()
    }

    #[test]
    fn a_local_vault_and_the_systems_are_there_without_a_table() {
        let named = |names: &[(&str, bool)]| -> Vec<(String, bool)> {
            let names = names.iter();
            names
                .map(|(name, own)| ((*name).to_owned(), *own))
                .collect()
        };
        let (vaults, folder) = with_built_in("");
        assert_eq!(
            outlined(&vaults),
            named(&[("local", true), ("system", true)])
        );
        // Its file is made when it is first needed.
        let local = vaults.vault("local").unwrap();
        assert_eq!(local.state, crate::model::VaultState::Locked);
        assert_eq!(local.actions[0].name, SET_UP);
        assert_eq!(local.places, [LOCAL]);
        assert!(!folder.path().join(LOCAL_FILE).exists());

        // A change of one is a table of that name, and without it the built-in one is back.
        let form = vaults.settings("local").unwrap();
        let saving = crate::model::VaultSaving {
            was: Some("local".to_owned()),
            name: "local".to_owned(),
            provider: form.provider,
            settings: Some(form.settings),
            revision: form.revision,
            ..crate::model::VaultSaving::default()
        };
        vaults.save(&saving).unwrap();
        assert_eq!(outlined(&vaults)[0], ("local".to_owned(), false));
        let revision = vaults.outline().unwrap().revision;
        vaults.remove("local", &revision, false).unwrap();
        assert_eq!(outlined(&vaults)[0], ("local".to_owned(), true));

        let (vaults, _folder) = with_built_in("system_vault = false\n");
        assert_eq!(outlined(&vaults), named(&[("local", true)]));
        // A file that was chosen names all there are.
        let mut vaults = with_built_in("").0;
        vaults.with_built_in = false;
        assert!(outlined(&vaults).is_empty());
    }

    #[test]
    fn what_was_typed_and_right_answers_the_same_question_again() {
        let mut first = keeper(For::Named(Vec::new()));
        first.vaults = Arc::new(Vaults::new(None));
        let another = || {
            let mut another = keeper(For::Named(Vec::new()));
            another.vaults = Arc::clone(&first.vaults);
            another
        };
        let two = [("username", "User name", false), ONE[0]];
        let asks = |account: &str| password("password", "pve:8006", account, ONE);
        let typed = |text: &str| -> BTreeMap<String, Value> {
            let fields = [("username", " root@pam "), ("password", text)];
            let fields = fields.into_iter();
            fields
                .map(|(name, value)| (name.to_owned(), Value::from(value)))
                .collect()
        };
        let both = password("password", "pve:8006", "", &two);
        first.typed(&both, &typed("held"));
        assert!(
            !another().may_know(&asks("root@pam")),
            "it was not right yet"
        );
        first.let_in();

        let second = another();
        assert!(second.may_know(&asks("root@pam")));
        assert!(!second.may_know(&asks("ana@pam")));
        assert!(!second.may_know(&password("password", "other:8006", "root@pam", ONE)));
        let given = second.give_typed(&both).unwrap().values.unwrap();
        let text = |name: &str| {
            TryAsRef::<str>::try_as_ref(&given[name])
                .unwrap()
                .to_owned()
        };
        assert_eq!(
            (text("username"), text("password")),
            ("root@pam".into(), "held".into())
        );
        assert!(second.give_typed(&both).is_none(), "once for a session");
        second.let_in();
        drop(second);

        // One that ends without having been right is not given a third time.
        let third = another();
        assert!(third.give_typed(&asks("root@pam")).is_some());
        drop(third);
        assert!(!another().may_know(&asks("root@pam")));
    }

    #[test]
    fn a_login_answers_for_the_user_name_too() {
        let two = [("username", "User name", false), ONE[0]];
        let both = password("password", "pve:8006", "", &two);
        let filled = |own: Option<&str>, known: Option<&str>| {
            let login = Login {
                account: own.map(str::to_owned),
                secret: Secret::new("held".to_owned()),
            };
            let values = asks_for(&both).unwrap().filled(login, known)?.values;
            let values = values.unwrap();
            let user = TryAsRef::<str>::try_as_ref(&values["username"]).unwrap();
            Ok::<_, String>(user.to_owned())
        };
        assert_eq!(filled(Some("ana"), None).unwrap(), "ana");
        assert_eq!(filled(Some("ana"), Some("root")).unwrap(), "root");
        assert!(filled(None, None).is_err());
    }

    #[test]
    fn why_a_kept_password_is_not_used_is_said() {
        let asks = password("password", "attic:22", "root", ONE);
        let mut keeper = keeper(For::Named(vec!["attic".to_owned()]));
        assert_eq!(keeper.of_another(&asks), None, "none is kept");
        let reference = "secret:home/box#password".to_owned();
        keeper.references.insert("password".to_owned(), reference);
        let why = keeper.of_another(&asks).unwrap();
        assert!(why.contains("root") && why.contains("ana"), "{why}");
        keeper.account = Some("root".to_owned());
        assert_eq!(keeper.of_another(&asks), None);
    }

    #[test]
    fn a_new_password_goes_in_the_vault_its_place_names() {
        let item = Item {
            title: "box",
            account: None,
            secret: &Secret::new("held".to_owned()),
        };
        let kept = |place: &str, held: Option<&str>| {
            write(&told("login"), Caller::new("test"), place, held, &item).unwrap()
        };
        assert_eq!(kept("home", None), "secret:home/new#password");
        let inner = "secret:home/work%2Fnew#password";
        assert_eq!(kept("home/work", None), inner);
        // One of another vault there is not the one it takes the place of.
        assert_eq!(kept("home/work", Some("secret:home/attic/box")), inner);
        let held = "secret:home/work%2Fbox#password";
        assert_eq!(kept("home/work", Some(held)), held);
    }

    /// A library with the vault `home`, whose items are of `kind`.
    fn told(kind: &str) -> Guacara {
        let mut registry = Registry::new("bohio-app", "0");
        registry.register_local("told", library).unwrap();
        let mut settings = guacara::Settings::default();
        let mut instance = guacara::InstanceSettings {
            provider: "told".to_owned(),
            ..Default::default()
        };
        instance.settings.set("kind", Value::from(kind));
        settings.instances.insert("home".to_owned(), instance);
        let builder = Guacara::builder().registry(registry).settings(settings);
        builder.build().unwrap()
    }

    #[test]
    fn a_source_is_asked_for_the_machine_its_settings_name() {
        let keeper = keeper(For::Named(vec!["attic".to_owned()]));
        assert!(keeper.may_know(&password("password", "attic:443", "ana", ONE)));
        assert!(keeper.may_know(&password("password", "attic", "ana", ONE)));
        assert!(!keeper.may_know(&password("password", "cellar:443", "ana", ONE)));
    }
}
