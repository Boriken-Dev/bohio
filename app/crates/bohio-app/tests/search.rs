//! Looking for machines, with a stand-in for adb's server that says which phones there are.

mod common;

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

use bohio_app::Error;
use bohio_app::model::{Ending, Event, Machine, Surface};
use bohio_app_collection::{Record, Source};

use common::*;

const PHONE: &str = "R5CT\tdevice product:tab model:Galaxy_Tab device:tab transport_id:1\n";

/// adb's server, as far as it lists its phones.
struct Phones(TcpListener);

impl Phones {
    fn new() -> Self {
        Self(TcpListener::bind("127.0.0.1:0").unwrap())
    }

    /// The connection of the next one who asks for them.
    fn asked(&self) -> TcpStream {
        let (mut asker, _) = self.0.accept().unwrap();
        let mut length = [0; 4];
        asker.read_exact(&mut length).unwrap();
        let length = usize::from_str_radix(std::str::from_utf8(&length).unwrap(), 16).unwrap();
        let mut service = vec![0; length];
        asker.read_exact(&mut service).unwrap();
        assert!(service.starts_with(b"host:track-devices"));
        asker.write_all(b"OKAY").unwrap();
        asker
    }

    /// Keeps a source that asks this one, and answers its id.
    fn keep(&self, app: &App) -> String {
        let mut source = Source::default();
        source.id = "phones".to_owned();
        source.name = "The phones".to_owned();
        source.provider = "adb-phones".to_owned();
        let place = self.0.local_addr().unwrap().to_string();
        source
            .options
            .insert("adb_server".to_owned(), place.as_str().into());
        let collection = app.core.collection().unwrap();
        collection.save(&Record::Source(source), None).unwrap();
        "phones".to_owned()
    }
}

fn say(asker: &mut TcpStream, list: &str) {
    write!(asker, "{:04x}{list}", list.len()).unwrap();
}

/// The events of the search `id` until `done` says that is all.
fn heard(app: &App, id: u64, done: impl Fn(&Event) -> bool) -> Vec<Event> {
    let until = Instant::now() + WAIT;
    let mut heard = Vec::new();
    while !heard.iter().any(&done) {
        assert!(Instant::now() < until, "{heard:?}");
        heard.extend(app.core.events(Duration::from_millis(100)));
    }
    assert!(heard.iter().all(|event| event.session() == id), "{heard:?}");
    heard
}

fn found(events: &[Event]) -> Vec<&Machine> {
    let found = events.iter().filter_map(|event| match event {
        Event::Found { machine, .. } => Some(machine),
        _ => None,
    });
    found.collect()
}

fn end(events: &[Event]) -> (Ending, &str) {
    match events.last() {
        Some(Event::Ended { ending, words, .. }) => (*ending, words),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_kept_source_tells_who_comes_and_goes_until_it_is_stopped() {
    let app = App::new();
    let phones = Phones::new();
    let id = app.core.search_saved(&phones.keep(&app), true).unwrap();
    let mut asker = phones.asked();
    say(&mut asker, PHONE);
    let events = heard(&app, id, |event| matches!(event, Event::Looked { .. }));
    let machines = found(&events);
    assert_eq!(machines.len(), 1);
    assert_eq!(machines[0].id, "R5CT");
    let opens: Vec<_> = machines[0].ways.iter().map(|way| &way.open).collect();
    assert!(opens.iter().all(|open| open.is_some()), "{machines:?}");
    let screen = opens[0].as_ref().unwrap();
    assert_eq!(screen.address, "adb://R5CT");
    assert_eq!(screen.surface, Surface::Desktop { display: None });

    say(&mut asker, "");
    heard(
        &app,
        id,
        |event| matches!(event, Event::Gone { id, .. } if id == "R5CT"),
    );

    app.core.stop_search(id);
    let events = heard(&app, id, |event| matches!(event, Event::Ended { .. }));
    assert_eq!(end(&events), (Ending::Closed, ""));
}

#[test]
fn a_search_that_cannot_go_on_says_why() {
    let app = App::new();
    let phones = Phones::new();
    let id = app.core.search_saved(&phones.keep(&app), true).unwrap();
    let mut asker = phones.asked();
    say(&mut asker, PHONE);
    drop(asker);
    let events = heard(&app, id, |event| matches!(event, Event::Ended { .. }));
    assert_eq!(found(&events).len(), 1);
    let (ending, words) = end(&events);
    assert_eq!(ending, Ending::Failed);
    assert!(words.contains("adb"), "{words}");
}

#[test]
fn what_cannot_look_is_refused_at_once() {
    let app = App::new();
    for (provider, options) in [("idrac", ""), ("adb-phones", "nonsense")] {
        assert!(matches!(
            app.core.search("ssh", false),
            Err(Error::BadRequest(_))
        ));
        let mut source = Source::default();
        source.id = provider.to_owned();
        source.name = provider.to_owned();
        source.provider = provider.to_owned();
        if !options.is_empty() {
            source.options.insert(options.to_owned(), true.into());
        }
        let collection = app.core.collection().unwrap();
        collection.save(&Record::Source(source), None).unwrap();
        let Err(Error::BadRequest(words)) = app.core.search_saved(provider, false) else {
            panic!("{provider} looks");
        };
        assert!(
            words.contains(if options.is_empty() {
                provider
            } else {
                options
            }),
            "{words}"
        );
    }
    assert!(app.core.search_saved("none", false).is_err());
}
