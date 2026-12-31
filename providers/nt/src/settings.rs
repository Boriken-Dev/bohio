// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `[source.<name>]` of an nt source: the address, the account, and a table for each part with what is only its own.
//! A table's keys are those of that part's own settings type, so nothing of them is written again here.

use std::marker::PhantomData;

use bohio_api::guatiao::library::ProviderError;
use bohio_api::guatiao::schema::{KindBuilder, vocab};
use bohio_api::guatiao::{
    Alloc, FromValue, Kinds, Map, MapError, Schema, Secret, Status, ToValue, TryAsRef, Value,
    ValueError,
};
use bohio_rdp::RdpConfig;
use bohio_smb::SmbSettings;
use bohio_winrm::WinrmSettings;

/// The keys of a part's settings that the source gives to every part.
const ACCOUNT: [&str; 5] = ["host", "connect_to", "user", "domain", "password"];
/// The key of every table that turns its part off.
const ENABLED: &str = "enabled";

/// `[source.<name>]` of an nt source. `host` and `user` are needed; every other key has a default.
#[derive(ToValue, FromValue, Schema, Debug, Clone)]
#[map(crate = ::bohio_api::guatiao)]
#[non_exhaustive]
pub struct NtSettings {
    /// The machine's name or address.
    #[schema(title = "Address", destination)]
    pub host: String,
    /// The account every part signs in with: a name, `DOMAIN\name` or `name@domain`.
    #[schema(title = "User name")]
    pub user: String,
    /// The account's domain, when `user` does not name it.
    #[schema(title = "Domain")]
    pub domain: Option<String>,
    /// Where the account's password is kept (`file:PATH` or `credential:NAME`), never the password. Left out, whoever
    /// opens the desktop or a terminal is asked for it.
    #[schema(title = "Password", sensitive)]
    pub password: Option<Secret<String>>,
    /// The desktop, over RDP: the settings of the `rdp` provider, and `enabled`.
    #[schema(title = "Desktop (RDP)")]
    pub rdp: Option<Table<RdpConfig>>,
    /// Commands, the prompt and power, over WinRM: the settings of the `winrm` provider, and `enabled`.
    #[schema(title = "Commands, prompt and power (WinRM)")]
    pub winrm: Option<Table<WinrmSettings>>,
    /// Files, over SMB: the settings of the `smb` provider, `shares` for several of them, and `enabled`.
    #[schema(title = "Files (SMB)")]
    pub smb: Option<Table<SmbSettings>>,
}

/// A part's settings type, as a table of an nt source.
pub trait Part: Schema + FromValue {
    /// The table's key.
    const KEY: &'static str;
    /// Keys of the table that the source reads itself, beside the type's.
    const OWN: &'static [&'static str] = &[];
    /// Keys the type needs that the table may leave out.
    const OPTIONAL: &'static [&'static str] = &[];

    /// Describes the keys of [`Part::OWN`].
    ///
    /// # Errors
    ///
    /// A description that cannot be built.
    fn describe_own(properties: &mut Map, alloc: Alloc) -> Result<(), ValueError> {
        let _ = (properties, alloc);
        Ok(())
    }
}

impl Part for RdpConfig {
    const KEY: &'static str = "rdp";
}

impl Part for WinrmSettings {
    const KEY: &'static str = "winrm";
}

impl Part for SmbSettings {
    const KEY: &'static str = "smb";
    const OWN: &'static [&'static str] = &["shares"];
    const OPTIONAL: &'static [&'static str] = &["share"];

    fn describe_own(properties: &mut Map, alloc: Alloc) -> Result<(), ValueError> {
        let shares = <Option<Vec<String>>>::kind(alloc)
            .title("Shares, each a folder at the top")
            .finish()?;
        properties.set("shares", shares);
        Ok(())
    }
}

/// The table of one part as it was written, less nothing: it is read when the source is built.
pub struct Table<T> {
    keys: Map,
    of: PhantomData<fn() -> T>,
}

impl<T> Table<T> {
    /// A table with `keys`, for an embedder.
    #[must_use]
    pub fn new(keys: Map) -> Self {
        Self {
            keys,
            of: PhantomData,
        }
    }
}

impl<T> Clone for Table<T> {
    fn clone(&self) -> Self {
        Self::new(self.keys.clone())
    }
}

impl<T> core::fmt::Debug for Table<T> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_list().entries(self.keys.keys()).finish()
    }
}

impl<T> ToValue for Table<T> {
    fn to_value_in(&self, alloc: Alloc) -> Result<Value, ValueError> {
        self.keys.to_value_in(alloc)
    }
}

impl<T> FromValue for Table<T> {
    const KINDS: Kinds = Map::KINDS;

    fn from_value(value: &Value) -> Result<Self, MapError> {
        Map::from_value(value).map(Self::new)
    }
}

impl<T: Part> Schema for Table<T> {
    fn kind(alloc: Alloc) -> KindBuilder {
        // Only a part whose own description cannot be built leaves the table undescribed.
        table_kind::<T>(alloc).unwrap_or_else(|| KindBuilder::any_in(alloc))
    }
}

/// The properties and the required keys of the table of `T`.
fn described<T: Part>(alloc: Alloc) -> Option<(Map, Vec<String>)> {
    let document = T::schema_in(alloc).ok()?;
    let document = TryAsRef::<Map>::try_as_ref(&document)?;
    let mut properties = TryAsRef::<Map>::try_as_ref(document.get(vocab::PROPERTIES)?)?
        .clone_in(alloc)
        .ok()?;
    for key in ACCOUNT {
        properties.remove(key);
    }
    let enabled = KindBuilder::bool_in(alloc)
        .title("Offered")
        .option(vocab::DEFAULT, true)
        .finish()
        .ok()?;
    properties.set(ENABLED, enabled);
    T::describe_own(&mut properties, alloc).ok()?;
    let required = document
        .get(vocab::REQUIRED)
        .and_then(|value| Vec::<String>::from_value(value).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|key| !ACCOUNT.contains(&key.as_str()) && !T::OPTIONAL.contains(&key.as_str()))
        .collect();
    Some((properties, required))
}

fn table_kind<T: Part>(alloc: Alloc) -> Option<KindBuilder> {
    let (properties, required) = described::<T>(alloc)?;
    let kind = KindBuilder::map_in(alloc, Vec::new()).option(vocab::PROPERTIES, properties);
    if required.is_empty() {
        return Some(kind);
    }
    Some(kind.option(vocab::REQUIRED, required.to_value_in(alloc).ok()?))
}

fn refuse(message: &str) -> ProviderError {
    ProviderError::new(Status::GUATIAO_ERR_BAD_VALUE, message)
}

/// A table taken apart: whether its part is offered, and the keys that are left.
fn written<T: Part>(table: Option<&Table<T>>) -> Result<(bool, Map), ProviderError> {
    let mut keys = table.map(|table| table.keys.clone()).unwrap_or_default();
    let known = described::<T>(Alloc::rust())
        .ok_or_else(|| refuse(&format!("{}: its settings cannot be described", T::KEY)))?
        .0;
    for key in keys.keys() {
        if ACCOUNT.contains(&key) {
            return Err(refuse(&format!(
                "`{}.{key}` is not a setting: the address and the account are the source's own",
                T::KEY
            )));
        }
        if !known.contains_key(key) {
            return Err(refuse(&format!("`{}.{key}` is not a setting", T::KEY)));
        }
    }
    let enabled = match keys.remove(ENABLED) {
        Some(value) => bool::from_value(&value)
            .map_err(|_| refuse(&format!("`{}.enabled` is true or false", T::KEY)))?,
        None => true,
    };
    Ok((enabled, keys))
}

/// What every part is given.
struct Given<'a> {
    host: &'a str,
    user: &'a str,
    domain: Option<&'a str>,
}

/// The part's own settings type, read from `keys` and the address and account.
fn decoded<T: Part>(mut keys: Map, given: &Given<'_>) -> Result<T, ProviderError> {
    keys.set("host", given.host);
    keys.set("user", given.user);
    if let Some(domain) = given.domain {
        keys.set("domain", domain);
    }
    T::from_value(&Value::from(keys)).map_err(|error| refuse(&format!("{}: {error}", T::KEY)))
}

/// What the files part was told to serve.
#[derive(Debug)]
pub(crate) enum Files {
    Off,
    /// Offered, with no share named.
    Unnamed,
    One(SmbSettings),
    /// Each share with its name, in the order written.
    Several(Vec<(String, SmbSettings)>),
}

/// The settings once taken apart. What each part makes of its own is checked when the part is built.
#[derive(Debug)]
pub(crate) struct Read {
    pub host: String,
    pub user: String,
    pub password: Option<Secret<String>>,
    pub rdp: Option<RdpConfig>,
    pub winrm: Option<WinrmSettings>,
    pub files: Files,
}

/// The files part of `keys`, whose share or shares are named there.
fn files(mut keys: Map, given: &Given<'_>) -> Result<Files, ProviderError> {
    let Some(shares) = keys.remove("shares") else {
        return Ok(if keys.contains_key("share") {
            Files::One(decoded(keys, given)?)
        } else {
            Files::Unnamed
        });
    };
    if keys.contains_key("share") {
        return Err(refuse("`smb.share` and `smb.shares` are one or the other"));
    }
    if keys.contains_key("root") {
        return Err(refuse("`smb.root` goes with `smb.share`"));
    }
    let shares = Vec::<String>::from_value(&shares)
        .map_err(|_| refuse("`smb.shares` is a list of share names"))?;
    if shares.is_empty() {
        return Err(refuse("`smb.shares` names no share"));
    }
    let mut several: Vec<(String, SmbSettings)> = Vec::with_capacity(shares.len());
    for share in shares {
        // Each is a folder at the top, so it has to be usable as a name there, once.
        if matches!(share.as_str(), "." | "..") {
            return Err(refuse("`smb.shares` holds `.` or `..`"));
        }
        if several
            .iter()
            .any(|(known, _)| known.eq_ignore_ascii_case(&share))
        {
            return Err(refuse(&format!("`smb.shares` names `{share}` twice")));
        }
        let mut keys = keys.clone();
        keys.set("share", share.as_str());
        several.push((share, decoded(keys, given)?));
    }
    Ok(Files::Several(several))
}

impl NtSettings {
    /// The settings of `user` on `host`, everything else as it is when left out: for an embedder.
    #[must_use]
    pub fn new(host: &str, user: &str) -> Self {
        Self {
            host: host.to_owned(),
            user: user.to_owned(),
            domain: None,
            password: None,
            rdp: None,
            winrm: None,
            smb: None,
        }
    }

    /// Takes the tables apart; nothing touches the network.
    pub(crate) fn read(&self) -> Result<Read, ProviderError> {
        let host = self.host.trim();
        let user = self.user.trim();
        if host.is_empty() {
            return Err(refuse("host names no machine"));
        }
        if user.is_empty() {
            return Err(refuse(
                "user names no account: the session of whoever runs the node is never used",
            ));
        }
        let given = Given {
            host,
            user,
            domain: self.domain.as_deref().filter(|domain| !domain.is_empty()),
        };
        let (on, keys) = written(self.rdp.as_ref())?;
        let rdp = on.then(|| decoded(keys, &given)).transpose()?;
        let (on, keys) = written(self.winrm.as_ref())?;
        let winrm = on.then(|| decoded(keys, &given)).transpose()?;
        let (on, keys) = written(self.smb.as_ref())?;
        let files = if on { files(keys, &given)? } else { Files::Off };
        Ok(Read {
            host: host.to_owned(),
            user: user.to_owned(),
            password: self
                .password
                .clone()
                .filter(|password| !password.expose().is_empty()),
            rdp,
            winrm,
            files,
        })
    }
}

#[cfg(test)]
mod tests {
    use bohio_api::guatiao::schema::{SchemaRef, destinations_changed, validate_map};
    use bohio_api::guatiao::{Map, Schema, Secret, ToValue, Value};

    use super::{Files, NtSettings, Table};

    fn table<T>(pairs: &[(&str, Value)]) -> Option<Table<T>> {
        let mut keys = Map::new();
        for (key, value) in pairs {
            keys.set(key, value.clone());
        }
        Some(Table::new(keys))
    }

    fn shares(names: &[&str]) -> Value {
        names
            .iter()
            .map(|name| (*name).to_owned())
            .collect::<Vec<_>>()
            .to_value()
            .unwrap()
    }

    fn settings() -> NtSettings {
        let mut settings = NtSettings::new("host.invalid", "ada");
        settings.password = Some(Secret::new("p4ss-secret".to_owned()));
        settings
    }

    fn refused(change: impl FnOnce(&mut NtSettings)) -> String {
        let mut settings = settings();
        change(&mut settings);
        match settings.read() {
            Ok(_) => panic!("accepted"),
            Err(error) => error.message().to_owned(),
        }
    }

    #[test]
    fn every_part_is_on_by_default_and_files_wait_for_a_share() {
        let read = settings().read().unwrap();
        let rdp = read.rdp.unwrap();
        assert_eq!((rdp.host.as_str(), rdp.port), ("host.invalid", 3389));
        assert_eq!(rdp.user.as_deref(), Some("ada"));
        assert!(rdp.password.is_none());
        assert_eq!(read.winrm.unwrap().user, "ada");
        assert!(matches!(read.files, Files::Unnamed));
    }

    #[test]
    fn a_part_takes_its_own_keys_and_can_be_turned_off() {
        let mut settings = settings();
        settings.domain = Some("LAB".to_owned());
        settings.rdp = table(&[("enabled", Value::from(false))]);
        settings.winrm = table(&[("tls", Value::from(true))]);
        settings.smb = table(&[("share", Value::from("data")), ("root", Value::from("a"))]);
        let read = settings.read().unwrap();
        assert!(read.rdp.is_none());
        let winrm = read.winrm.unwrap();
        assert!(winrm.tls);
        assert_eq!(winrm.domain.as_deref(), Some("LAB"));
        let Files::One(smb) = read.files else {
            panic!("{:?}", read.files)
        };
        assert_eq!(
            (smb.share.as_str(), smb.root.as_deref()),
            ("data", Some("a"))
        );
        assert_eq!(smb.domain.as_deref(), Some("LAB"));
    }

    #[test]
    fn several_shares_are_each_a_share_of_the_same_settings() {
        let mut settings = settings();
        settings.smb = table(&[
            ("shares", shares(&["data", "media"])),
            ("require_encryption", Value::from(true)),
        ]);
        let Files::Several(several) = settings.read().unwrap().files else {
            panic!("not several")
        };
        let names: Vec<&str> = several.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["data", "media"]);
        assert!(
            several
                .iter()
                .all(|(name, smb)| smb.share == *name && smb.require_encryption)
        );
    }

    #[test]
    fn what_means_nothing_is_refused_by_its_key() {
        assert!(refused(|s| s.host = " ".to_owned()).contains("host"));
        assert!(refused(|s| s.user = String::new()).contains("user"));
        let password = [("password", Value::from("x"))];
        assert!(refused(|s| s.smb = table(&password)).contains("smb.password"));
        assert!(refused(|s| s.rdp = table(&[("user", Value::from("x"))])).contains("rdp.user"));
        assert!(refused(|s| s.winrm = table(&[("prot", Value::from(1))])).contains("winrm.prot"));
        assert!(
            refused(|s| s.rdp = table(&[("enabled", Value::from("no"))])).contains("rdp.enabled")
        );
        assert!(refused(|s| s.rdp = table(&[("port", Value::from("x"))])).starts_with("rdp: "));
        let both = [("share", Value::from("a")), ("shares", shares(&["b"]))];
        assert!(refused(|s| s.smb = table(&both)).contains("smb.shares"));
        let rooted = [("root", Value::from("a")), ("shares", shares(&["b"]))];
        assert!(refused(|s| s.smb = table(&rooted)).contains("smb.root"));
        let twice = [("shares", shares(&["b", "B"]))];
        assert!(refused(|s| s.smb = table(&twice)).contains("twice"));
        let none = [("shares", shares(&[]))];
        assert!(refused(|s| s.smb = table(&none)).contains("no share"));
    }

    #[test]
    fn the_schema_describes_each_table_without_the_account() {
        let document = NtSettings::schema().unwrap();
        let schema = SchemaRef::new(&document).unwrap();
        let mut written = settings();
        written.rdp = table(&[("port", Value::from(3390))]);
        written.smb = table(&[("shares", shares(&["data"]))]);
        let value = written.to_value().unwrap();
        validate_map(schema, &value).unwrap();
        written.smb = table(&[("password", Value::from("x"))]);
        let value = written.to_value().unwrap();
        assert!(validate_map(schema, &value).is_err());
        assert!(!format!("{written:?}").contains("p4ss"));
    }

    #[test]
    fn a_kept_password_does_not_follow_to_another_server_or_port() {
        let document = NtSettings::schema().unwrap();
        let mut stored = settings();
        stored.password = Some(Secret::new("credential:nt".to_owned()));
        stored.rdp = table(&[("port", Value::from(3389))]);
        type Edit = fn(&mut NtSettings);
        let changed_by = |edit: Edit| {
            let mut submitted = stored.clone();
            submitted.password = Some(Secret::new("***".to_owned()));
            edit(&mut submitted);
            destinations_changed(
                SchemaRef::new(&document).unwrap(),
                &submitted.to_value().unwrap(),
                &stored.to_value().unwrap(),
                "***",
            )
            .unwrap()
            .len()
        };
        assert_eq!(changed_by(|s| s.host = "other.invalid".to_owned()), 1);
        assert_eq!(
            changed_by(|s| s.rdp = table(&[("port", Value::from(1))])),
            1
        );
        assert_eq!(changed_by(|_| {}), 0);
    }
}
