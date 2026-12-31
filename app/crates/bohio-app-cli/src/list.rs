//! What is kept, and what each of it will really use. A secret is never read or shown, only that there is one.

use std::io::Write;

use bohio_app::model::Surface;
use bohio_app_collection::{Connection, Kind, Layer, Resolved, Shelf, Stated, Typed, may_be_shown};
use guatiao::{ToValue, Value};
use guatiao_serde::Presentation;
use guatiao_serde::text::json;

use crate::{Failure, Format, ListArgs, Places, World, kept, text};

const PASSWORD: &str = "password";

#[derive(ToValue)]
struct Listed {
    connections: Vec<Row>,
}

#[derive(ToValue)]
struct Row {
    id: String,
    name: String,
    folder: String,
    tags: Vec<String>,
    address: String,
    /// Whether a password is kept for it, its own or an inherited one.
    password: bool,
    resolved: Option<Uses>,
}

/// What a connection will use, and who says so.
#[derive(ToValue)]
struct Uses {
    protocol: String,
    /// `terminal` or `screen`; absent when this version cannot open it.
    opens: Option<String>,
    why_not: Option<String>,
    values: Vec<Said>,
    /// What a secret is kept for, without the secret or where it is.
    secrets: Vec<Said>,
}

#[derive(ToValue)]
struct Said {
    name: String,
    /// Absent for a secret, and for what may hold one.
    value: Option<String>,
    from: String,
}

pub(crate) fn list(places: &Places, args: &ListArgs, world: &mut World<'_>) -> Result<u8, Failure> {
    let shelf = match kept::existing(places)? {
        Some(collection) => kept::shelf(&collection)?,
        None => {
            writeln!(world.err, "{}", kept::NOTHING)?;
            Shelf::default()
        }
    };
    let rows = rows(&shelf, args)?;
    match args.format {
        Format::Json => {
            write_json(&mut *world.out, &Listed { connections: rows })?;
        }
        Format::Text => write_text(&rows, args.resolve, world)?,
    }
    Ok(0)
}

/// Writes `said` as JSON.
pub(crate) fn write_json(out: &mut dyn Write, said: &impl ToValue) -> Result<(), Failure> {
    let value = said.to_value().map_err(Failure::failed)?;
    let json = json::to_string_pretty(&value, Presentation::new()).map_err(Failure::failed)?;
    writeln!(out, "{json}")?;
    Ok(())
}

fn rows(shelf: &Shelf, args: &ListArgs) -> Result<Vec<Row>, Failure> {
    let within = match &args.folder {
        None => None,
        Some(said) => {
            let folders = kept::folders(shelf, said);
            if folders.is_empty() {
                let words = format!("there is no folder {}", text::clean(said));
                return Err(Failure::usage(words));
            }
            Some(folders)
        }
    };
    let mut rows: Vec<Row> = shelf
        .connections
        .values()
        .filter(|connection| {
            let around = kept::around(shelf, connection.parent.as_deref());
            within.as_ref().is_none_or(|folders| {
                folders
                    .iter()
                    .any(|folder| around.iter().any(|(id, _)| *id == folder.id))
            })
        })
        .filter(|connection| {
            let tags = tags(shelf, connection);
            args.tags.iter().all(|tag| tags.contains(tag))
        })
        .map(|connection| row(shelf, connection, args.resolve))
        .collect();
    rows.sort_by(|a, b| (&a.folder, &a.name, &a.id).cmp(&(&b.folder, &b.name, &b.id)));
    Ok(rows)
}

/// Its own tags and those of the machine it is a way into.
fn tags(shelf: &Shelf, connection: &Connection) -> Vec<String> {
    let host = connection
        .parent
        .as_ref()
        .and_then(|id| shelf.hosts.get(id));
    let mut tags = connection.tags.clone();
    for tag in host.map(|host| host.tags.as_slice()).unwrap_or_default() {
        if !tags.contains(tag) {
            tags.push(tag.clone());
        }
    }
    tags
}

fn row(shelf: &Shelf, connection: &Connection, resolve: bool) -> Row {
    let resolved = shelf.resolve(connection);
    Row {
        id: connection.id.clone(),
        name: connection.name.clone(),
        folder: kept::path(shelf, connection.parent.as_deref()),
        tags: tags(shelf, connection),
        address: address(&resolved),
        password: resolved.secrets.contains_key(PASSWORD),
        resolved: resolve.then(|| uses(shelf, &resolved)),
    }
}

/// Where it goes, with nothing secret in it.
pub(crate) fn address(resolved: &Resolved) -> String {
    let shown = resolved.uri().unwrap_or_default();
    // A node is reached by its carrier's address, which says more than the collection's own.
    let carried = (resolved.scheme == "bohio")
        .then(|| bohio_app::request_of(resolved).ok())
        .flatten()
        .map(|request| request.address)
        .filter(|address| Typed::read(address).is_ok_and(|typed| typed.left_out.is_empty()));
    carried.unwrap_or(shown)
}

fn uses(shelf: &Shelf, resolved: &Resolved) -> Uses {
    let (opens, why_not) = match bohio_app::request_of(resolved) {
        Ok(request) => {
            let screen = matches!(request.surface, Surface::Desktop { .. });
            (Some(if screen { "screen" } else { "terminal" }), None)
        }
        Err(why) => (None, Some(why.to_string())),
    };
    let said = |given: Given| Said {
        name: given.name,
        value: given.value,
        from: from(shelf, &given.by),
    };
    Uses {
        protocol: resolved.scheme.clone(),
        opens: opens.map(str::to_owned),
        why_not,
        values: values(resolved).into_iter().map(said).collect(),
        secrets: secrets(resolved).into_iter().map(said).collect(),
    }
}

/// One thing that is stated, as it may be shown, and who states it.
pub(crate) struct Given {
    pub(crate) name: String,
    /// Absent for a secret, and for what may hold one.
    pub(crate) value: Option<String>,
    pub(crate) by: Layer,
}

/// What a secret is kept for, without the secret or where it is.
pub(crate) fn secrets(resolved: &Resolved) -> Vec<Given> {
    let secrets = resolved.secrets.iter();
    let secrets = secrets.map(|(purpose, reference)| Given {
        name: purpose.clone(),
        value: None,
        by: reference.by.clone(),
    });
    secrets.collect()
}

/// What `resolved` states beside its secrets.
pub(crate) fn values(resolved: &Resolved) -> Vec<Given> {
    // The address as it may be shown, which the parts of it are taken from.
    let shown = Typed::read(&resolved.uri().unwrap_or_default()).ok();
    let said = |name: &str, value: Option<String>, by: &Layer| Given {
        name: name.to_owned(),
        value,
        by: by.clone(),
    };
    let mut values = Vec::new();
    if let Some(address) = &resolved.address {
        let value = shown.as_ref().and_then(|typed| typed.address.clone());
        values.push(said("address", value, &address.by));
    }
    if let Some(port) = &resolved.port {
        values.push(said("port", Some(port.value.to_string()), &port.by));
    }
    if let Some(path) = &resolved.path {
        let value = shown.as_ref().and_then(|typed| typed.path.clone());
        values.push(said("path", value, &path.by));
    }
    let mut stated = |name: &str, stated: &Option<Stated<String>>| {
        if let Some(stated) = stated {
            values.push(said(name, plain(&stated.value), &stated.by));
        }
    };
    stated("user", &resolved.username);
    stated("relay", &resolved.via);
    stated("provider", &resolved.driver);
    for (name, option) in &resolved.options {
        let value = may_be_shown(name).then(|| option_text(&option.value));
        values.push(said(name, value.flatten(), &option.by));
    }
    values
}

/// `text`, unless it is an address with a password in it.
fn plain(text: &str) -> Option<String> {
    let secret =
        text.contains('@') && Typed::read(text).map_or(true, |typed| !typed.left_out.is_empty());
    (!secret).then(|| text.to_owned())
}

/// An option as one line; `None` when a part of it may hold a secret.
fn option_text(value: &Value) -> Option<String> {
    if let Ok(text) = <&str>::try_from(value) {
        return plain(text);
    }
    if !all_may_be_shown(value) {
        return None;
    }
    json::to_string(value, Presentation::new()).ok()
}

fn all_may_be_shown(value: &Value) -> bool {
    if let Ok(map) = <&guatiao::Map>::try_from(value) {
        return map
            .iter()
            .all(|entry| may_be_shown(entry.key()) && all_may_be_shown(entry.value()));
    }
    if let Ok(list) = <&guatiao::List>::try_from(value) {
        return list.iter().all(all_may_be_shown);
    }
    <&str>::try_from(value).map_or(true, |text| plain(text).is_some())
}

/// The record that states something, for a person.
fn from(shelf: &Shelf, by: &Layer) -> String {
    let id = by.id.as_str();
    let (kind, name) = match by.kind {
        Kind::Folder => ("folder", shelf.folders.get(id).map(|row| &row.name)),
        Kind::Host => ("host", shelf.hosts.get(id).map(|row| &row.name)),
        Kind::Connection => ("connection", shelf.connections.get(id).map(|row| &row.name)),
        Kind::Profile => ("profile", shelf.profiles.get(id).map(|row| &row.name)),
        Kind::Source => ("source", shelf.sources.get(id).map(|row| &row.name)),
        _ => ("record", None),
    };
    format!("{kind} {}", name.map_or(id, String::as_str))
}

fn write_text(rows: &[Row], resolve: bool, world: &mut World<'_>) -> Result<(), Failure> {
    let out = &mut world.out;
    if rows.is_empty() {
        return Ok(());
    }
    if !resolve {
        let heads = ["NAME", "FOLDER", "TAGS", "ADDRESS", "PASSWORD"];
        let mut table = vec![heads.map(str::to_owned).to_vec()];
        table.extend(rows.iter().map(|row| {
            vec![
                text::clean(&row.name),
                text::clean(&row.folder),
                text::clean(&row.tags.join(",")),
                text::clean(&row.address),
                if row.password { "kept" } else { "" }.to_owned(),
            ]
        }));
        write!(out, "{}", text::table(&table))?;
        return Ok(());
    }
    for row in rows {
        let Some(uses) = &row.resolved else {
            continue;
        };
        let mut head = format!("{}  ({})", row.name, uses.protocol);
        if !row.folder.is_empty() {
            head = format!("{head}  in {}", row.folder);
        }
        writeln!(out, "{}", text::clean(&head))?;
        let opens = uses.opens.as_ref().map(|opens| format!("a {opens}"));
        let opens = opens.or_else(|| uses.why_not.clone()).unwrap_or_default();
        let mut table = vec![vec![String::new(), "opens".to_owned(), opens]];
        if !row.tags.is_empty() {
            table.push(vec![String::new(), "tags".to_owned(), row.tags.join(",")]);
        }
        for said in &uses.values {
            let value = said
                .value
                .clone()
                .unwrap_or_else(|| "(not shown)".to_owned());
            let value = format!("{value}  from {}", said.from);
            table.push(vec![String::new(), said.name.clone(), value]);
        }
        for said in &uses.secrets {
            let value = format!("kept, from {}", said.from);
            table.push(vec![String::new(), said.name.clone(), value]);
        }
        for cell in table.iter_mut().flatten() {
            *cell = text::clean(cell);
        }
        write!(out, "{}", text::table(&table))?;
    }
    Ok(())
}
