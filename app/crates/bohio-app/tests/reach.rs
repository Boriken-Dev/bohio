//! Whether the machines of what is kept answer.

mod common;

use std::io::Read;
use std::net::TcpListener;
use std::time::{Duration, Instant};

use bohio_app::model::{Ending, Event, Reach};
use bohio_app_collection::{Connection, Record};

use common::*;

fn keep(app: &App, id: &str, scheme: &str, address: &str, port: Option<u16>) {
    let mut connection = Connection::default();
    connection.id = id.to_owned();
    connection.name = id.to_owned();
    connection.scheme = scheme.to_owned();
    connection.address = Some(address.to_owned());
    connection.port = port;
    let collection = app.core.collection().unwrap();
    collection
        .save(&Record::Connection(connection), None)
        .unwrap();
}

/// How each of `ids` is, by id, and how the check ended.
fn checked(app: &App, ids: &[&str]) -> (Vec<(String, Reach, String)>, Ending) {
    let ids = ids.iter().map(|id| (*id).to_owned()).collect();
    let number = app.core.check(ids).unwrap();
    let until = Instant::now() + WAIT;
    let mut checked = Vec::new();
    loop {
        assert!(Instant::now() < until, "{checked:?}");
        for event in app.core.events(Duration::from_millis(100)) {
            assert_eq!(event.session(), number);
            match event {
                Event::Checked {
                    id, reach, words, ..
                } => checked.push((id, reach, words)),
                Event::Ended { ending, .. } => {
                    checked.sort_by(|one, two| one.0.cmp(&two.0));
                    return (checked, ending);
                }
                other => panic!("{other:?}"),
            }
        }
    }
}

#[test]
fn a_machine_answers_refuses_or_cannot_be_looked_at() {
    let app = App::new();
    let there = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = there.local_addr().unwrap().port();
    let closed = TcpListener::bind("127.0.0.1:0").unwrap();
    let nobody = closed.local_addr().unwrap().port();
    drop(closed);
    keep(&app, "a", "ssh", "127.0.0.1", Some(port));
    keep(&app, "b", "bohio", "127.0.0.1", Some(port));
    keep(&app, "c", "ssh", "127.0.0.1", Some(nobody));
    keep(&app, "d", "ipmi", "127.0.0.1", None);
    keep(&app, "e", "telnet", "nobody.invalid", None);

    let (checked, ending) = checked(&app, &["a", "b", "c", "d", "e", "gone"]);
    assert_eq!(ending, Ending::Exited);
    let reach: Vec<_> = checked
        .iter()
        .map(|(id, reach, _)| (&**id, *reach))
        .collect();
    let expected = [
        ("a", Reach::Answers),
        ("b", Reach::Answers),
        ("c", Reach::Refused),
        ("d", Reach::Unchecked),
        ("e", Reach::NotFound),
        ("gone", Reach::Unchecked),
    ];
    assert_eq!(reach, expected);
    for (_, reach, words) in &checked {
        assert_eq!(words.is_empty(), *reach == Reach::Answers);
    }

    // One connection for the two that lead there, with nothing sent on it.
    let (mut connection, _) = there.accept().unwrap();
    assert_eq!(connection.read(&mut [0; 16]).unwrap(), 0);
    there.set_nonblocking(true).unwrap();
    assert!(there.accept().is_err());
    // It is no opening.
    let collection = app.core.collection().unwrap();
    assert!(collection.history().unwrap().is_empty());
}

#[test]
fn a_check_that_is_stopped_tells_no_more() {
    let app = App::new();
    let closed = TcpListener::bind("127.0.0.1:0").unwrap();
    let nobody = closed.local_addr().unwrap().port();
    drop(closed);
    let ids: Vec<_> = (0..40).map(|each| format!("c{each}")).collect();
    for (each, id) in (1..).zip(&ids) {
        keep(&app, id, "ssh", &format!("127.0.0.{each}"), Some(nobody));
    }
    let number = app.core.check(ids).unwrap();
    app.core.stop_search(number);
    let until = Instant::now() + WAIT;
    let mut heard = Vec::new();
    while !matches!(heard.last(), Some(Event::Ended { .. })) {
        assert!(Instant::now() < until, "{heard:?}");
        heard.extend(app.core.events(Duration::from_millis(100)));
    }
    assert!(heard.len() < 41, "{heard:?}");
    let ended = heard.last().unwrap();
    assert!(
        matches!(
            ended,
            Event::Ended {
                ending: Ending::Closed,
                ..
            }
        ),
        "{ended:?}"
    );
}
