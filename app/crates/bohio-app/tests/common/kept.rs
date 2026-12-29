//! What an app keeps and shares, and a person who sits at it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use bohio_app::model::{Event, Reply, Serving};
use bohio_app_collection::{Connection, Record};
use guatiao::Value;

use super::ssh::{FakeSsh, USER};
use super::{App, WAIT};

pub fn serve(app: &App) -> bohio_app::model::Served {
    app.core
        .serve(&Serving::at(["tcp://127.0.0.1:0"]))
        .expect("it serves")
}

pub fn keep(app: &App, record: Record) {
    let collection = app.core.collection().expect("a collection");
    collection.save(&record, None).expect("it is kept");
}

pub fn connection(id: &str, scheme: &str, address: &str) -> Connection {
    let (host, port) = address.rsplit_once(':').expect("a port");
    let mut row = Connection::default();
    row.id = id.to_owned();
    row.name = format!("The {id}");
    row.scheme = scheme.to_owned();
    row.address = Some(host.to_owned());
    row.port = Some(port.parse().expect("a number"));
    row
}

pub fn ssh(id: &str, server: &FakeSsh) -> Connection {
    let mut row = connection(id, "ssh", &server.address.to_string());
    row.username = Some(USER.to_owned());
    row.options.insert("agent".to_owned(), Value::from(false));
    row
}

/// Does `work` while the person at `app` trusts every machine and types `password`, or says no to everything. Also what they
/// were told meanwhile.
pub fn attended<T>(app: &App, password: Option<&str>, work: impl FnOnce() -> T) -> (T, Vec<Event>) {
    let done = AtomicBool::new(false);
    thread::scope(|scope| {
        let person = scope.spawn(|| {
            let mut told = Vec::new();
            while !done.load(Ordering::SeqCst) {
                for event in app.core.events(Duration::from_millis(20)) {
                    if let Event::Asked {
                        session,
                        number,
                        question,
                        ..
                    } = &event
                    {
                        let reply = match (password, &question.identity) {
                            (None, _) => Reply::declined(),
                            (_, Some(shown)) => Reply::trusting(&shown.fingerprint, true),
                            (Some(password), None) => {
                                Reply::filled([("password".to_owned(), Value::from(password))])
                            }
                        };
                        let session = app.core.session(*session).expect("whom it asks for");
                        session.answer(*number, reply).expect("it waits");
                    }
                    told.push(event);
                }
            }
            told
        });
        // A test that fails must not leave the person waiting.
        let over = Over(&done);
        let made = work();
        drop(over);
        (made, person.join().expect("the person"))
    })
}

struct Over<'a>(&'a AtomicBool);

impl Drop for Over<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

pub fn questions(told: &[Event]) -> usize {
    let asked = |event: &&Event| matches!(event, Event::Asked { .. });
    told.iter().filter(asked).count()
}

pub fn until(or: &str, is_so: impl Fn() -> bool) {
    let from = Instant::now();
    while !is_so() {
        assert!(from.elapsed() < WAIT, "{or}");
        thread::sleep(Duration::from_millis(20));
    }
}
