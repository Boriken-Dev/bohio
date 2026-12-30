//! Lets other apps in with no window. Who came, what they opened and how it ended is logged; nobody here is asked
//! anything.

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime};

use bohio_app::BohioApp;
use bohio_app::model::{Event, Reply, Serving};
use guatiao::Timestamp;

use crate::connect::how;
use crate::{Failure, Places, ServeArgs, World, kept, questions, text};

/// The longest the signal waits to be seen.
const PAUSE: Duration = Duration::from_millis(200);

pub(crate) fn serve(
    places: &Places,
    args: &ServeArgs,
    world: &mut World<'_>,
) -> Result<u8, Failure> {
    let endpoints = endpoints(places, args)?;
    let announce = !args.unannounced && announces(places)?;
    places.prepare()?;
    let core = BohioApp::new(&places.settings()).map_err(Failure::failed)?;
    let served = core
        .serve(&Serving::at(endpoints).announced(announce))
        .map_err(Failure::failed)?;
    for endpoint in &served.endpoints {
        writeln!(world.out, "listening at {endpoint}")?;
    }
    writeln!(world.out, "id: {}", served.id)?;
    if let Some(name) = &served.announced_as {
        writeln!(world.out, "announced on the local network as {name}")?;
    }
    if let Some(why) = &served.not_announced {
        writeln!(world.err, "{why}")?;
    }
    world.out.flush()?;
    let mut log = Log {
        core: &core,
        places,
        world,
        opened: HashMap::new(),
    };
    while !log.world.stop.load(Ordering::SeqCst) {
        for event in core.events(PAUSE) {
            log.told(event)?;
        }
    }
    core.stop_serving();
    for event in core.events(Duration::ZERO) {
        log.told(event)?;
    }
    log.line("stopped")?;
    Ok(0)
}

/// Whether the person lets the app be announced.
fn announces(places: &Places) -> Result<bool, Failure> {
    let kept = kept::existing(places)?;
    let chosen = kept.map(|collection| collection.choices()).transpose()?;
    Ok(chosen.and_then(|chosen| chosen.announce).unwrap_or(true))
}

/// The ones given, else those the person told the app.
fn endpoints(places: &Places, args: &ServeArgs) -> Result<Vec<String>, Failure> {
    if !args.at.is_empty() {
        return Ok(args.at.clone());
    }
    let kept = match kept::existing(places)? {
        Some(collection) => collection.choices()?.share_at,
        None => None,
    };
    kept.filter(|endpoints| !endpoints.is_empty())
        .ok_or_else(|| {
            Failure::usage(
                "nothing says where to listen: give --at, as --at tcp://127.0.0.1:7630 for this computer's \
                 programs, or --at pipe://bohio-app",
            )
        })
}

struct Log<'a, 'w> {
    core: &'a BohioApp,
    places: &'a Places,
    world: &'a mut World<'w>,
    /// Who has what open, by the number its events come under.
    opened: HashMap<u64, String>,
}

impl Log<'_, '_> {
    fn line(&mut self, words: &str) -> Result<(), Failure> {
        let now = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .ok()
            .and_then(|since| i64::try_from(since.as_secs()).ok())
            .and_then(|seconds| Timestamp::from_unix(seconds, 0).ok());
        if let Some(now) = now {
            write!(self.world.err, "{now} ")?;
        }
        writeln!(self.world.err, "{}", text::clean(words))?;
        self.world.err.flush()?;
        Ok(())
    }

    fn told(&mut self, event: Event) -> Result<(), Failure> {
        match event {
            Event::Knocked { app, from } => {
                let from = from.map(|from| format!(" from {from}")).unwrap_or_default();
                let config = self.places.config.as_ref();
                let config = config.map(|file| format!(" --config \"{}\"", file.display()));
                let config = config.unwrap_or_default();
                self.line(&format!(
                    "an app that is not let in came{from}, with the id {app}; to let it in: \
                     bohio-app-cli{config} guests allow {app} --name NAME"
                ))
            }
            Event::Visited {
                session,
                app,
                connection,
                here,
            } => {
                let (guest, connection) = (self.guest(&app), self.connection(&connection));
                let what = format!("{guest} on {connection}");
                if here {
                    self.opened.insert(session, what);
                    self.line(&format!("{guest} opened {connection}"))
                } else {
                    self.line(&format!("{guest} left {connection}"))
                }
            }
            Event::Asked {
                session,
                number,
                question,
                ..
            } => {
                if let Ok(asking) = self.core.session(session) {
                    // A question nobody waits on any more takes no answer.
                    drop(asking.answer(number, Reply::declined()));
                }
                let who = self.who(session);
                let asked = questions::said(&question);
                self.line(&format!(
                    "{who}: declined, as nobody is asked here: {asked}. Open it once with bohio-app-cli connect, or keep \
                     what it asks"
                ))
            }
            Event::Notice { session, words } => {
                let who = self.who(session);
                self.line(&format!("{who}: {words}"))
            }
            Event::Ended {
                session,
                ending,
                words,
                ..
            } => {
                let how = how(&ending);
                let words = if words.is_empty() {
                    words
                } else {
                    format!(": {words}")
                };
                match self.opened.remove(&session) {
                    Some(what) => self.line(&format!("{what}: {how}{words}")),
                    None => self.line(&format!("a machine for an app: {how}{words}")),
                }
            }
            _ => Ok(()),
        }
    }

    fn who(&self, session: u64) -> String {
        let known = self.opened.get(&session).cloned();
        known.unwrap_or_else(|| "a machine for an app".to_owned())
    }

    /// What the guest `id` is called.
    fn guest(&self, id: &str) -> String {
        let shared = self.core.collection().ok();
        let shared = shared.and_then(|collection| collection.shared().ok());
        shared
            .and_then(|shared| shared.guests.into_iter().find(|guest| guest.id == id))
            .map_or_else(|| id.to_owned(), |guest| guest.name)
    }

    fn connection(&self, id: &str) -> String {
        let shelf = self.core.collection().ok();
        let shelf = shelf.and_then(|collection| kept::shelf(collection).ok());
        shelf
            .and_then(|shelf| shelf.connections.get(id).map(|row| row.name.clone()))
            .unwrap_or_else(|| id.to_owned())
    }
}
