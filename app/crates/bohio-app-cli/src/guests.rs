//! The apps that may come and what they are given: the records the app's Sharing page keeps.

use std::time::SystemTime;

use bohio_app_collection::{Collection, Guest, Share, Shelf};
use coqui_peer::PeerId;
use guatiao::Timestamp;

use crate::{Failure, GuestsCommand, Places, World, kept, text};

/// What a folder is shared with, as the app's page shares it.
const OPERATOR: &str = "operator";

pub(crate) fn guests(
    places: &Places,
    command: Option<&GuestsCommand>,
    world: &mut World<'_>,
) -> Result<u8, Failure> {
    match command {
        None | Some(GuestsCommand::List) => list(places, world),
        Some(GuestsCommand::Allow { id, name, folders }) => allow(places, id, name, folders, world),
        Some(GuestsCommand::Remove { id }) => remove(places, id, world),
    }
}

fn list(places: &Places, world: &mut World<'_>) -> Result<u8, Failure> {
    let Some(collection) = kept::existing(places)? else {
        writeln!(world.err, "{}", kept::NOTHING)?;
        return Ok(0);
    };
    let shared = collection.shared()?;
    let shelf = kept::shelf(&collection)?;
    if shared.guests.is_empty() {
        writeln!(world.err, "no app is let in")?;
    }
    for guest in &shared.guests {
        let line = format!("{}  {}  since {}", guest.name, guest.id, guest.at);
        writeln!(world.out, "{}", text::clean(&line))?;
        for share in shared.shares.iter().filter(|share| share.guest == guest.id) {
            let what = shared_what(&shelf, share.record.as_deref());
            let line = format!("{} on {what}", rights(share));
            writeln!(world.out, "  {}", text::clean(&line))?;
        }
    }
    Ok(0)
}

/// What `share` allows or takes away.
fn rights(share: &Share) -> String {
    let rights = share.rights.join(", ");
    if share.denied {
        format!("denied {rights}")
    } else {
        rights
    }
}

/// What a share is of, for a person.
fn shared_what(shelf: &Shelf, record: Option<&str>) -> String {
    let Some(id) = record else {
        return "everything".to_owned();
    };
    let folder = shelf.folders.get(id).map(|row| ("folder", &row.name));
    let host = || shelf.hosts.get(id).map(|row| ("host", &row.name));
    let connection = || {
        shelf
            .connections
            .get(id)
            .map(|row| ("connection", &row.name))
    };
    match folder.or_else(host).or_else(connection) {
        Some((kind, name)) => format!("the {kind} {name}"),
        None => "a record that is gone".to_owned(),
    }
}

fn allow(
    places: &Places,
    id: &str,
    name: &str,
    folders: &[String],
    world: &mut World<'_>,
) -> Result<u8, Failure> {
    if id.parse::<PeerId>().is_err() {
        return Err(Failure::usage(
            "that is not the id of an app: give the one it shows of itself",
        ));
    }
    if name.trim().is_empty() {
        return Err(Failure::usage("an app is let in by a name"));
    }
    // Every folder is found before anything is written.
    let shelf = match kept::existing(places)? {
        Some(collection) => kept::shelf(&collection)?,
        None => Shelf::default(),
    };
    let mut chosen = Vec::new();
    for said in folders {
        match kept::folders(&shelf, said).as_slice() {
            [folder] => chosen.push((folder.id.clone(), folder.name.clone())),
            [] => {
                let words = format!("there is no folder {}", text::clean(said));
                return Err(Failure::usage(words));
            }
            several => {
                let ids: Vec<&str> = several.iter().map(|folder| folder.id.as_str()).collect();
                return Err(Failure::usage(format!(
                    "several folders are named {}; give one of their ids: {}",
                    text::clean(said),
                    text::clean(&ids.join(", "))
                )));
            }
        }
    }
    let collection = kept::made(places)?;
    let shared = collection.shared()?;
    let known = shared.guests.iter().find(|guest| guest.id == id);
    let since = known.map_or_else(now, |guest| guest.at);
    collection.let_in(&Guest::new(id, name, since))?;
    writeln!(world.out, "{} may come", text::clean(name))?;
    for (record, folder) in chosen {
        share(&collection, &shared.shares, id, record, &folder, world)?;
    }
    Ok(0)
}

fn share(
    collection: &Collection,
    shares: &[Share],
    guest: &str,
    record: String,
    folder: &str,
    world: &mut World<'_>,
) -> Result<(), Failure> {
    let before = shares
        .iter()
        .find(|share| share.guest == guest && share.record.as_deref() == Some(&record));
    let said = match before {
        // What the app was given by hand is not widened here.
        Some(share) => format!("the folder {folder} stays as it was: {}", rights(share)),
        None => {
            collection.share(&Share::new(guest, Some(record), [OPERATOR]))?;
            format!("the folder {folder} is shared with it: {OPERATOR}")
        }
    };
    writeln!(world.out, "{}", text::clean(&said))?;
    Ok(())
}

fn remove(places: &Places, id: &str, world: &mut World<'_>) -> Result<u8, Failure> {
    let none = || Failure::usage(format!("no app with the id {} is let in", text::clean(id)));
    let collection = kept::existing(places)?.ok_or_else(none)?;
    let shared = collection.shared()?;
    let guest = shared
        .guests
        .iter()
        .find(|guest| guest.id == id)
        .ok_or_else(none)?;
    collection.turn_away(id)?;
    writeln!(world.out, "{} may no longer come", text::clean(&guest.name))?;
    Ok(0)
}

fn now() -> Timestamp {
    Timestamp::try_from(SystemTime::now()).unwrap_or_else(|_| {
        // The epoch is a time whatever the clock says.
        Timestamp::from_unix(0, 0).expect("the epoch is a time")
    })
}
