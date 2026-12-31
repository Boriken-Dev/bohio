//! What a record opens with, once everything it inherits is applied.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashSet};

use guatiao::{FromValue, Schema, ToValue, Value};

use crate::record::{Connection, Folder, Host, Kind, Match, Profile};
use crate::store::Shelf;

/// The rank of what the record itself states.
const OWN: i64 = 256;
/// The rank of the source that found a connection.
const SOURCE: i64 = 192;
/// The rank of the host and the folders a record is in.
const AROUND: i64 = 128;

/// The record a value comes from.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Layer {
    /// Its kind.
    pub kind: Kind,
    /// Its id.
    pub id: String,
}

/// A value, and the record that states it.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Stated<T> {
    /// The value.
    pub value: T,
    /// Who states it.
    pub by: Layer,
}

/// What a record opens with.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct Resolved {
    /// The protocol, or a source's provider; empty for a host.
    pub scheme: String,
    /// The address.
    pub address: Option<Stated<String>>,
    /// The port; the protocol's own when absent.
    pub port: Option<Stated<u16>>,
    /// What follows the address.
    pub path: Option<Stated<String>>,
    /// The user name. Empty when somebody states that there is none.
    pub username: Option<Stated<String>>,
    /// The relay to go through. Empty when somebody states that there is none.
    pub via: Option<Stated<String>>,
    /// The provider that opens it, when not the usual one.
    pub driver: Option<Stated<String>>,
    /// References to secrets, by what each is for.
    pub secrets: BTreeMap<String, Stated<String>>,
    /// The settings of the provider that opens it. One that provider does not know is a mistake when the record itself
    /// states it, and passed over when it is inherited.
    pub options: BTreeMap<String, Stated<Value>>,
}

/// What any record states about the account and the way in.
struct Says<'a> {
    by: Layer,
    priority: i64,
    username: Option<&'a String>,
    via: Option<&'a String>,
    driver: Option<&'a String>,
    secrets: &'a BTreeMap<String, String>,
    options: &'a BTreeMap<String, Value>,
}

macro_rules! account {
    ($row:expr, $kind:expr, $priority:expr) => {
        Says {
            by: layer($kind, &$row.id),
            priority: $priority,
            username: $row.username.as_ref(),
            via: None,
            driver: None,
            secrets: &$row.secrets,
            options: &$row.options,
        }
    };
}

macro_rules! says {
    ($row:expr, $kind:expr, $priority:expr) => {
        Says {
            via: $row.via.as_ref(),
            driver: $row.driver.as_ref(),
            ..account!($row, $kind, $priority)
        }
    };
}

/// What a profile is matched against.
struct Target<'a> {
    kind: Kind,
    scheme: Option<&'a str>,
    host: Option<&'a str>,
    tags: &'a [String],
    folder: String,
}

impl Shelf {
    /// What the connection `id` opens with.
    #[must_use]
    pub fn connection(&self, id: &str) -> Option<Resolved> {
        Some(self.resolve(self.connections.get(id)?))
    }

    /// What `row` would open with, kept or not.
    #[must_use]
    pub fn resolve(&self, row: &Connection) -> Resolved {
        let (host, folders, address) = self.placed(row);
        let mut said = vec![says!(row, Kind::Connection, OWN)];
        if let Some(source) = row.source.as_deref().and_then(|id| self.sources.get(id)) {
            said.push(account!(source, Kind::Source, SOURCE));
        }
        said.extend(host.map(|host| says!(host, Kind::Host, AROUND)));
        said.extend(folders.iter().map(|row| says!(row, Kind::Folder, AROUND)));

        let own = || layer(Kind::Connection, &row.id);
        let ranked = self.rank(said, &target_of(row, address.as_ref(), &folders));
        Resolved {
            scheme: row.scheme.clone(),
            address: address.or(ranked.address),
            port: stated(row.port.as_ref(), own).or(ranked.port),
            path: stated(row.path.as_ref(), own).or(ranked.path),
            ..ranked
        }
    }

    /// The host and the folders `row` is in, and the address it or its host states.
    fn placed(&self, row: &Connection) -> (Option<&Host>, Vec<&Folder>, Option<Stated<String>>) {
        let host = row.parent.as_deref().and_then(|id| self.hosts.get(id));
        let folders = match host {
            Some(host) => self.folders_from(host.parent.as_deref()),
            None => self.folders_from(row.parent.as_deref()),
        };
        let own = || layer(Kind::Connection, &row.id);
        let address = stated(row.address.as_ref(), own).or_else(|| {
            let host = host?;
            stated(host.address.as_ref(), || layer(Kind::Host, &host.id))
        });
        (host, folders, address)
    }

    /// Whether `profile` applies to the connection `row`, whether or not it gets to give it anything.
    #[must_use]
    pub fn applies_to(&self, profile: &Profile, row: &Connection) -> bool {
        let (_, folders, address) = self.placed(row);
        applies(
            &profile.matches,
            &target_of(row, address.as_ref(), &folders),
        )
    }

    /// What the profile `id` states itself, for whatever it applies to.
    #[must_use]
    pub fn profile(&self, id: &str) -> Option<Resolved> {
        let row = self.profiles.get(id)?;
        let by = || layer(Kind::Profile, &row.id);
        let mut resolved = Resolved {
            scheme: row.scheme.clone().unwrap_or_default(),
            address: stated(row.address.as_ref(), by),
            port: stated(row.port.as_ref(), by),
            path: stated(row.path.as_ref(), by),
            username: stated(row.username.as_ref(), by),
            via: stated(row.via.as_ref(), by),
            driver: stated(row.driver.as_ref(), by),
            ..Resolved::default()
        };
        merge(&mut resolved.secrets, &row.secrets, by);
        merge(&mut resolved.options, &row.options, by);
        Some(resolved)
    }

    /// What the host `id` states and inherits, whatever the protocol.
    #[must_use]
    pub fn host(&self, id: &str) -> Option<Resolved> {
        let row = self.hosts.get(id)?;
        let folders = self.folders_from(row.parent.as_deref());
        let mut said = vec![says!(row, Kind::Host, OWN)];
        said.extend(folders.iter().map(|row| says!(row, Kind::Folder, AROUND)));
        let target = Target {
            kind: Kind::Host,
            scheme: None,
            host: row.address.as_deref(),
            tags: &row.tags,
            folder: path_of(&folders),
        };
        let ranked = self.rank(said, &target);
        Some(Resolved {
            address: stated(row.address.as_ref(), || layer(Kind::Host, &row.id)).or(ranked.address),
            ..ranked
        })
    }

    /// What the source `id` signs in with.
    #[must_use]
    pub fn source(&self, id: &str) -> Option<Resolved> {
        let row = self.sources.get(id)?;
        let target = Target {
            kind: Kind::Source,
            scheme: Some(&row.provider),
            host: None,
            tags: &row.tags,
            folder: String::new(),
        };
        Some(Resolved {
            scheme: row.provider.clone(),
            ..self.rank(vec![account!(row, Kind::Source, OWN)], &target)
        })
    }

    /// The folder `id` and those around it, from the inside out.
    fn folders_from(&self, id: Option<&str>) -> Vec<&Folder> {
        let mut seen = HashSet::new();
        let mut at = id;
        let mut folders = Vec::new();
        while let Some(folder) = at.and_then(|id| self.folders.get(id)) {
            if !seen.insert(folder.id.as_str()) {
                break;
            }
            folders.push(folder);
            at = folder.parent.as_deref();
        }
        folders
    }

    /// Takes each value from the highest layer that states it. `said` is in order of nearness, which settles a tie;
    /// between profiles the more specific goes first, then the lower id.
    fn rank<'a>(&'a self, mut said: Vec<Says<'a>>, target: &Target<'_>) -> Resolved {
        let mut profiles: Vec<&Profile> = self
            .profiles
            .values()
            .filter(|profile| applies(&profile.matches, target))
            .collect();
        // Stable, and the profiles come by id.
        profiles.sort_by_key(|row| Reverse((row.priority, conditions(&row.matches))));
        said.extend(
            profiles
                .iter()
                .map(|row| says!(row, Kind::Profile, row.priority)),
        );
        said.sort_by_key(|says| Reverse(says.priority));

        let by = |row: &Profile| layer(Kind::Profile, &row.id);
        let mut resolved = Resolved {
            address: profiles
                .iter()
                .find_map(|row| stated(row.address.as_ref(), || by(row))),
            port: profiles
                .iter()
                .find_map(|row| stated(row.port.as_ref(), || by(row))),
            path: profiles
                .iter()
                .find_map(|row| stated(row.path.as_ref(), || by(row))),
            ..Resolved::default()
        };
        for says in &said {
            let by = || says.by.clone();
            resolved.username = resolved.username.or_else(|| stated(says.username, by));
            resolved.via = resolved.via.or_else(|| stated(says.via, by));
            resolved.driver = resolved.driver.or_else(|| stated(says.driver, by));
            merge(&mut resolved.secrets, says.secrets, by);
            merge(&mut resolved.options, says.options, by);
        }
        resolved
    }
}

/// What profiles are matched against for a connection at `address` in `folders`.
fn target_of<'a>(
    row: &'a Connection,
    address: Option<&'a Stated<String>>,
    folders: &[&Folder],
) -> Target<'a> {
    Target {
        kind: Kind::Connection,
        scheme: Some(&row.scheme),
        host: address.map(|address| address.value.as_str()),
        tags: &row.tags,
        folder: path_of(folders),
    }
}

fn layer(kind: Kind, id: &str) -> Layer {
    Layer {
        kind,
        id: id.to_owned(),
    }
}

fn stated<T: Clone>(value: Option<&T>, by: impl Fn() -> Layer) -> Option<Stated<T>> {
    value.map(|value| Stated {
        value: value.clone(),
        by: by(),
    })
}

/// Adds what is not there yet.
fn merge<T: Clone>(
    into: &mut BTreeMap<String, Stated<T>>,
    from: &BTreeMap<String, T>,
    by: impl Fn() -> Layer,
) {
    for (name, value) in from {
        if !into.contains_key(name) {
            into.insert(
                name.clone(),
                Stated {
                    value: value.clone(),
                    by: by(),
                },
            );
        }
    }
}

/// The names of `folders`, given from the inside out, joined from the outside in.
fn path_of(folders: &[&Folder]) -> String {
    let names: Vec<&str> = folders.iter().rev().map(|row| row.name.as_str()).collect();
    names.join("/")
}

/// How much a profile asks for.
fn conditions(asked: &Match) -> usize {
    [
        !asked.tags.is_empty(),
        asked.folder.is_some(),
        asked.host.is_some(),
        asked.scheme.is_some(),
        asked.kind.is_some(),
    ]
    .into_iter()
    .filter(|asked| *asked)
    .count()
}

fn applies(asked: &Match, target: &Target<'_>) -> bool {
    let like = |pattern: &Option<String>, text: Option<&str>| match pattern {
        None => true,
        Some(pattern) => text.is_some_and(|text| is_like(pattern, text)),
    };
    // A rule that asks for nothing would hand its account to every machine.
    conditions(asked) > 0
        && asked.tags.iter().all(|tag| target.tags.contains(tag))
        && asked
            .folder
            .as_ref()
            .is_none_or(|folder| is_in(folder, &target.folder))
        && like(&asked.host, target.host)
        && like(&asked.scheme, target.scheme)
        && asked.kind.is_none_or(|kind| kind == target.kind)
}

fn is_in(asked: &str, folder: &str) -> bool {
    match asked.strip_suffix("/*") {
        Some(outer) => folder
            .strip_prefix(outer)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/')),
        None => folder == asked,
    }
}

/// Whether the whole of `text` is like `pattern`, ignoring ASCII case: `*` is any run of characters, `?` any one.
fn is_like(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let text: Vec<char> = text.chars().collect();
    let (mut p, mut t) = (0, 0);
    // Where to go on from when the run of the last `*` has to be one longer.
    let mut retry = None;
    while t < text.len() {
        match pattern.get(p) {
            Some('*') => {
                p += 1;
                retry = Some((p, t));
            }
            Some(&c) if c == '?' || c.eq_ignore_ascii_case(&text[t]) => {
                p += 1;
                t += 1;
            }
            _ => {
                let Some((after, from)) = retry else {
                    return false;
                };
                retry = Some((after, from + 1));
                p = after;
                t = from + 1;
            }
        }
    }
    pattern[p..].iter().all(|c| *c == '*')
}
