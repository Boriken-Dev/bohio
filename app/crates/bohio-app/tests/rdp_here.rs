//! The desktop of Windows, reached with RDP by the core itself.

mod common;
#[allow(dead_code)]
mod machine;

use std::time::{Duration, Instant};

use bohio_app::model::{Ending, Open, Reply};
use guatiao::{Map, Value};

use common::*;
use machine::{GROUND, Machine, PASSWORD, USER};

#[test]
fn a_desktop_is_trusted_signed_in_to_shown_and_known_the_next_time() {
    let machine = Machine::new();
    let app = App::new();
    let request = || {
        let mut open = Open::new(
            format!("rdp://{USER}@127.0.0.1:{}", machine.port),
            desktop(None),
        );
        for (side, pixels) in [("width", 640_i64), ("height", 480)] {
            open.settings.insert(side.to_owned(), Value::from(pixels));
        }
        open
    };
    let password = |opened: &Opened<'_>, at: usize| {
        let (number, question) = opened.heard.asked[at].clone();
        assert_eq!(question.kind, "password");
        let reply = Reply::filled([("password".to_owned(), Value::from(PASSWORD))]);
        opened.session.answer(number, reply).expect("it waits");
    };

    let mut opened = app.begin(request());
    opened.until("it asks", |heard| !heard.asked.is_empty());
    let (number, question) = opened.heard.asked[0].clone();
    let shown = question
        .identity
        .expect("it asks whether it is the machine");
    assert_eq!(shown.fingerprint, machine.fingerprint);
    opened
        .session
        .answer(number, Reply::trusting(&shown.fingerprint, true))
        .expect("it waits");
    opened.until("it asks for the password", |heard| heard.asked.len() == 2);
    password(&opened, 1);
    opened.until("it shows", |heard| {
        !heard.changed.is_empty() || heard.ended.is_some()
    });
    assert_eq!(opened.heard.ended, None);
    assert_eq!(opened.heard.size, (640, 480));
    let until = Instant::now() + machine::WAIT;
    while opened.picture(640, 480) != GROUND.repeat(640 * 480) {
        assert!(Instant::now() < until, "the picture never came");
        opened.listen(Duration::from_millis(50));
    }
    opened.session.end();
    assert_eq!(opened.ended().0, Ending::Closed);

    let mut again = app.begin(request());
    again.until("it asks for the password alone", |heard| {
        !heard.asked.is_empty()
    });
    password(&again, 0);
    again.until("it shows", |heard| !heard.changed.is_empty());
}

/// Of a Windows machine as a whole, the desktop is the same one, with its settings in a table of their own.
#[test]
fn a_windows_machine_shows_its_desktop_once_trusted_and_signed_in_to() {
    let machine = Machine::new();
    let app = App::new();
    let mut open = Open::new(format!("nt://{USER}@127.0.0.1"), desktop(None));
    let mut rdp = Map::new();
    rdp.set("port", i64::from(machine.port));
    rdp.set("width", 640_i64);
    rdp.set("height", 480_i64);
    open.settings.insert("rdp".to_owned(), Value::from(rdp));
    let mut opened = app.begin(open);
    opened.until("it asks", |heard| !heard.asked.is_empty());
    let (number, question) = opened.heard.asked[0].clone();
    let shown = question
        .identity
        .expect("it asks whether it is the machine");
    assert_eq!(shown.fingerprint, machine.fingerprint);
    opened
        .session
        .answer(number, Reply::trusting(&shown.fingerprint, false))
        .expect("it waits");
    opened.until("it asks for the password", |heard| heard.asked.len() == 2);
    let (number, question) = opened.heard.asked[1].clone();
    assert_eq!(question.kind, "password");
    let reply = Reply::filled([("password".to_owned(), Value::from(PASSWORD))]);
    opened.session.answer(number, reply).expect("it waits");
    opened.until("it shows", |heard| {
        !heard.changed.is_empty() || heard.ended.is_some()
    });
    assert_eq!(opened.heard.ended, None);
    assert_eq!(opened.heard.size, (640, 480));
}
