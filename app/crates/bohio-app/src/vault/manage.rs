//! What an app does with the vaults of `bohio-app.cfg`: lists, checks, opens and changes them. No secret leaves: a
//! setting that may hold one is answered as [`PLACEHOLDER`], and no error says a value.

use std::collections::BTreeMap;
use std::fmt::Display;
use std::path::Path;

use bohio_app_collection::{NotToml, VaultChangeError, VaultFiles, VaultTable};
use guacara::guacara_api::question::{MAX_TEXT, plain};
use guacara::guacara_api::{
    self as api, Caller, ItemInfo, Listing, LockState, Outcome, Reference, SettingUse,
};
use guacara::{Guacara, InstanceSettings};
use guatiao::schema::{SchemaRef, UnredactError, inline_refs, redact, unredact};
use guatiao::{Alloc, FromValue, List, Map, TryAsMut, TryAsRef, Value};

use super::{Built, Item, Vaults, builder, instance, lock};
use crate::model::{
    VaultActing, VaultAction, VaultAnswer, VaultForm, VaultKeeping, VaultList, VaultLogin,
    VaultLogins, VaultOutcome, VaultProvider, VaultProviders, VaultRow, VaultSaving, VaultShut,
    VaultState, VaultUnlocking,
};

/// What stands where a vault's settings may keep a secret.
const PLACEHOLDER: &str = "\u{1}bohio-held\u{1}";

/// Why a vault call did not do something.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum VaultError {
    /// The request cannot be used as it is.
    #[error("{0}")]
    BadRequest(String),
    /// No vault of that name.
    #[error("{0}")]
    NotThere(String),
    /// The file changed since it was read.
    #[error("{0}")]
    Changed(String),
    /// It is not done: the file, the provider or the system says no.
    #[error("{0}")]
    Refused(String),
}

impl From<VaultChangeError> for VaultError {
    fn from(error: VaultChangeError) -> Self {
        let words = error.to_string();
        match error {
            VaultChangeError::Changed(_) => Self::Changed(words),
            VaultChangeError::Taken(_) => Self::BadRequest(words),
            VaultChangeError::NotThere(_) => Self::NotThere(words),
            _ => Self::Refused(words),
        }
    }
}

fn said(error: &impl Display) -> String {
    plain(&error.to_string(), MAX_TEXT)
}

fn refused(error: impl Display) -> VaultError {
    VaultError::Refused(said(&error))
}

fn not_there(name: &str) -> VaultError {
    VaultError::NotThere(said(&format!("there is no vault named {name:?}")))
}

fn caller(attended: bool) -> Caller {
    let mut caller = Caller::new("bohio-app");
    caller.attended = attended;
    caller
}

/// Where a table comes from.
#[derive(Clone, PartialEq)]
enum Origin {
    /// The file that is written.
    Written,
    /// The system's file, which this is.
    Systems(String),
    /// No file: it is there from the start.
    BuiltIn,
}

impl Origin {
    fn fixed(&self) -> Option<String> {
        match self {
            Self::Systems(file) => Some(file.clone()),
            _ => None,
        }
    }
}

/// The tables in use by name, each with where it comes from.
type Tables = BTreeMap<String, (VaultTable, Origin)>;

fn shown_path(file: &Path) -> String {
    file.display().to_string()
}

/// One vault as the file and the library hold it.
struct One {
    built: Built,
    name: String,
    table: VaultTable,
    origin: Origin,
}

impl One {
    fn row(&self) -> VaultRow {
        row(&self.built, &self.name, &self.table, &self.origin)
    }

    /// The row of a vault the library took, else why it did not.
    fn taken(&self) -> Result<(), String> {
        match self.built.broken.get(&self.name) {
            Some(why) => Err(why.clone()),
            None => Ok(()),
        }
    }

    fn answer(
        &self,
        outcome: VaultOutcome,
        why: Option<String>,
        form: Option<Value>,
    ) -> VaultAnswer {
        VaultAnswer {
            outcome,
            why,
            form,
            vault: self.row(),
        }
    }
}

/// What is known of the vault `name` without asking it: its provider, and why its table cannot be used.
fn unasked(built: &Built, name: &str, table: &VaultTable, origin: &Origin) -> VaultRow {
    let library = &built.library;
    let provider_name = library
        .providers()
        .into_iter()
        .find(|entry| entry.id == table.provider)
        .map_or_else(|| table.provider.clone(), |entry| entry.name);
    let why = built.broken.get(name).cloned();
    VaultRow {
        name: name.to_owned(),
        provider: table.provider.clone(),
        provider_name,
        title: None,
        state: match why {
            Some(_) => VaultState::Broken,
            None => VaultState::Unknown,
        },
        why,
        takes_secret: false,
        can_lock: false,
        can_write: false,
        places: Vec::new(),
        locks_in: None,
        actions: Vec::new(),
        fixed: origin.fixed(),
        built_in: *origin == Origin::BuiltIn,
    }
}

/// How the vault `name` stands; nobody is asked anything for it.
fn row(built: &Built, name: &str, table: &VaultTable, origin: &Origin) -> VaultRow {
    let library = &built.library;
    let mut row = unasked(built, name, table, origin);
    if row.why.is_some() {
        return row;
    }
    let caller = caller(false);
    let info = match library.describe(name, &caller) {
        Ok(info) => info,
        Err(error) => {
            row.state = VaultState::Broken;
            row.why = Some(said(&error));
            return row;
        }
    };
    row.title = Some(plain(&info.title, MAX_TEXT));
    row.can_lock = info.can_lock;
    row.can_write = info.can_write;
    row.places = super::places(library, name, &caller);
    match library.state(name, &caller) {
        Ok(stands) => {
            row.state = state(&stands.state);
            row.why = stands.why.map(|why| plain(&why, MAX_TEXT));
            row.takes_secret = stands.takes_secret;
            row.locks_in = stands
                .locks_in
                .map(|seconds| u32::try_from(seconds).unwrap_or(u32::MAX));
            row.actions = stands
                .actions
                .into_iter()
                .map(|action| VaultAction {
                    title: plain(action.title.as_deref().unwrap_or(&action.name), MAX_TEXT),
                    name: action.name,
                    form: action.form,
                })
                .collect();
        }
        Err(error) => {
            row.state = VaultState::Unknown;
            row.why = Some(said(&error));
        }
    }
    row
}

fn state(state: &LockState) -> VaultState {
    match state {
        LockState::Unlocked => VaultState::Unlocked,
        LockState::Locked => VaultState::Locked,
        LockState::Unavailable => VaultState::Unavailable,
        _ => VaultState::Unknown,
    }
}

fn outcome(outcome: &Outcome) -> VaultOutcome {
    match outcome {
        Outcome::Done => VaultOutcome::Done,
        Outcome::Refused => VaultOutcome::Refused,
        Outcome::NeedsInput => VaultOutcome::NeedsInput,
        Outcome::Waiting => VaultOutcome::Waiting,
        Outcome::Locked => VaultOutcome::Locked,
        Outcome::Unavailable => VaultOutcome::Unavailable,
        Outcome::Unreachable => VaultOutcome::Unreachable,
        Outcome::Conflict => VaultOutcome::Conflict,
        _ => VaultOutcome::Other,
    }
}

/// Whether a provider of this schema is offered: a demonstration's is only in a build for development.
fn offered(schema: Option<&Value>, development: bool) -> bool {
    development || schema.is_none_or(|schema| SettingUse::DemonstrationItems.find(schema).is_none())
}

/// Whether `text` says where a secret is kept and so is none itself.
fn names_a_secret(text: &str) -> bool {
    text.parse::<Reference>().is_ok()
        || text
            .strip_prefix("file:")
            .is_some_and(|path| Path::new(path).is_absolute())
}

/// Puts back, where `redacted` holds the placeholder, each setting of `stored` that names where a secret is kept.
fn show_names(redacted: &mut Value, stored: &Value) {
    if TryAsRef::<str>::try_as_ref(&*redacted) == Some(PLACEHOLDER) {
        if let Some(text) = TryAsRef::<str>::try_as_ref(stored)
            && names_a_secret(text)
        {
            *redacted = Value::from(text);
        }
        return;
    }
    if let (Some(map), Some(kept)) = (
        TryAsMut::<Map>::try_as_mut(redacted),
        TryAsRef::<Map>::try_as_ref(stored),
    ) {
        for (key, member) in map.iter_mut() {
            if let Some(other) = kept.get(key) {
                show_names(member, other);
            }
        }
    } else if let (Some(list), Some(kept)) = (
        TryAsMut::<List>::try_as_mut(redacted),
        TryAsRef::<List>::try_as_ref(stored),
    ) {
        for (member, other) in list.iter_mut().zip(kept.iter()) {
            show_names(member, other);
        }
    }
}

/// A copy of `settings` in memory that is wiped.
fn copied(settings: &Map) -> Result<Value, VaultError> {
    settings
        .clone_in(Alloc::wiping())
        .map(Value::from)
        .map_err(|_| refused("the settings could not be copied"))
}

/// The provider's schema as a form reads it, with no reference left in it.
fn inlined(library: &Guacara, provider: &str) -> Option<Value> {
    let schema = library.settings_schema(provider)?;
    inline_refs(&schema).ok()
}

/// The settings as a form shows them. With no schema to say which are secrets, none is shown.
fn shown(schema: Option<&Value>, settings: &Map) -> Result<Value, VaultError> {
    let Some(reader) = schema.and_then(SchemaRef::new) else {
        return Ok(Value::from(Map::new()));
    };
    let value = copied(settings)?;
    let mut redacted = redact(reader, &value, PLACEHOLDER)
        .map_err(|_| refused("the settings could not be redacted"))?;
    show_names(&mut redacted, &value);
    Ok(redacted)
}

/// The table `saving` asks for, with what `stored` holds put back where the form left the placeholder.
fn merged(
    library: &Guacara,
    stored: Option<&VaultTable>,
    saving: &VaultSaving,
) -> Result<VaultTable, VaultError> {
    // What is kept for one provider is not another's.
    let kept = stored.filter(|stored| stored.provider == saving.provider);
    let kept = match kept {
        Some(table) => copied(&table.settings)?,
        None => Value::from(Map::new()),
    };
    let submitted = match &saving.settings {
        Some(value) => value
            .clone_in(Alloc::wiping())
            .map_err(|_| refused("the settings could not be copied"))?,
        None => Value::from(Map::new()),
    };
    let schema = inlined(library, &saving.provider);
    let settings = match schema.as_ref().and_then(SchemaRef::new) {
        Some(reader) => unredact(reader, &submitted, &kept, PLACEHOLDER)
            .map_err(|error| VaultError::BadRequest(to_type_again(reader, &error)))?,
        None => submitted,
    };
    let mut table = VaultTable::default();
    table.provider.clone_from(&saving.provider);
    table.settings = Map::from_value(&settings)
        .map_err(|_| VaultError::BadRequest("the settings are not a map".to_owned()))?;
    table.unlock_with = match saving.unlock_with.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(PLACEHOLDER) => stored.and_then(|stored| stored.unlock_with.clone()),
        Some(text) => Some(text.to_owned()),
    };
    Ok(table)
}

/// Which secrets the form must bring again, by the titles the person sees: one kept for an address that changed is not
/// sent to the new one.
fn to_type_again(schema: SchemaRef<'_>, error: &UnredactError) -> String {
    let title = |key: &str| match schema.find(key).map(|field| field.title()) {
        Some(title) if !title.is_empty() => title.to_owned(),
        _ => key.to_owned(),
    };
    let UnredactError::Refused(bound) = error else {
        return "the settings could not be read".to_owned();
    };
    let each: Vec<String> = bound
        .iter()
        .map(|bound| match &bound.by {
            Some(by) => format!("{} (because {} changed)", title(&bound.key), title(by)),
            None => format!("{} (nothing is kept for it)", title(&bound.key)),
        })
        .collect();
    format!("type these again: {}", each.join(", "))
}

/// The name a new or renamed vault can have: one a reference can say.
fn usable_name(name: &str) -> Result<String, VaultError> {
    let name = name.trim();
    let bad = |why: &str| Err(VaultError::BadRequest(why.to_owned()));
    if name.is_empty() {
        return bad("a vault needs a name");
    }
    if name.contains('/') {
        return bad("a vault's name cannot hold a slash");
    }
    let said = Reference::new(name, "item").ok();
    let back = said.and_then(|said| said.to_string().parse::<Reference>().ok());
    if back.is_none_or(|back| back.instance() != name) {
        return bad("no reference could say that name");
    }
    Ok(name.to_owned())
}

/// What [`Vaults::checked`] found good: the table to write under `name`, in place of the one named `was`.
struct Checked {
    was: Option<String>,
    name: String,
    table: VaultTable,
}

impl Vaults {
    fn files(&self) -> Result<VaultFiles, VaultError> {
        VaultFiles::find(self.config.as_deref()).map_err(refused)
    }

    fn tables(&self, files: &VaultFiles) -> Result<Tables, VaultError> {
        let (system, own) = files.read().map_err(refused)?;
        let said = own.system_vault.or(system.system_vault);
        let built_in = self.built_in(said, &files.own).into_iter();
        let mut tables: Tables = built_in
            .map(|(name, table)| (name.to_owned(), (table, Origin::BuiltIn)))
            .collect();
        let from = files.system.as_deref().map(shown_path).unwrap_or_default();
        let system = system.vault.into_iter();
        tables.extend(system.map(|(name, table)| (name, (table, Origin::Systems(from.clone())))));
        let own = own.vault.into_iter();
        tables.extend(own.map(|(name, table)| (name, (table, Origin::Written))));
        Ok(tables)
    }

    fn one(&self, name: &str) -> Result<One, VaultError> {
        let (table, origin) = self
            .tables(&self.files()?)?
            .remove(name)
            .ok_or_else(|| not_there(name))?;
        Ok(One {
            built: self.current().map_err(VaultError::Refused)?,
            name: name.to_owned(),
            table,
            origin,
        })
    }

    /// The providers there are, each with the schema of its settings.
    ///
    /// # Errors
    ///
    /// [`VaultError::Refused`] when `bohio-app.cfg` cannot be read.
    pub fn providers(&self) -> Result<VaultProviders, VaultError> {
        let library = self.library().map_err(VaultError::Refused)?;
        let providers = library
            .providers()
            .into_iter()
            .filter(|entry| {
                let schema = library.settings_schema(&entry.id);
                offered(schema.as_ref(), cfg!(debug_assertions))
            })
            .map(|entry| VaultProvider {
                settings: inlined(&library, &entry.id),
                id: entry.id,
                name: entry.name,
                available: entry.available,
                why: entry.why.map(|why| plain(&why, MAX_TEXT)),
            })
            .collect();
        Ok(VaultProviders { providers })
    }

    /// The vaults and how each stands. Nobody is asked anything for it.
    ///
    /// # Errors
    ///
    /// [`VaultError::Refused`] when a file cannot be read; a vault that cannot be used is a row that says why.
    pub fn list(&self) -> Result<VaultList, VaultError> {
        self.listed(row)
    }

    /// [`Vaults::list`] with no vault asked how it stands, so that it answers at once whatever a vault does.
    ///
    /// # Errors
    ///
    /// As [`Vaults::list`].
    pub fn outline(&self) -> Result<VaultList, VaultError> {
        self.listed(unasked)
    }

    fn listed(
        &self,
        row: fn(&Built, &str, &VaultTable, &Origin) -> VaultRow,
    ) -> Result<VaultList, VaultError> {
        let files = self.files()?;
        // Read before the tables: a change in between is then refused, not overwritten.
        let revision = files.revision().map_err(refused)?;
        let tables = self.tables(&files)?;
        let toml = files.is_toml().map_err(refused)?;
        let built = self.current().map_err(VaultError::Refused)?;
        let vaults = tables
            .into_iter()
            .map(|(name, (table, origin))| row(&built, &name, &table, &origin))
            .collect();
        Ok(VaultList {
            file: shown_path(&files.own),
            revision,
            toml,
            vaults,
        })
    }

    /// How the vault `name` stands now.
    ///
    /// # Errors
    ///
    /// [`VaultError::NotThere`] for a name no table has, [`VaultError::Refused`] when a file cannot be read.
    pub fn vault(&self, name: &str) -> Result<VaultRow, VaultError> {
        self.one(name).map(|one| one.row())
    }

    /// The settings of the vault `name` for a form, with what may be a secret left out.
    ///
    /// # Errors
    ///
    /// As [`Vaults::vault`].
    pub fn settings(&self, name: &str) -> Result<VaultForm, VaultError> {
        let files = self.files()?;
        let revision = files.revision().map_err(refused)?;
        let (table, origin) = self
            .tables(&files)?
            .remove(name)
            .ok_or_else(|| not_there(name))?;
        let toml = files.is_toml().map_err(refused)?;
        let library = self.library().map_err(VaultError::Refused)?;
        let schema = inlined(&library, &table.provider);
        let settings = shown(schema.as_ref(), &table.settings)?;
        let unlock_with = table.unlock_with.map(|text| {
            if names_a_secret(&text) {
                text
            } else {
                PLACEHOLDER.to_owned()
            }
        });
        Ok(VaultForm {
            name: name.to_owned(),
            provider: table.provider,
            settings,
            placeholder: PLACEHOLDER.to_owned(),
            unlock_with,
            revision,
            toml,
            fixed: origin.fixed(),
        })
    }

    /// Whether `saving` could be kept. Nothing is written, built or asked.
    ///
    /// # Errors
    ///
    /// Why it could not.
    pub fn check(&self, saving: &VaultSaving) -> Result<(), VaultError> {
        self.checked(saving).map(drop)
    }

    fn checked(&self, saving: &VaultSaving) -> Result<Checked, VaultError> {
        let name = usable_name(&saving.name)?;
        let mut was = saving.was.clone().filter(|was| !was.is_empty());
        let mut tables = self.tables(&self.files()?)?;
        let mut built_in = false;
        let stored = match &was {
            None => None,
            Some(was) => match tables.remove(was).ok_or_else(|| not_there(was))? {
                (table, Origin::Systems(file)) => {
                    drop(table);
                    return Err(VaultError::Refused(said(&format!(
                        "{file}: the vault {was:?} is the system's, and is changed in that file"
                    ))));
                }
                (table, origin) => {
                    built_in = origin == Origin::BuiltIn;
                    Some(table)
                }
            },
        };
        // A new table goes over the built-in one.
        let taken = tables.get(&name);
        if taken.is_some_and(|(_, origin)| *origin != Origin::BuiltIn) {
            return Err(VaultError::BadRequest(said(&format!(
                "there is a vault named {name:?} already"
            ))));
        }
        let built = self.current().map_err(VaultError::Refused)?;
        let table = merged(&built.library, stored.as_ref(), saving)?;
        let settings = instance(&name, &table).map_err(VaultError::BadRequest)?;
        built
            .library
            .check_instance(&name, &settings)
            .map_err(refused)?;
        no_circle(built, was.as_deref(), &name, settings)?;
        if built_in {
            // No file has it to be changed: it is written as a new one.
            was = None;
        }
        Ok(Checked { was, name, table })
    }

    /// Keeps `saving` in the written file, after [`Vaults::check`].
    ///
    /// # Errors
    ///
    /// [`VaultError::Changed`] when the file is not the one `saving` was made from, else what [`Vaults::check`] says or why
    /// the file was not written. It is left as it was then.
    pub fn save(&self, saving: &VaultSaving) -> Result<(), VaultError> {
        let _one = lock(&self.writing);
        let files = self.files()?;
        // Looked at first: what else is wrong with a stale form would only mislead.
        if files.revision().map_err(refused)? != saving.revision {
            return Err(VaultChangeError::Changed(files.own).into());
        }
        let checked = self.checked(saving)?;
        files.change(
            &saving.revision,
            checked.was.as_deref(),
            Some((&checked.name, &checked.table)),
            otherwise(saving.write_whole),
        )?;
        if let Some(was) = &checked.was {
            self.forget_tokens(was);
        }
        self.forget_tokens(&checked.name);
        Ok(())
    }

    /// Takes the vault `name` out of the written file. What the vault keeps stays where it is.
    ///
    /// # Errors
    ///
    /// As [`Vaults::save`].
    pub fn remove(&self, name: &str, revision: &str, write_whole: bool) -> Result<(), VaultError> {
        let _one = lock(&self.writing);
        self.files()?
            .change(revision, Some(name), None, otherwise(write_whole))?;
        self.forget_tokens(name);
        Ok(())
    }

    /// Opens the vault `name` with what the person gave. An answer that needs input has a form to fill and give with
    /// the next call.
    ///
    /// # Errors
    ///
    /// As [`Vaults::vault`]. A vault that did not open says so in the answer.
    pub fn unlock(&self, name: &str, unlocking: VaultUnlocking) -> Result<VaultAnswer, VaultError> {
        let one = self.one(name)?;
        if let Err(why) = one.taken() {
            return Ok(one.answer(VaultOutcome::Unavailable, Some(why), None));
        }
        let key = (name.to_owned(), String::new());
        let mut request = api::Unlocking::default();
        request.secret = unlocking.secret;
        request.input = unlocking.input;
        request.token = lock(&self.held).remove(&key);
        request.caller = caller(true);
        Ok(match one.built.library.unlock(name, request) {
            Ok(unlocked) => {
                if let Some(token) = unlocked.token {
                    lock(&self.held).insert(key, token);
                }
                let why = unlocked.why.map(|why| plain(&why, MAX_TEXT));
                one.answer(outcome(&unlocked.outcome), why, unlocked.form)
            }
            Err(error) => one.answer(VaultOutcome::Unavailable, Some(said(&error)), None),
        })
    }

    /// Does one of the actions the vault's row lists, such as making its store.
    ///
    /// # Errors
    ///
    /// As [`Vaults::unlock`]; [`VaultError::BadRequest`] with no action named.
    pub fn act(&self, name: &str, acting: VaultActing) -> Result<VaultAnswer, VaultError> {
        if acting.action.is_empty() {
            return Err(VaultError::BadRequest("no action is named".to_owned()));
        }
        let one = self.one(name)?;
        if let Err(why) = one.taken() {
            return Ok(one.answer(VaultOutcome::Unavailable, Some(why), None));
        }
        let key = (name.to_owned(), acting.action.clone());
        let mut request = api::Acting::default();
        request.action = acting.action;
        request.input = acting.input;
        request.token = lock(&self.held).remove(&key);
        request.caller = caller(true);
        Ok(match one.built.library.act(name, request, &caller(true)) {
            Ok(acted) => {
                if let Some(token) = acted.token {
                    lock(&self.held).insert(key, token);
                }
                let why = acted.why.map(|why| plain(&why, MAX_TEXT));
                one.answer(outcome(&acted.outcome), why, acted.form)
            }
            Err(error) => one.answer(VaultOutcome::Unavailable, Some(said(&error)), None),
        })
    }

    /// Keeps a password in the vault `name`, which is open, and answers the reference to it.
    ///
    /// # Errors
    ///
    /// [`VaultError::NotThere`], [`VaultError::BadRequest`] without a password, and [`VaultError::Refused`] when the vault
    /// does not take it.
    pub fn keep(&self, name: &str, keeping: &VaultKeeping) -> Result<String, VaultError> {
        let given = keeping.secret.as_ref();
        let secret = given.filter(|secret| !secret.expose().is_empty());
        let secret =
            secret.ok_or_else(|| VaultError::BadRequest("there is no password".to_owned()))?;
        let one = self.one(super::instance_of(name))?;
        one.taken().map_err(VaultError::Refused)?;
        let item = Item {
            title: &keeping.title,
            account: keeping.account.as_deref(),
            secret,
        };
        let held = keeping.replaces.as_deref();
        super::write(&one.built.library, caller(true), name, held, &item)
            .map_err(VaultError::Refused)
    }

    /// The logins of the vault `name` that hold a password. Of one that leads to others, those of the others that are open.
    ///
    /// # Errors
    ///
    /// As [`Vaults::vault`]; [`VaultError::Refused`] when it does not list them.
    pub fn logins(&self, name: &str) -> Result<VaultLogins, VaultError> {
        let one = self.one(name)?;
        one.taken().map_err(VaultError::Refused)?;
        let (library, caller) = (&one.built.library, caller(true));
        let told = library.vaults(name, &caller).map(|told| told.vaults);
        let mut told = told.unwrap_or_default();
        told.retain(|each| !each.name.is_empty());
        let mut listing = Listing::default();
        listing.caller = caller;
        // Each page may be read from a server anew.
        listing.limit = Some(1000);
        let shut = told
            .iter()
            .filter(|each| each.state != LockState::Unlocked)
            .map(|each| VaultShut {
                name: plain(&each.name, MAX_TEXT),
                state: state(&each.state),
            });
        let mut found = VaultLogins {
            shut: shut.collect(),
            ..VaultLogins::default()
        };
        let within: Vec<String> = told.into_iter().map(|each| each.name).collect();
        loop {
            let page = library.list(name, listing.clone()).map_err(refused)?;
            if !page.outcome.is_done() {
                let why = page.why.map(|why| plain(&why, MAX_TEXT));
                let why = why.unwrap_or_else(|| "the vault did not say what it holds".to_owned());
                // One of several that is locked ends the listing of them all, after what the open ones hold.
                let locked = matches!(page.outcome, Outcome::Locked | Outcome::Unavailable);
                if locked && !found.shut.is_empty() {
                    return Ok(found);
                }
                if found.logins.is_empty() {
                    return Err(VaultError::Refused(why));
                }
                found.why = Some(why);
                return Ok(found);
            }
            let logins = page.items.iter();
            let logins = logins.filter_map(|item| login(name, &within, item));
            found.logins.extend(logins);
            match page
                .next
                .filter(|next| listing.after.as_ref() != Some(next))
            {
                Some(next) => listing.after = Some(next),
                None => return Ok(found),
            }
        }
    }

    /// Locks the vault `name` again, and forgets the passwords that were typed.
    ///
    /// # Errors
    ///
    /// As [`Vaults::vault`]; [`VaultError::Refused`] when it did not lock.
    pub fn lock(&self, name: &str) -> Result<VaultRow, VaultError> {
        lock(&self.typed).clear();
        let one = self.one(name)?;
        one.taken().map_err(VaultError::Refused)?;
        self.forget_tokens(name);
        one.built
            .library
            .lock(name, &caller(true))
            .map_err(refused)?;
        Ok(one.row())
    }
}

/// The login that `item` of the vault `name` is; `None` for what holds no password, or what would not be given to a machine.
fn login(name: &str, within: &[String], item: &ItemInfo) -> Option<VaultLogin> {
    if !super::may_be_given(item) {
        return None;
    }
    let passwords = || {
        let fields = item.fields.iter();
        fields.filter(|field| !field.public && field.kind == "password")
    };
    let field = passwords()
        .find(|field| field.main)
        .or_else(|| passwords().next())?;
    let reference = Reference::new(name, item.id.as_str()).ok()?;
    let reference = reference.with_field(field.name.as_str()).ok()?;
    let within = within.iter().filter(|each| {
        let rest = item.id.strip_prefix(each.as_str());
        !each.is_empty() && rest.is_some_and(|rest| rest.starts_with('/'))
    });
    Some(VaultLogin {
        reference: reference.to_string(),
        title: plain(item.title.as_deref().unwrap_or(&item.id), MAX_TEXT),
        account: item.username.clone().filter(|user| !user.is_empty()),
        hosts: item.hosts.clone(),
        vault: within.max_by_key(|each| each.len()).cloned(),
        foreign: item.foreign,
    })
}

fn otherwise(write_whole: bool) -> NotToml {
    if write_whole {
        NotToml::WriteWhole
    } else {
        NotToml::Refuse
    }
}

/// Refuses `settings` when the vaults would need each other in a circle with it.
fn no_circle(
    built: Built,
    was: Option<&str>,
    name: &str,
    settings: InstanceSettings,
) -> Result<(), VaultError> {
    let mut instances = built.applied;
    if let Some(was) = was {
        instances.remove(was);
    }
    instances.insert(name.to_owned(), settings);
    let all = guacara::Settings {
        libraries: built.libraries,
        instances,
        ..guacara::Settings::default()
    };
    builder(all).build().map(drop).map_err(refused)
}

#[cfg(test)]
mod tests {
    use guatiao::Schema;

    use super::*;

    #[derive(Schema)]
    #[expect(dead_code, reason = "only its schema is read")]
    struct Shown {
        /// Items to show the app with.
        #[schema(annotate("x-guacara-use", SettingUse::DEMONSTRATION_ITEMS))]
        items: Option<String>,
    }

    #[test]
    fn a_demonstrations_provider_is_offered_to_development_alone() {
        let schema = Shown::schema().unwrap();
        assert!(SettingUse::DemonstrationItems.find(&schema).is_some());
        assert!(offered(Some(&schema), true));
        assert!(!offered(Some(&schema), false));
        assert!(offered(None, false));
    }
}
