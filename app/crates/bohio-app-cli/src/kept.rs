//! The collection, opened as the app opens it.

use bohio_app_collection::{Collection, Contents, Folder, Shelf};

use crate::{Failure, Places};

/// What a reading command says when nothing is kept yet.
pub(crate) const NOTHING: &str = "nothing is kept yet";

/// The collection when there is one. Nothing is made.
pub(crate) fn existing(places: &Places) -> Result<Option<Collection>, Failure> {
    let setup = places.setup().map_err(Failure::failed)?;
    let location = setup
        .collection(&places.collection_file())
        .map_err(Failure::failed)?;
    if location.file_path().is_some_and(|file| !file.exists()) {
        return Ok(None);
    }
    Ok(Some(Collection::open(location)?))
}

/// The collection, made when there is none.
pub(crate) fn made(places: &Places) -> Result<Collection, Failure> {
    places.prepare()?;
    let setup = places.setup().map_err(Failure::failed)?;
    let location = setup
        .collection(&places.collection_file())
        .map_err(Failure::failed)?;
    Ok(Collection::open(location)?)
}

/// The records of `collection`.
pub(crate) fn shelf(collection: &Collection) -> Result<Shelf, Failure> {
    let contents: Contents = collection.contents()?;
    Ok(Shelf::from(contents))
}

/// The folders `said` names: the one with that id, else all with that name.
pub(crate) fn folders<'a>(shelf: &'a Shelf, said: &str) -> Vec<&'a Folder> {
    match shelf.folders.get(said) {
        Some(folder) => vec![folder],
        None => shelf
            .folders
            .values()
            .filter(|folder| folder.name == said)
            .collect(),
    }
}

/// The ids and the names of what the record in `parent` is in, from the outside in.
pub(crate) fn around<'a>(shelf: &'a Shelf, parent: Option<&'a str>) -> Vec<(&'a str, &'a str)> {
    let mut around: Vec<(&str, &str)> = Vec::new();
    let mut at = parent;
    while let Some(id) = at {
        // A record may not be in itself, however it came to say so.
        if around.iter().any(|(seen, _)| *seen == id) {
            break;
        }
        if let Some(host) = shelf.hosts.get(id) {
            around.push((id, &host.name));
            at = host.parent.as_deref();
        } else if let Some(folder) = shelf.folders.get(id) {
            around.push((id, &folder.name));
            at = folder.parent.as_deref();
        } else {
            break;
        }
    }
    around.reverse();
    around
}

/// Where the record in `parent` is, for a person.
pub(crate) fn path(shelf: &Shelf, parent: Option<&str>) -> String {
    let names: Vec<&str> = around(shelf, parent)
        .into_iter()
        .map(|(_, name)| name)
        .collect();
    names.join(" / ")
}
