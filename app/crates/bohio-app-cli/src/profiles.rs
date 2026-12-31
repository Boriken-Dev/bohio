//! The kept profiles: what each applies to, and what it gives.

use std::cmp::Reverse;

use bohio_app_collection::{Kind, Layer, Match, Profile, Shelf};
use guatiao::ToValue;

use crate::list::{self, Given};
use crate::{Failure, Format, Places, World, kept, text};

#[derive(ToValue)]
struct Listed {
    profiles: Vec<Row>,
}

#[derive(ToValue)]
struct Row {
    id: String,
    name: String,
    priority: i64,
    applies_to: Match,
    gives: Vec<Gives>,
    /// What it keeps a secret for.
    secrets: Vec<String>,
    /// It applies to no connection that is kept.
    unused: bool,
}

#[derive(ToValue)]
struct Gives {
    name: String,
    /// Absent for what may hold a secret.
    value: Option<String>,
}

pub(crate) fn profiles(
    places: &Places,
    connection: Option<&str>,
    format: Format,
    world: &mut World<'_>,
) -> Result<u8, Failure> {
    let shelf = match kept::existing(places)? {
        Some(collection) => kept::shelf(&collection)?,
        None => {
            writeln!(world.err, "{}", kept::NOTHING)?;
            Shelf::default()
        }
    };
    let rows = rows(&shelf, connection)?;
    match format {
        Format::Json => list::write_json(&mut *world.out, &Listed { profiles: rows })?,
        Format::Text => write_text(&rows, world)?,
    }
    Ok(0)
}

/// Every profile; with `connection`, those that give it something, and that only.
fn rows(shelf: &Shelf, connection: Option<&str>) -> Result<Vec<Row>, Failure> {
    let resolved = match connection {
        Some(said) => Some(shelf.resolve(kept::connection(shelf, said)?)),
        None => None,
    };
    let mut profiles: Vec<&Profile> = shelf.profiles.values().collect();
    profiles.sort_by_key(|profile| (Reverse(profile.priority), &profile.name));
    let rows = profiles.into_iter().filter_map(|profile| {
        let mut stated = match &resolved {
            Some(resolved) => resolved.clone(),
            None => shelf.profile(&profile.id)?,
        };
        // An address is written by a protocol, and a profile need name none.
        if stated.scheme.is_empty() {
            "any".clone_into(&mut stated.scheme);
        }
        let own = |by: &Layer| by.kind == Kind::Profile && by.id == profile.id;
        let own_of = |given: Vec<Given>| given.into_iter().filter(move |given| own(&given.by));
        let gives: Vec<Gives> = own_of(list::values(&stated))
            .map(|given| Gives {
                name: given.name,
                value: given.value,
            })
            .collect();
        let secrets: Vec<String> = own_of(list::secrets(&stated))
            .map(|given| given.name)
            .collect();
        if resolved.is_some() && gives.is_empty() && secrets.is_empty() {
            return None;
        }
        let mut connections = shelf.connections.values();
        Some(Row {
            id: profile.id.clone(),
            name: profile.name.clone(),
            priority: profile.priority,
            applies_to: profile.matches.clone(),
            gives,
            secrets,
            unused: !connections.any(|connection| shelf.applies_to(profile, connection)),
        })
    });
    Ok(rows.collect())
}

fn write_text(rows: &[Row], world: &mut World<'_>) -> Result<(), Failure> {
    for row in rows {
        let mut head = format!("{}  (priority {})", row.name, row.priority);
        if row.unused {
            head.push_str("  applies to no kept connection");
        }
        writeln!(world.out, "{}", text::clean(&head))?;
        let cells = |name: &str, value: String| {
            vec![String::new(), text::clean(name), text::clean(&value)]
        };
        let mut table = vec![cells("applies to", asked(&row.applies_to))];
        table.extend(row.gives.iter().map(|gives| {
            let value = gives.value.clone();
            cells(
                &gives.name,
                value.unwrap_or_else(|| "(not shown)".to_owned()),
            )
        }));
        let secrets = row.secrets.iter();
        table.extend(secrets.map(|name| cells(name, "kept".to_owned())));
        write!(world.out, "{}", text::table(&table))?;
    }
    Ok(())
}

/// What a profile applies to, in words.
fn asked(matches: &Match) -> String {
    let mut words = Vec::new();
    if !matches.tags.is_empty() {
        words.push(format!("tags {}", matches.tags.join(",")));
    }
    let patterns = [
        ("folder", &matches.folder),
        ("host", &matches.host),
        ("protocol", &matches.scheme),
    ];
    for (name, pattern) in patterns {
        words.extend(pattern.as_ref().map(|pattern| format!("{name} {pattern}")));
    }
    words.extend(matches.kind.map(|kind| {
        let kind = match kind {
            Kind::Folder => "folders",
            Kind::Host => "hosts",
            Kind::Connection => "connections",
            Kind::Source => "sources",
            _ => "other records",
        };
        format!("only {kind}")
    }));
    if words.is_empty() {
        "nothing".to_owned()
    } else {
        words.join(", ")
    }
}
