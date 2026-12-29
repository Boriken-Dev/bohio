//! The desktop of Windows, reached with RDP by the core itself.

mod common;
#[allow(dead_code)]
mod machine;

use std::time::{Duration, Instant};

use batey_core::model::{Ending, Open, Reply};
use guatiao::Value;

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
