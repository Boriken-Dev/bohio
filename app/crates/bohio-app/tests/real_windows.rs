//! A real Windows machine, opened by the core as the app does:
//!
//! ```text
//! BOHIO_NT_ADDRESS=host BOHIO_NT_USER=name BOHIO_NT_PASSWORD=... [BOHIO_NT_DOMAIN=...] \
//!     cargo test -p bohio-app --test real_windows -- --ignored
//! ```
//!
//! Its certificate is trusted whatever it is, for this test alone.

mod common;

use std::time::{Duration, Instant};

use bohio_app::model::{Open, Reply, Surface};
use guatiao::Value;

use common::*;

const LONG: Duration = Duration::from_secs(60);

fn variable(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("set {name} to run this test"))
}

fn begin(app: &App, surface: Surface) -> Opened<'_> {
    let mut open = Open::new(format!("nt://{}", variable("BOHIO_NT_ADDRESS")), surface);
    open.username = Some(variable("BOHIO_NT_USER"));
    if let Ok(domain) = std::env::var("BOHIO_NT_DOMAIN") {
        open.settings
            .insert("domain".to_owned(), Value::from(domain.as_str()));
    }
    app.begin(open)
}

/// Answers what it asks, of which `answered` were before, until `enough`.
fn attend(
    opened: &mut Opened<'_>,
    mut answered: usize,
    what: &str,
    enough: impl Fn(&Heard) -> bool,
) {
    let until = Instant::now() + LONG;
    while !enough(&opened.heard) {
        assert_eq!(opened.heard.ended, None, "{what}");
        assert!(Instant::now() < until, "{what}: never");
        opened.listen(Duration::from_millis(100));
        if let Some((number, question)) = opened.heard.asked.get(answered).cloned() {
            answered += 1;
            let reply = match question.identity {
                Some(shown) => Reply::trusting(&shown.fingerprint, false),
                None => {
                    let password = Value::from(variable("BOHIO_NT_PASSWORD").as_str());
                    Reply::filled([("password".to_owned(), password)])
                }
            };
            opened.session.answer(number, reply).expect("it waits");
        }
    }
}

#[test]
#[ignore = "needs a real Windows machine: see the file's head"]
fn it_gives_a_prompt_and_its_desktop() {
    let app = App::new();
    let mut prompt = begin(&app, shell(None, None));
    attend(&mut prompt, 0, "its prompt", |heard| {
        heard.output.contains("PS ")
    });
    // Only the machine can have put the two halves together.
    prompt.session.write(b"'bo' + 'hio'\r").expect("typed");
    attend(&mut prompt, 1, "its answer", |heard| {
        heard.output.contains("\nbohio")
    });
    assert_eq!(prompt.heard.asked.len(), 1, "the password, once");
    prompt.session.end();
    prompt.ended();

    let mut screen = begin(&app, desktop(None));
    attend(&mut screen, 0, "its desktop", |heard| {
        !heard.changed.is_empty()
    });
    assert_eq!(screen.heard.asked.len(), 2, "the machine and the password");
    screen.session.end();
    screen.ended();
}
