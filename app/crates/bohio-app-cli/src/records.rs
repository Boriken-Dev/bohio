//! Keeping, renaming, moving and removing records, as the app does.

use bohio_app::model::Open;
use bohio_app_collection::{Collection, Kept, Kind, Record, Shelf, Typed};

use crate::{Failure, Places, World, kept, text};

pub(crate) fn add(
    places: &Places,
    address: &str,
    name: Option<&str>,
    inside: Option<&str>,
    world: &mut World<'_>,
) -> Result<u8, Failure> {
    let typed = Typed::read(address).map_err(Failure::usage)?;
    if !typed.left_out.is_empty() {
        return Err(Failure::usage(
            "an address with a secret in it is not taken; leave it out and it is asked for",
        ));
    }
    let surface = bohio_app::usual_surface(address);
    let mut connection =
        bohio_app::connection_of(&Open::new(address, surface)).map_err(Failure::usage)?;
    let opened = bohio_app::protocols().protocols;
    if connection.scheme != "bohio" && opened.iter().all(|one| one.scheme != connection.scheme) {
        return Err(Failure::usage(format!(
            "this version of Bohío does not open {} connections",
            text::clean(&connection.scheme)
        )));
    }
    if let Some(name) = name {
        connection.name = named(name)?;
    }
    if let Some(said) = inside {
        let shelf = match kept::existing(places)? {
            Some(collection) => kept::shelf(&collection)?,
            None => Shelf::default(),
        };
        connection.parent = Some(place(&shelf, said)?);
    }
    let said = format!("{} is kept, id {}", connection.name, connection.id);
    kept::made(places)?.save(&Record::Connection(connection), None)?;
    writeln!(world.out, "{}", text::clean(&said))?;
    Ok(0)
}

pub(crate) fn rename(
    places: &Places,
    what: &str,
    new: &str,
    world: &mut World<'_>,
) -> Result<u8, Failure> {
    let new = named(new)?;
    let (collection, mut found, _) = find(places, what)?;
    let said = format!("{} is now {new}", name_of(&found.record));
    match &mut found.record {
        Record::Folder(row) => row.name = new,
        Record::Host(row) => row.name = new,
        Record::Connection(row) => row.name = new,
        Record::Profile(row) => row.name = new,
        Record::Source(row) => row.name = new,
        _ => return Err(unknown()),
    }
    collection.save(&found.record, Some(found.revision))?;
    writeln!(world.out, "{}", text::clean(&said))?;
    Ok(0)
}

pub(crate) fn move_to(
    places: &Places,
    what: &str,
    inside: Option<&str>,
    world: &mut World<'_>,
) -> Result<u8, Failure> {
    let (collection, mut found, shelf) = find(places, what)?;
    let into = inside.map(|said| place(&shelf, said)).transpose()?;
    let to_host = into.as_ref().is_some_and(|id| shelf.hosts.contains_key(id));
    if to_host && !matches!(found.record, Record::Connection(_)) {
        return Err(Failure::usage("only a connection can be in a host"));
    }
    let parent = match &mut found.record {
        Record::Folder(row) => &mut row.parent,
        Record::Host(row) => &mut row.parent,
        Record::Connection(row) => &mut row.parent,
        _ => {
            return Err(Failure::usage(
                "only a folder, a host or a connection is in a folder",
            ));
        }
    };
    parent.clone_from(&into);
    collection.save(&found.record, Some(found.revision))?;
    let at = match into {
        Some(id) => format!("is in {}", kept::path(&shelf, Some(&id))),
        None => "is at the top".to_owned(),
    };
    let said = format!("{} {at}", name_of(&found.record));
    writeln!(world.out, "{}", text::clean(&said))?;
    Ok(0)
}

pub(crate) fn remove(
    places: &Places,
    what: &str,
    yes: bool,
    world: &mut World<'_>,
) -> Result<u8, Failure> {
    let (collection, found, shelf) = find(places, what)?;
    let name = name_of(&found.record);
    let id = id_of(&found.record);
    let kind = kind_of(&found.record)?;
    // A connection inside a host is a way into it, and means nothing without it.
    let goes = kind == Kind::Host;
    if !yes {
        let Some(ask) = &mut world.ask else {
            return Err(Failure::usage(
                "remove asks at a terminal, and there is none; --yes removes without asking",
            ));
        };
        let inside = inside(&shelf, id);
        if !inside.is_empty() {
            let happens = if goes {
                "is removed too"
            } else {
                "moves out of it"
            };
            let words = format!("What is in it {happens}: {}.", inside.join(", "));
            ask.tell(&text::clean(&words));
        }
        let prompt = format!("Remove {}? yes, no [no]: ", text::clean(name));
        let Some(said) = ask.line(&prompt, false) else {
            return Ok(crate::INTERRUPTED);
        };
        if !matches!(said.trim().to_lowercase().as_str(), "yes" | "y") {
            return Err(Failure::failed("nothing was removed"));
        }
    }
    collection.remove(kind, id, goes)?;
    writeln!(world.out, "{} is removed", text::clean(name))?;
    Ok(0)
}

/// The names of what is in the folder or the host `id`.
fn inside<'a>(shelf: &'a Shelf, id: &str) -> Vec<&'a str> {
    let within = |parent: &Option<String>| parent.as_deref() == Some(id);
    let folders = shelf.folders.values().filter(|row| within(&row.parent));
    let hosts = shelf.hosts.values().filter(|row| within(&row.parent));
    let connections = shelf.connections.values().filter(|row| within(&row.parent));
    folders
        .map(|row| row.name.as_str())
        .chain(hosts.map(|row| row.name.as_str()))
        .chain(connections.map(|row| row.name.as_str()))
        .collect()
}

fn named(name: &str) -> Result<String, Failure> {
    if name.trim().is_empty() {
        return Err(Failure::usage("a name cannot be empty"));
    }
    Ok(name.to_owned())
}

/// The one record `said` names, by its id or its name, with the collection it is in and all that is kept.
fn find(places: &Places, said: &str) -> Result<(Collection, Kept, Shelf), Failure> {
    let none = || {
        let words = format!("nothing kept is named {}", text::clean(said));
        Failure::usage(words)
    };
    let collection = kept::existing(places)?.ok_or_else(none)?;
    let records = collection.contents()?.records;
    let shelf: Shelf = records.iter().map(|kept| kept.record.clone()).collect();
    let by_id = records.iter().filter(|kept| id_of(&kept.record) == said);
    let mut found: Vec<&Kept> = by_id.collect();
    if found.is_empty() {
        let by_name = records.iter().filter(|kept| name_of(&kept.record) == said);
        found = by_name.collect();
    }
    match found.as_slice() {
        [one] => {
            let one = (*one).clone();
            Ok((collection, one, shelf))
        }
        [] => Err(none()),
        several => {
            let mut lines = Vec::new();
            for kept in several {
                let kind = kind_word(kind_of(&kept.record)?);
                lines.push(format!("  {kind} {}", id_of(&kept.record)));
            }
            Err(Failure::usage(format!(
                "several records are named {}; give the id of one:\n{}",
                text::clean(said),
                lines.join("\n")
            )))
        }
    }
}

/// The id of the folder or the host `said` names.
fn place(shelf: &Shelf, said: &str) -> Result<String, Failure> {
    let ids: Vec<&String> = if let Some((id, _)) = shelf.hosts.get_key_value(said) {
        vec![id]
    } else if let Some((id, _)) = shelf.folders.get_key_value(said) {
        vec![id]
    } else {
        let folders = shelf.folders.values().filter(|row| row.name == said);
        let hosts = shelf.hosts.values().filter(|row| row.name == said);
        folders
            .map(|row| &row.id)
            .chain(hosts.map(|row| &row.id))
            .collect()
    };
    match ids.as_slice() {
        [id] => Ok((*id).clone()),
        [] => {
            let words = format!("there is no folder or host {}", text::clean(said));
            Err(Failure::usage(words))
        }
        several => {
            let ids: Vec<&str> = several.iter().map(|id| id.as_str()).collect();
            Err(Failure::usage(format!(
                "several folders or hosts are named {}; give one of their ids: {}",
                text::clean(said),
                text::clean(&ids.join(", "))
            )))
        }
    }
}

fn id_of(record: &Record) -> &str {
    match record {
        Record::Folder(row) => &row.id,
        Record::Host(row) => &row.id,
        Record::Connection(row) => &row.id,
        Record::Profile(row) => &row.id,
        Record::Source(row) => &row.id,
        _ => "",
    }
}

fn name_of(record: &Record) -> &str {
    match record {
        Record::Folder(row) => &row.name,
        Record::Host(row) => &row.name,
        Record::Connection(row) => &row.name,
        Record::Profile(row) => &row.name,
        Record::Source(row) => &row.name,
        _ => "",
    }
}

fn kind_of(record: &Record) -> Result<Kind, Failure> {
    Ok(match record {
        Record::Folder(_) => Kind::Folder,
        Record::Host(_) => Kind::Host,
        Record::Connection(_) => Kind::Connection,
        Record::Profile(_) => Kind::Profile,
        Record::Source(_) => Kind::Source,
        _ => return Err(unknown()),
    })
}

fn kind_word(kind: Kind) -> &'static str {
    match kind {
        Kind::Folder => "folder",
        Kind::Host => "host",
        Kind::Connection => "connection",
        Kind::Profile => "profile",
        Kind::Source => "source",
        _ => "record",
    }
}

/// `Record` may grow.
fn unknown() -> Failure {
    Failure::failed("this is a kind of record this program does not change")
}
