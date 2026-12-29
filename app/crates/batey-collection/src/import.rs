//! The one file earlier versions of Batey kept everything in, read into records.
//!
//! Reading never changes the file. What no record takes is in [`Import::leftovers`], with where it was and why: an entry
//! that does not read costs only itself. The passwords in the file are encrypted with a key only the file holds, so
//! each is named there and stays in the file.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use anycfg::{Formats, Options};
use guatiao::value::TryAsRef;
use guatiao::{Map, Timestamp, Value};
use guatiao_serde::Presentation;

use crate::record::{
    Choices, Connection, Folder, Host, Kind, Leftover, Match, Opening, Profile, Record, Source,
};
use crate::typed::{Typed, options_of};

/// The option that names a relay.
const VIA: &str = "batey-proxy";
/// The option that names the provider to open with.
const DRIVER: &str = "batey-backend";
/// The relay name that says to go direct.
const DIRECT: &str = "none";

/// Settings that have another name now, whichever protocol they are of.
const RENAMED: [(&str, &str); 11] = [
    ("cipher-suite", "cipher_suite"),
    ("baud", "baud_rate"),
    ("bits", "data_bits"),
    ("stop", "stop_bits"),
    ("flow", "flow_control"),
    ("keyfile", "identity"),
    ("known-hosts", "known_hosts"),
    ("ssh_exe", "ssh_program"),
    ("max-size", "max_size"),
    ("scrcpy-server", "server_file"),
    ("scrcpy-version", "server_version"),
];
/// What looks for machines, by the names it had and has. The console of a Dell server is found by what every maker's
/// controller speaks.
const SEEKERS: [(&str, &str); 3] = [
    ("adb", "adb-phones"),
    ("idrac", "redfish"),
    ("pve", "proxmox"),
];
/// The protocols whose settings an address may say after a `?`. In another's, such as a web page's, that is part of it.
const SAID_IN_ADDRESS: [&str; 12] = [
    "ssh",
    "telnet",
    "ipmi",
    "serial",
    "rfc2217",
    "socket",
    "vnc",
    "vnc+pve",
    "serial+pve",
    "adb",
    "adb+shell",
    "rdp",
];
/// The terminal's type a connection had when nothing else was said.
const USUAL_TERM: &str = "xterm-256color";

/// What a file held.
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct Import {
    /// The records: folders before what is in them is not promised.
    pub records: Vec<Record>,
    /// What was opened.
    pub openings: Vec<Opening>,
    /// What the person chose.
    pub choices: Choices,
    /// What none of these took.
    pub leftovers: Vec<Leftover>,
}

/// Why a file was not read at all.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// It cannot be opened or read.
    #[error("{0}")]
    File(#[from] std::io::Error),
    /// It is no TOML, JSON or YAML, whichever its name says.
    #[error("{0}")]
    Text(#[from] anycfg::Error),
    /// It holds no table.
    #[error("the file holds no settings")]
    NoTable,
}

/// Reads the file at `path`: JSON or YAML by its extension, else TOML.
///
/// # Errors
///
/// [`Error`], when nothing of it can be read.
pub fn file(path: &Path) -> Result<Import, Error> {
    let bytes = std::fs::read(path)?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    text(&bytes, &name)
}

/// Reads `bytes`, whose format is what the extension of `name` says, else TOML.
///
/// # Errors
///
/// [`Error`], when nothing of it can be read.
pub fn text(bytes: &[u8], name: &str) -> Result<Import, Error> {
    let mut formats: Formats<Value> = Formats::new();
    guatiao_serde::anycfg::register(&mut formats, Presentation::new())?;
    formats.set_default("toml")?;
    let value = formats.from_slice(bytes, Options::new().name(name))?;
    let map = Map::try_from(value).map_err(|_| Error::NoTable)?;
    Ok(Reader::default().read(map))
}

/// The entry of the file being read.
#[derive(Clone, Copy)]
struct Place<'a> {
    section: &'a str,
    entry: u32,
}

#[derive(Default)]
struct Reader {
    import: Import,
}

/// An entry whose fields are taken out one by one; what is left at the end is told.
struct Entry<'a> {
    at: Place<'a>,
    map: Map,
}

type Refused = (String, String);

impl Entry<'_> {
    /// What `field` holds. A null, which JSON and YAML have, is nothing.
    fn take(&mut self, field: &str) -> Option<Value> {
        self.map
            .remove(field)
            .filter(|value| value.tag() != Ok(guatiao::Tag::GUATIAO_NULL))
    }

    /// The text of `field`; absent when it is empty or not there.
    fn text(&mut self, field: &str) -> Result<Option<String>, Refused> {
        Ok(self.stated(field)?.filter(|text| !text.is_empty()))
    }

    /// The text of `field` with an empty one told apart from none.
    fn stated(&mut self, field: &str) -> Result<Option<String>, Refused> {
        match self.take(field) {
            None => Ok(None),
            Some(value) => match TryAsRef::<str>::try_as_ref(&value) {
                Some(text) => Ok(Some(text.to_owned())),
                None => Err((field.to_owned(), "it is not text".to_owned())),
            },
        }
    }

    fn needed(&mut self, field: &str) -> Result<String, Refused> {
        self.text(field)?
            .ok_or_else(|| (field.to_owned(), "it is missing".to_owned()))
    }

    fn port(&mut self) -> Result<Option<u16>, Refused> {
        match self.take("port") {
            None => Ok(None),
            Some(value) => match u16::try_from(&value) {
                Ok(0) => Ok(None),
                Ok(port) => Ok(Some(port)),
                Err(_) => Err(("port".to_owned(), "it is not a port".to_owned())),
            },
        }
    }

    fn texts(&mut self, field: &str) -> Result<Vec<String>, Refused> {
        let refused = || (field.to_owned(), "it is not a list of texts".to_owned());
        let Some(value) = self.take(field) else {
            return Ok(Vec::new());
        };
        let items = <&[Value]>::try_from(&value).map_err(|_| refused())?;
        items
            .iter()
            .map(|item| {
                TryAsRef::<str>::try_as_ref(item)
                    .map(str::to_owned)
                    .ok_or_else(refused)
            })
            .collect()
    }

    fn list(&mut self, field: &str) -> Vec<Value> {
        match self.take(field) {
            None => Vec::new(),
            Some(value) => match <&[Value]>::try_from(&value) {
                Ok(items) => items.to_vec(),
                Err(_) => vec![value],
            },
        }
    }

    /// The relay to go through, as records say it.
    fn via(&mut self) -> Result<Option<String>, Refused> {
        Ok(self.text("proxy")?.map(relay))
    }
}

/// Options without those that are fields of a record.
#[derive(Default)]
struct Settings {
    via: Option<String>,
    driver: Option<String>,
    options: BTreeMap<String, Value>,
}

impl Settings {
    /// Gives what a record of the protocol `scheme` states the names it has now, and answers the protocol's. What has none
    /// goes to `left`: a connection does not open with a setting nobody knows.
    fn renew(
        &mut self,
        scheme: Option<String>,
        mut left: impl FnMut(&str, &str, Value),
    ) -> Option<String> {
        let named = scheme.map(|scheme| match scheme.split_once('+') {
            Some(("ssh", program @ ("rust" | "openssh" | "putty"))) => {
                self.driver = Some(program.to_owned());
                "ssh".to_owned()
            }
            Some(("vnc", "rust" | "tigervnc")) => "vnc".to_owned(),
            _ => scheme,
        });
        match self.driver.as_deref() {
            Some("openssh") => {
                self.driver = None;
                self.options.insert("client".to_owned(), "openssh".into());
            }
            // Each is the only one there is for its protocols now.
            Some(
                "ssh-rust" | "rust" | "vnc-rust" | "tigervnc" | "rdp" | "telnet" | "serial"
                | "ipmi" | "scrcpy" | "adb-shell" | "pve-vnc" | "pve-serial",
            ) => {
                self.driver = None;
            }
            _ => {}
        }
        // An empty text was how a setting said that it has its usual value.
        self.options
            .retain(|_, value| TryAsRef::<str>::try_as_ref(value) != Some(""));
        for (old, new) in RENAMED {
            if let Some(value) = self.options.remove(old) {
                self.options.insert(new.to_owned(), value);
            }
        }
        let of = named.as_deref().unwrap_or("");
        if of == "vnc" || of.starts_with("vnc+") || of == "serial+pve" {
            self.renew_certificate();
        }
        if of == "rdp" {
            self.renew_certificate();
            let usual = self
                .options
                .get("auth")
                .and_then(TryAsRef::<str>::try_as_ref);
            if usual == Some("userpass") {
                self.options.remove("auth");
            }
            if let Some(sound) = self.options.remove("audio") {
                self.options.insert("sound".to_owned(), sound);
            }
        }
        // IPMI's wait for an answer was in milliseconds; a bare number is seconds now.
        if of == "ipmi"
            && let Some(time) = self.options.get_mut("timeout")
        {
            let text = TryAsRef::<str>::try_as_ref(time).and_then(|text| text.parse().ok());
            if let Some(millis) = text.or_else(|| u64::try_from(&*time).ok()) {
                *time = Value::from(format!("{millis}ms").as_str());
            }
        }
        // IPMI took a privilege in either case, and `admin` for the highest.
        if of == "ipmi"
            && let Some(level) = self.options.get_mut("privilege")
            && let Some(said) = TryAsRef::<str>::try_as_ref(level)
        {
            let said = said.trim().to_ascii_lowercase();
            let name = if said == "admin" {
                "administrator"
            } else {
                &said
            };
            *level = Value::from(name);
        }
        let gone: &[&str] = match of {
            "ssh" => &["askpass", "batch", "plink_exe"],
            // The password is asked for, which `auth` said when it was `userpass`.
            "rdp" => &["auth", "auth.credential-id"],
            // Which of the two it is, is found out.
            "adb+shell" => &["shell-protocol"],
            _ => &[],
        };
        for name in gone {
            if let Some(value) = self.options.remove(*name) {
                left(name, "this version has no place for it", value);
            }
        }
        if of == "rdp" {
            // How the account is proved has the name that what is asked for had.
            let proof = self.options.remove("auth.mode");
            let kerberos = proof.as_ref().and_then(TryAsRef::<str>::try_as_ref) == Some("kerberos");
            if let Some(proof) = proof {
                self.options.insert("auth".to_owned(), proof);
            }
            match self.options.remove("auth.kdc") {
                Some(server) if kerberos => drop(self.options.insert("kdc".to_owned(), server)),
                Some(server) => left("auth.kdc", "only kerberos has such a server", server),
                None => {}
            }
        }
        // None was how the screen's own size was written.
        let none = |size: &Value| {
            TryAsRef::<str>::try_as_ref(size) == Some("0") || i64::try_from(size) == Ok(0)
        };
        if of == "adb" && self.options.get("max_size").is_some_and(none) {
            self.options.remove("max_size");
        }
        let term = self.options.get("term").cloned();
        match term.as_ref().and_then(TryAsRef::<str>::try_as_ref) {
            Some(USUAL_TERM) => drop(self.options.remove("term")),
            Some(term) if ["ssh", "telnet", "adb+shell"].contains(&of) => {
                let mut show = Map::new();
                show.set("surface", Value::from("terminal"));
                show.set("term", Value::from(term));
                self.options.remove("term");
                self.options.insert("show".to_owned(), Value::from(show));
            }
            _ => {}
        }
        named
    }

    /// How a certificate is checked.
    fn renew_certificate(&mut self) {
        if let Some(file) = self.options.remove("tls-ca") {
            self.options.insert("ca_file".to_owned(), file);
        }
        if let Some(check) = self.options.remove("tls-verify") {
            match TryAsRef::<str>::try_as_ref(&check) {
                Some("custom-ca") => drop(self.options.insert("tls".to_owned(), "ca".into())),
                Some("insecure") => {
                    self.options.insert("tls".to_owned(), "insecure".into());
                }
                // What it does by itself: the system's authorities, and a question where they do not know it.
                _ => {}
            }
        }
    }
}

impl Reader {
    fn read(mut self, map: Map) -> Import {
        let mut file = Entry {
            at: Place {
                section: "",
                entry: 0,
            },
            map,
        };
        // The layout's number says nothing a person could miss.
        file.map.discard("version");
        self.section(&mut file, "folders", Self::folder);
        self.section(&mut file, "hosts", Self::host);
        self.section(&mut file, "connections", |reader, entry| {
            reader.connection(entry, None)
        });
        self.section(&mut file, "profile", Self::profile);
        self.section(&mut file, "provider", Self::source);
        self.section(&mut file, "history", Self::opening);
        self.choices(&mut file);
        if file.map.discard("security") {
            self.secret(
                Place {
                    section: "security",
                    entry: 0,
                },
                "",
                "the key of the saved passwords stays in the file",
            );
        }
        for entry in file.map.iter() {
            self.import.leftovers.push(Leftover {
                section: entry.key().to_owned(),
                entry: 0,
                field: String::new(),
                words: "this version has no place for it".to_owned(),
                value: Some(entry.value().clone()),
            });
        }
        self.settle();
        self.import
    }

    /// Reads each entry of a section with `one`. An entry it refuses is left over whole.
    fn section(
        &mut self,
        file: &mut Entry<'_>,
        section: &str,
        one: impl Fn(&mut Self, &mut Entry<'_>) -> Result<(), Refused>,
    ) {
        for (index, value) in file.list(section).into_iter().enumerate() {
            let at = Place {
                section,
                entry: u32::try_from(index + 1).unwrap_or(u32::MAX),
            };
            self.entry(at, value, &one);
        }
    }

    fn entry(
        &mut self,
        at: Place<'_>,
        value: Value,
        one: &impl Fn(&mut Self, &mut Entry<'_>) -> Result<(), Refused>,
    ) {
        let map = match Map::try_from(value.clone()) {
            Ok(map) => map,
            Err(_) => return self.left(at, "", "it is not an entry", Some(value)),
        };
        let mut entry = Entry { at, map };
        let before = self.import.leftovers.len();
        match one(self, &mut entry) {
            Ok(()) => {
                for rest in entry.map.iter() {
                    self.left(
                        at,
                        rest.key(),
                        "this version has no place for it",
                        Some(rest.value().clone()),
                    );
                }
            }
            Err((field, words)) => {
                self.import.leftovers.truncate(before);
                self.left(at, &field, &words, Some(without_secrets(value)));
            }
        }
    }

    fn left(&mut self, at: Place<'_>, field: &str, words: &str, value: Option<Value>) {
        self.import.leftovers.push(Leftover {
            section: at.section.to_owned(),
            entry: at.entry,
            field: field.to_owned(),
            words: words.to_owned(),
            value,
        });
    }

    fn secret(&mut self, at: Place<'_>, field: &str, words: &str) {
        self.left(at, field, words, None);
    }

    /// Takes a password out of `entry` and says that it stays behind.
    fn password(&mut self, entry: &mut Entry<'_>, field: &str) {
        let Some(value) = entry.take(field) else {
            return;
        };
        if TryAsRef::<str>::try_as_ref(&value) != Some("") {
            self.secret(entry.at, field, "a saved password stays in the file");
        }
    }

    fn settings(&mut self, entry: &mut Entry<'_>) -> Result<Settings, Refused> {
        let mut settings = Settings::default();
        let Some(value) = entry.take("options") else {
            return Ok(settings);
        };
        let options = Map::try_from(value)
            .map_err(|_| ("options".to_owned(), "it is not a table".to_owned()))?;
        for option in options.iter() {
            let (name, value) = (option.key(), option.value());
            let marked = TryAsRef::<Map>::try_as_ref(value).filter(|map| {
                map.contains_key("sensitive") && map.contains_key("value") && map.len() == 2
            });
            let value = match marked {
                Some(map) if is_true(map.get("sensitive")) => {
                    let field = format!("options.{name}");
                    self.secret(entry.at, &field, "a saved password stays in the file");
                    continue;
                }
                Some(map) => map.get("value").unwrap_or(value),
                None => value,
            };
            match (name, TryAsRef::<str>::try_as_ref(value)) {
                (VIA, Some(name)) => settings.via = Some(relay(name.to_owned())),
                (DRIVER, Some(name)) => settings.driver = Some(name.to_owned()),
                _ => {
                    settings.options.insert(name.to_owned(), value.clone());
                }
            }
        }
        Ok(settings)
    }

    /// Moves what `rest`, which follows an address of `scheme`, says of settings to `settings`, and answers what is left of
    /// it. After a path it is part of that.
    fn said(
        &mut self,
        entry: &Entry<'_>,
        scheme: &str,
        rest: Option<String>,
        settings: &mut Settings,
    ) -> Option<String> {
        let protocol = scheme.split('+').next().unwrap_or(scheme);
        let query = rest
            .as_deref()
            .map(|rest| rest.trim_start_matches('/'))
            .filter(|rest| rest.starts_with('?') && !rest.contains('#'))
            .filter(|_| SAID_IN_ADDRESS.contains(&protocol));
        let Some(typed) = query.and_then(|query| Typed::read(&format!("any://host{query}")).ok())
        else {
            return rest;
        };
        let Ok((_, said)) = options_of(typed.path.as_deref().unwrap_or("")) else {
            return rest;
        };
        for name in typed.left_out {
            let field = format!("rest.{name}");
            self.secret(entry.at, &field, "a saved password stays in the file");
        }
        for (name, value) in said {
            let value = || Value::from(value.as_str());
            settings.options.entry(name).or_insert_with(value);
        }
        None
    }

    /// [`Settings::renew`], telling what is left.
    fn renew(
        &mut self,
        entry: &Entry<'_>,
        settings: &mut Settings,
        scheme: Option<String>,
    ) -> Option<String> {
        settings.renew(scheme, |name, words, value| {
            self.left(entry.at, &format!("options.{name}"), words, Some(value));
        })
    }

    fn folder(&mut self, entry: &mut Entry<'_>) -> Result<(), Refused> {
        let mut settings = self.settings(entry)?;
        self.renew(entry, &mut settings, None);
        self.password(entry, "secret");
        let folder = Folder {
            id: entry.needed("id")?,
            name: entry.text("name")?.unwrap_or_default(),
            parent: entry.text("parent_id")?,
            username: entry.stated("username")?,
            secrets: BTreeMap::new(),
            via: entry.via()?.or(settings.via),
            driver: settings.driver,
            options: settings.options,
        };
        self.import.records.push(Record::Folder(folder));
        Ok(())
    }

    fn host(&mut self, entry: &mut Entry<'_>) -> Result<(), Refused> {
        let mut settings = self.settings(entry)?;
        self.renew(entry, &mut settings, None);
        self.password(entry, "secret");
        let host = Host {
            id: entry.needed("id")?,
            name: entry.text("name")?.unwrap_or_default(),
            address: entry.text("address")?,
            parent: entry.text("parent_id")?,
            tags: entry.texts("tags")?,
            username: entry.stated("username")?,
            secrets: BTreeMap::new(),
            via: entry.via()?.or(settings.via),
            driver: settings.driver,
            options: settings.options,
        };
        let id = host.id.clone();
        self.import.records.push(Record::Host(host));
        for (index, session) in entry.list("sessions").into_iter().enumerate() {
            let section = format!("{}.{}.sessions", entry.at.section, entry.at.entry);
            let at = Place {
                section: &section,
                entry: u32::try_from(index + 1).unwrap_or(u32::MAX),
            };
            self.entry(at, session, &|reader: &mut Self, entry: &mut Entry<'_>| {
                reader.connection(entry, Some(&id))
            });
        }
        Ok(())
    }

    fn connection(&mut self, entry: &mut Entry<'_>, host: Option<&str>) -> Result<(), Refused> {
        let mut settings = self.settings(entry)?;
        settings.driver = entry.text("backend")?.or(settings.driver);
        let scheme = entry.needed("scheme")?;
        let rest = entry.text("rest")?;
        let path = self.said(entry, &scheme, rest, &mut settings);
        let scheme = self
            .renew(entry, &mut settings, Some(scheme))
            .unwrap_or_default();
        self.password(entry, "secret");
        let mut connection = Connection {
            id: entry.needed("id")?,
            name: entry.text("name")?.unwrap_or_default(),
            scheme,
            address: entry.text("address")?,
            port: entry.port()?,
            path,
            parent: entry.text("parent_id")?.or(host.map(str::to_owned)),
            tags: entry.texts("tags")?,
            username: entry.stated("username")?,
            secrets: BTreeMap::new(),
            via: entry.via()?.or(settings.via),
            driver: settings.driver,
            options: settings.options,
            source: None,
            found: None,
        };
        if let Some(origin) = entry.text("provider_id")? {
            // The provider, which of its instances, and what that calls the connection, which may hold slashes.
            let mut parts = origin.splitn(3, '/');
            match (parts.next(), parts.next(), parts.next()) {
                (Some(provider), Some(instance), Some(found)) => {
                    connection.source = Some(source_id(provider, instance));
                    connection.found = Some(found.to_owned());
                }
                _ => self.left(
                    entry.at,
                    "provider_id",
                    "it does not say which source found it",
                    Some(Value::from(origin.as_str())),
                ),
            }
        }
        self.import.records.push(Record::Connection(connection));
        Ok(())
    }

    fn profile(&mut self, entry: &mut Entry<'_>) -> Result<(), Refused> {
        let mut settings = self.settings(entry)?;
        let scheme = entry.text("scheme")?;
        let scheme = self.renew(entry, &mut settings, scheme);
        self.password(entry, "password");
        let kind = match entry.text("match-kind")?.as_deref() {
            None => None,
            Some("connection") => Some(Kind::Connection),
            Some("host") => Some(Kind::Host),
            Some("provider") => Some(Kind::Source),
            Some(_) => {
                return Err((
                    "match-kind".to_owned(),
                    "it is no kind of record".to_owned(),
                ));
            }
        };
        let priority = match entry.take("priority") {
            None => 0,
            Some(value) => i64::try_from(&value)
                .map_err(|_| ("priority".to_owned(), "it is not a number".to_owned()))?,
        };
        let profile = Profile {
            id: entry.needed("id")?,
            name: entry.text("name")?.unwrap_or_default(),
            scheme,
            priority,
            matches: Match {
                tags: entry.texts("match-tags")?,
                folder: entry.text("match-folder")?,
                host: entry.text("match-uri")?,
                scheme: entry.text("match-type")?,
                kind,
            },
            address: entry.text("address")?,
            port: entry.port()?,
            path: entry.text("path")?,
            username: entry.stated("username")?,
            secrets: BTreeMap::new(),
            via: settings.via,
            driver: settings.driver,
            options: settings.options,
        };
        self.import.records.push(Record::Profile(profile));
        Ok(())
    }

    fn source(&mut self, entry: &mut Entry<'_>) -> Result<(), Refused> {
        let mut settings = self.settings(entry)?;
        settings.renew_certificate();
        let provider = entry.needed("id")?;
        let instance = entry
            .text("instance_id")?
            .unwrap_or_else(|| "default".to_owned());
        let username = match settings.options.remove("username") {
            None => None,
            Some(value) => match TryAsRef::<str>::try_as_ref(&value) {
                Some(name) => Some(name.to_owned()),
                None => {
                    settings.options.insert("username".to_owned(), value);
                    None
                }
            },
        };
        // Whatever routes a connection says nothing about a source.
        for (name, value) in [(VIA, settings.via), (DRIVER, settings.driver)] {
            if let Some(value) = value {
                settings
                    .options
                    .insert(name.to_owned(), Value::from(value.as_str()));
            }
        }
        // Its id keeps the old name, by which connections say who found them.
        let id = source_id(&provider, &instance);
        let known = SEEKERS.iter().find(|(old, _)| *old == provider);
        let source = Source {
            id,
            name: entry.text("label")?.unwrap_or_default(),
            provider: known.map_or(provider, |(_, new)| (*new).to_owned()),
            tags: entry.texts("tags")?,
            username,
            secrets: BTreeMap::new(),
            options: settings.options,
        };
        self.import.records.push(Record::Source(source));
        Ok(())
    }

    fn opening(&mut self, entry: &mut Entry<'_>) -> Result<(), Refused> {
        let at = entry.needed("opened_at")?;
        let at: Timestamp = at
            .parse()
            .map_err(|_| ("opened_at".to_owned(), "it is not a time".to_owned()))?;
        let opening = Opening {
            id: entry.needed("id")?,
            connection: entry.text("connection_id")?,
            name: entry.text("name")?.unwrap_or_default(),
            scheme: entry.text("scheme")?.unwrap_or_default(),
            address: entry.text("address")?.unwrap_or_default(),
            at,
            outcome: entry.text("outcome")?,
        };
        self.import.openings.push(opening);
        Ok(())
    }

    fn choices(&mut self, file: &mut Entry<'_>) {
        let mut flag = |field: &str| {
            let value = file.map.get(field)?;
            let flag = TryAsRef::<bool>::try_as_ref(value).copied()?;
            file.map.discard(field);
            Some(flag)
        };
        self.import.choices.keep_history = flag("keep-history").unwrap_or(true);
        self.import.choices.lock_with_system = flag("lock-on-system-lock");
        let unlock = file
            .map
            .get("unlock-policy")
            .and_then(|value| TryAsRef::<str>::try_as_ref(value).map(str::to_owned));
        if unlock.is_some() {
            file.map.discard("unlock-policy");
            self.import.choices.unlock = unlock;
        }
    }

    /// Makes the records fit together: ids that repeat, and parents that are missing or go in a circle.
    fn settle(&mut self) {
        let mut taken: HashSet<(Kind, String)> = HashSet::new();
        let mut parents: HashMap<String, Option<String>> = HashMap::new();
        let mut hosts: HashSet<String> = HashSet::new();
        let mut leftovers = Vec::new();
        let mut told = |section: &str, id: &str, field: &str, words: &str, value: Option<Value>| {
            leftovers.push(Leftover {
                section: format!("{section} {id}"),
                entry: 0,
                field: field.to_owned(),
                words: words.to_owned(),
                value,
            });
        };
        self.import.records.retain(|record| {
            // A folder and a host are both named as a parent, so they share their ids.
            let (section, kind, id) = match record {
                Record::Folder(row) => ("folders", Kind::Folder, &row.id),
                Record::Host(row) => ("hosts", Kind::Folder, &row.id),
                Record::Connection(row) => ("connections", Kind::Connection, &row.id),
                Record::Profile(row) => ("profile", Kind::Profile, &row.id),
                Record::Source(row) => ("provider", Kind::Source, &row.id),
            };
            if !taken.insert((kind, id.clone())) {
                let value = guatiao::ToValue::to_value(record).ok();
                told(section, id, "", "another entry has the same id", value);
                return false;
            }
            match record {
                Record::Folder(row) => drop(parents.insert(row.id.clone(), row.parent.clone())),
                Record::Host(row) => drop(hosts.insert(row.id.clone())),
                _ => {}
            }
            true
        });
        for record in &mut self.import.records {
            let (section, id, parent, in_host) = match record {
                Record::Folder(row) => ("folders", &row.id, &mut row.parent, false),
                Record::Host(row) => ("hosts", &row.id, &mut row.parent, false),
                Record::Connection(row) => ("connections", &row.id, &mut row.parent, true),
                _ => continue,
            };
            let Some(named) = parent.clone() else {
                continue;
            };
            let words = if in_host && hosts.contains(&named) {
                continue;
            } else if !parents.contains_key(&named) {
                "what it was in is not in the file"
            } else if section == "folders" && leads_to(&parents, &named, id) {
                parents.insert(id.clone(), None);
                "it was inside itself"
            } else {
                continue;
            };
            *parent = None;
            told(
                section,
                id,
                "parent_id",
                words,
                Some(Value::from(named.as_str())),
            );
        }
        self.import.leftovers.append(&mut leftovers);
    }
}

/// Whether the folders around `from` include `to`.
fn leads_to(parents: &HashMap<String, Option<String>>, from: &str, to: &str) -> bool {
    let mut seen = HashSet::new();
    let mut at = Some(from);
    while let Some(id) = at {
        if id == to {
            return true;
        }
        if !seen.insert(id) {
            return false;
        }
        at = parents.get(id).and_then(Option::as_deref);
    }
    false
}

fn source_id(provider: &str, instance: &str) -> String {
    format!("{provider}/{instance}")
}

fn relay(name: String) -> String {
    if name == DIRECT { String::new() } else { name }
}

fn is_true(value: Option<&Value>) -> bool {
    value.and_then(TryAsRef::<bool>::try_as_ref) == Some(&true)
}

/// A refused entry as it may be shown and kept: without its passwords.
fn without_secrets(mut value: Value) -> Value {
    fn clean(map: &mut Map) {
        map.discard("secret");
        map.discard("password");
        let sensitive: Vec<String> = map
            .iter()
            .filter(|entry| {
                TryAsRef::<Map>::try_as_ref(entry.value())
                    .is_some_and(|map| is_true(map.get("sensitive")))
            })
            .map(|entry| entry.key().to_owned())
            .collect();
        for name in sensitive {
            map.discard(&name);
        }
        for entry in map.iter_mut() {
            if let Some(map) = guatiao::value::TryAsMut::<Map>::try_as_mut(entry.1) {
                clean(map);
            } else if let Some(list) =
                guatiao::value::TryAsMut::<guatiao::value::List>::try_as_mut(entry.1)
            {
                for item in list.iter_mut() {
                    if let Some(map) = guatiao::value::TryAsMut::<Map>::try_as_mut(item) {
                        clean(map);
                    }
                }
            }
        }
    }
    if let Some(map) = guatiao::value::TryAsMut::<Map>::try_as_mut(&mut value) {
        clean(map);
    }
    value
}
