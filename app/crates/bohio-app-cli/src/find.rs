//! Looking for machines, once: what announces itself, or what a kept source finds.

use std::collections::BTreeMap;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use bohio_app::BohioApp;
use bohio_app::model::{Ending, Event, Machine};
use guatiao::ToValue;

use crate::connect::{Went, answer, how};
use crate::{Failure, Format, INTERRUPTED, Places, World, kept, list, text};

/// What looks when no source is named.
const ANNOUNCED: &str = "mdns";
/// The longest the run waits for an event before it looks at the signal.
const PAUSE: Duration = Duration::from_millis(50);
/// The longest an end that was asked for is waited for.
const TO_END: Duration = Duration::from_secs(5);

#[derive(ToValue)]
struct Listed {
    machines: Vec<Machine>,
}

pub(crate) fn find(
    places: &Places,
    source: Option<&str>,
    format: Format,
    world: &mut World<'_>,
) -> Result<u8, Failure> {
    let source = source.map(|said| kept_source(places, said)).transpose()?;
    places.prepare()?;
    let core = BohioApp::new(&places.settings()).map_err(Failure::failed)?;
    let id = match &source {
        Some(source) => core.search_saved(source, false),
        None => core.search(ANNOUNCED, false),
    }
    .map_err(Failure::failed)?;
    // It may have ended already, and then only its end is left to hear.
    let search = core.session(id).ok();
    let mut machines = BTreeMap::new();
    let mut went = Went::default();
    let mut ending: Option<Instant> = None;
    let mut end = None;
    while end.is_none() && ending.is_none_or(|since| since.elapsed() <= TO_END) {
        if ending.is_none() && world.stop.load(Ordering::SeqCst) {
            ending = Some(Instant::now());
            core.stop_search(id);
        }
        for event in core.events(PAUSE) {
            if event.session() != id {
                continue;
            }
            match event {
                Event::Asked {
                    number,
                    question,
                    keepable,
                    vaults,
                    ..
                } => {
                    let reply = answer(world, None, &question, keepable, &vaults, &mut went);
                    if let Some(search) = &search {
                        match reply {
                            // A question nobody waits on any more takes no answer.
                            Some(reply) => drop(search.answer(number, reply)),
                            None => search.end(),
                        }
                    }
                }
                Event::Found { machine, .. } => {
                    machines.insert(machine.id.clone(), machine);
                }
                Event::Gone { id, .. } => {
                    machines.remove(&id);
                }
                Event::Notice { words, .. } => {
                    writeln!(world.err, "bohio-app-cli: {}", text::clean(&words))?;
                }
                Event::Ended { ending, words, .. } => end = Some((ending, words)),
                _ => {}
            }
        }
    }
    let mut machines: Vec<Machine> = machines.into_values().collect();
    machines.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
    write(machines, format, world)?;
    if went.gave_up || ending.is_some() {
        return Ok(INTERRUPTED);
    }
    let Some((ended, words)) = end else {
        return Err(Failure::failed("the search did not end"));
    };
    if matches!(ended, Ending::Closed | Ending::Exited) {
        return Ok(0);
    }
    let mut said = how(&ended).to_owned();
    if !words.is_empty() {
        said = format!("{said}: {words}");
    }
    for asked in &went.unasked {
        said = format!("{said}\nit asked this, and there is no terminal to ask at: {asked}");
    }
    Err(Failure::failed(said))
}

/// The id of the kept source `said` names, by its id or its name.
fn kept_source(places: &Places, said: &str) -> Result<String, Failure> {
    let none = || Failure::usage(format!("no source is named {}", text::clean(said)));
    let collection = kept::existing(places)?.ok_or_else(none)?;
    let shelf = kept::shelf(&collection)?;
    if let Some(source) = shelf.sources.get(said) {
        return Ok(source.id.clone());
    }
    let named: Vec<&str> = shelf
        .sources
        .values()
        .filter(|source| source.name == said)
        .map(|source| source.id.as_str())
        .collect();
    match named.as_slice() {
        [id] => Ok((*id).to_owned()),
        [] => Err(none()),
        several => Err(Failure::usage(format!(
            "several sources are named {}; give one of their ids: {}",
            text::clean(said),
            text::clean(&several.join(", "))
        ))),
    }
}

fn write(machines: Vec<Machine>, format: Format, world: &mut World<'_>) -> Result<(), Failure> {
    if format == Format::Json {
        return list::write_json(&mut *world.out, &Listed { machines });
    }
    if machines.is_empty() {
        writeln!(world.err, "nothing was found")?;
        return Ok(());
    }
    let heads = ["NAME", "GROUP", "STATE", "ADDRESS", "NOTE"];
    let mut table = vec![heads.map(str::to_owned).to_vec()];
    for machine in &machines {
        let first = [
            text::clean(&machine.name),
            text::clean(machine.group.as_deref().unwrap_or_default()),
            text::clean(machine.state.as_deref().unwrap_or_default()),
        ];
        let ways = machine.ways.iter().map(|way| text::clean(&way.address));
        let mut ways: Vec<String> = ways.collect();
        if ways.is_empty() {
            ways.push(String::new());
        }
        let advice = text::clean(machine.advice.as_deref().unwrap_or_default());
        for (at, way) in ways.into_iter().enumerate() {
            let mut row = if at == 0 {
                first.to_vec()
            } else {
                vec![String::new(); first.len()]
            };
            row.push(way);
            row.push(if at == 0 {
                advice.clone()
            } else {
                String::new()
            });
            table.push(row);
        }
    }
    write!(world.out, "{}", text::table(&table))?;
    Ok(())
}
