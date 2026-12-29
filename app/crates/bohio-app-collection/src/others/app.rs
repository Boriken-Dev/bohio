//! All that a person keeps in one file, to be taken to another computer: JSON with `bohio-app`, the version of the file, and
//! `records`, each as [`Record`] has it.
//!
//! A file can come from anybody, and a setting may name a program that runs when a connection is opened, or a file on
//! another machine that is asked for with the person's own account. Such settings are left out, and told.

use std::collections::{BTreeMap, HashSet};

use guatiao::{Alloc, FromValue, Map, ToValue, TryAsRef, Value};
use guatiao_serde::Presentation;
use guatiao_serde::text::json;

use super::{At, Error, Found, Taking, Tool, label, or_unnamed};
use crate::record::{Connection, Profile, Record};
use crate::typed;

/// The version that is written, and the newest that is read.
const VERSION: u32 = 1;

/// Settings of providers that name a program to run, or what one is given.
const PROGRAMS: [&str; 3] = ["ssh_program", "ssh_args", "xauth"];

/// Writes `records` as [`read`] reads them. Where a secret is kept is in it. The secret is not, also when somebody wrote it
/// into a record by hand.
pub(crate) fn write(records: impl IntoIterator<Item = Record>) -> Result<String, String> {
    let records: Vec<_> = records
        .into_iter()
        .map(|mut record| {
            open(&mut record)
                .1
                .retain(|name, _| typed::may_be_shown(name));
            if let Record::Connection(Connection { path, .. })
            | Record::Profile(Profile { path, .. }) = &mut record
                && let Some(path) = path
            {
                *path = typed::without_secrets(path);
            }
            record
        })
        .collect();
    let mut file = Map::new();
    file.set("bohio-app", Value::from(VERSION));
    file.set(
        "records",
        records.to_value().map_err(|error| error.to_string())?,
    );
    let mut text = json::to_string_pretty(&file.into(), Presentation::new())
        .map_err(|error| error.to_string())?;
    text.push('\n');
    Ok(text)
}

/// Reads what [`write`] wrote. Folders come before what is in them, then hosts, and the rest after.
pub(super) fn read(text: &str) -> Result<Found, Error> {
    let value = json::from_str(text, Alloc::rust(), Presentation::new())
        .map_err(|_| Error::Damaged { line: 1 })?;
    let file = Map::try_from(value).map_err(|_| Error::Unknown)?;
    let version = file.get("bohio-app").ok_or(Error::Unknown)?;
    if u32::try_from(version).map_err(|_| Error::Unknown)? > VERSION {
        return Err(Error::Newer);
    }
    let records = file.get("records").ok_or(Error::Unknown)?;
    let records = <&[Value]>::try_from(records).map_err(|_| Error::Unknown)?;
    let mut taking = Taking::default();
    let mut ids = HashSet::new();
    for (number, value) in (1..).zip(records) {
        let name = TryAsRef::<Map>::try_as_ref(value)
            .and_then(|map| TryAsRef::<str>::try_as_ref(map.get("name")?))
            .map(label)
            .unwrap_or_default();
        let at = At {
            name: &name,
            number,
        };
        match Record::from_value(value) {
            Ok(record) if id_of(&record).is_empty() => taking.left(at, "id", "it has no id"),
            Ok(record) if !ids.insert(id_of(&record).to_owned()) => {
                taking.left(at, "id", "it is in the file twice");
            }
            Ok(mut record) => {
                let (called, options) = open(&mut record);
                *called = or_unnamed(name.clone());
                harmless(options, at, &mut taking);
                taking.records.push(record);
            }
            Err(error) => taking.left(at, "", format!("it does not read: {error}")),
        }
        taking.room()?;
    }
    taking.records = in_order(taking.records);
    taking.done(Tool::App)
}

fn id_of(record: &Record) -> &str {
    match record {
        Record::Folder(row) => &row.id,
        Record::Host(row) => &row.id,
        Record::Connection(row) => &row.id,
        Record::Profile(row) => &row.id,
        Record::Source(row) => &row.id,
    }
}

/// The name and the settings of a record.
fn open(record: &mut Record) -> (&mut String, &mut BTreeMap<String, Value>) {
    match record {
        Record::Folder(row) => (&mut row.name, &mut row.options),
        Record::Host(row) => (&mut row.name, &mut row.options),
        Record::Connection(row) => (&mut row.name, &mut row.options),
        Record::Profile(row) => (&mut row.name, &mut row.options),
        Record::Source(row) => (&mut row.name, &mut row.options),
    }
}

/// Takes out of `options` what would act on this machine.
fn harmless(options: &mut BTreeMap<String, Value>, at: At<'_>, taking: &mut Taking) {
    options.retain(|name, value| {
        let elsewhere = TryAsRef::<str>::try_as_ref(value)
            .map(str::trim_start)
            .is_some_and(|text| text.starts_with("\\\\") || text.starts_with("//"));
        let why = if PROGRAMS.contains(&name.as_str()) {
            "it says what program is run: set it again if you trust the file"
        } else if elsewhere {
            "it is a file on another machine: set it again if you trust the file"
        } else {
            return true;
        };
        taking.left(at, name, why);
        false
    });
}

/// Each folder after the one it is in, then the hosts, then the rest.
fn in_order(records: Vec<Record>) -> Vec<Record> {
    let rank = |record: &Record| match record {
        Record::Folder(_) => 0,
        Record::Host(_) => 1,
        _ => 2,
    };
    let (mut folders, mut rest): (Vec<_>, Vec<_>) =
        records.into_iter().partition(|record| rank(record) == 0);
    rest.sort_by_key(rank);
    let mut waiting: HashSet<_> = folders.iter().map(|each| id_of(each).to_owned()).collect();
    let mut ordered = Vec::new();
    // One pass for each level. Folders inside themselves are left as they are, and refused when they are kept.
    loop {
        let before = folders.len();
        let (ready, inside): (Vec<_>, Vec<_>) = folders.into_iter().partition(|each| match each {
            Record::Folder(row) => row
                .parent
                .as_ref()
                .is_none_or(|parent| !waiting.contains(parent)),
            _ => true,
        });
        for each in &ready {
            waiting.remove(id_of(each));
        }
        ordered.extend(ready);
        folders = inside;
        if folders.is_empty() || folders.len() == before {
            break;
        }
    }
    ordered.extend(folders);
    ordered.extend(rest);
    ordered
}
