//! The screen of a machine without Bohío, reached with VNC by the core itself.

mod common;

use std::io::Write;
use std::net::Shutdown;
use std::time::Duration;

use bohio_app::Error;
use bohio_app::model::{Area, Clip, Ending, Open, Reply};
use bohio_app_collection::Trusted;
use guatiao::{Timestamp, Value};

use common::vnc::{COLOUR, Done, FakeVnc, HEIGHT, WIDTH};
use common::*;

const WHOLE: Area = Area {
    x: 0,
    y: 0,
    width: WIDTH as u32,
    height: HEIGHT as u32,
};

fn request(server: &FakeVnc) -> Open {
    Open::new(format!("vnc://{}", server.address), desktop(None))
}

/// Opens it with the password it asks for.
fn opened<'a>(app: &'a App, request: Open) -> Opened<'a> {
    let mut opened = app.begin(request);
    opened.until("it asks", |heard| !heard.asked.is_empty());
    let (number, question) = opened.heard.asked[0].clone();
    assert_eq!(question.kind, "password");
    let reply = Reply::filled([("password".to_owned(), Value::from("x"))]);
    opened.session.answer(number, reply).expect("it waits");
    opened.until("it shows", |heard| {
        !heard.changed.is_empty() || heard.ended.is_some()
    });
    assert_eq!(opened.heard.ended, None);
    opened
}

fn next(server: &FakeVnc) -> Done {
    server
        .done
        .recv_timeout(Duration::from_secs(10))
        .expect("it arrives")
}

#[test]
fn a_screen_is_shown_and_what_is_done_arrives_and_is_let_go() {
    let server = FakeVnc::start();
    let app = App::new();
    let mut opened = opened(&app, request(&server));
    assert!(opened.heard.controls && opened.heard.clipboard);
    assert_eq!(opened.heard.node, None);
    assert_eq!(opened.heard.size, (WHOLE.width, WHOLE.height));
    assert_eq!(opened.heard.changed, [WHOLE]);
    opened.until("it says it is not encrypted", |heard| {
        heard
            .notices
            .iter()
            .any(|words| words.contains("encrypted"))
    });
    let [blue, green, red] = COLOUR;
    assert_eq!(
        opened.picture(WHOLE.width, WHOLE.height),
        [blue, green, red, 255].repeat((WHOLE.width * WHOLE.height) as usize)
    );
    let outside = Area { x: 1, ..WHOLE };
    let read = opened.session.read_picture(outside, 24, &mut [0; 1024]);
    assert!(matches!(read, Err(Error::BadRequest(_))), "{read:?}");

    let session = std::sync::Arc::clone(&opened.session);
    session.pointer(2, 99, 0b100).expect("taken");
    assert_eq!(next(&server), Done::Pointer(0, 2, HEIGHT - 1));
    assert_eq!(next(&server), Done::Pointer(4, 2, HEIGHT - 1));
    // A dead accent: no node has a name for it.
    session.key(0xfe51, 9, true).expect("taken");
    assert_eq!(next(&server), Done::Key(0xfe51, true));
    session
        .set_clipboard(Clip::of_text("a\u{f1}o"))
        .expect("taken");
    assert_eq!(next(&server), Done::Text(b"a\xf1o".to_vec()));
    session
        .set_clipboard(Clip::of_text("\u{4e00}"))
        .expect("taken");
    opened.until("it says what the clipboard does not take", |heard| {
        heard.notices.iter().any(|words| words.contains("letters"))
    });

    let mut there = server.open.recv().expect("it is open");
    there
        .write_all(b"\x03\0\0\0\0\0\0\x05there")
        .expect("it is there");
    opened.until("it says that its clipboard changed", |heard| {
        heard.clipboard_changes == 1
    });
    session.ask_clipboard().expect("taken");
    opened.until("the text comes", |heard| {
        heard.copied == [Clip::of_text("there")]
    });

    opened.session.end();
    assert_eq!(next(&server), Done::Key(0xfe51, false));
    assert_eq!(next(&server), Done::Pointer(0, 2, HEIGHT - 1));
    assert_eq!(opened.ended(), (Ending::Closed, String::new()));
}

#[test]
fn a_machine_trusted_by_its_key_gets_no_password_when_it_shows_none() {
    let server = FakeVnc::start();
    let app = App::new();
    let machine = format!("vnc://{}", server.address);
    let kept = app.core.collection().expect("there is one");
    let key = format!("sha256:{}", "ab".repeat(32));
    let since = Timestamp::from_unix(0, 0).expect("a time");
    kept.trust(&Trusted::new(machine.clone(), "x509", key, since))
        .expect("it is kept");
    let mut refused = app.begin(request(&server));
    let (ending, words) = refused.ended();
    assert_eq!(ending, Ending::NotTrusted, "{words}");
    assert!(words.contains(&machine) && words.contains("showed none"));
    assert!(refused.heard.asked.is_empty(), "no password is asked for");

    kept.forget(&machine).expect("it was trusted");
    opened(&app, request(&server));
}

#[test]
fn its_name_its_locks_its_bell_and_its_pointer_are_told() {
    let server = FakeVnc::start();
    let app = App::new();
    let mut opened = opened(&app, request(&server));
    let mut there = server.open.recv().expect("it is open");
    // An update of the name, the locks (Caps) and a pointer of 2 by 1 that points with its second pixel, which is not there;
    // then the bell.
    let mut said = vec![0, 0, 0, 3];
    said.extend(b"\0\0\0\0\0\0\0\0\xff\xff\xfe\xcd\0\0\0\x05other");
    said.extend(b"\0\0\0\0\0\0\0\0\xff\xff\xfe\xfb\x04");
    said.extend(b"\0\x01\0\0\0\x02\0\x01\xff\xff\xff\x11");
    said.extend([10, 20, 30, 0, 40, 50, 60, 0, 0b1000_0000, 2]);
    there.write_all(&said).expect("it is there");
    opened.until("it rings", |heard| heard.bells == 1);
    let heard = &opened.heard;
    assert_eq!(heard.name.as_deref(), Some("other"));
    assert!(heard.locks.is_some_and(|locks| locks.caps && !locks.num));
    let (size, hot, rgba) = heard.pointer.clone().expect("told");
    assert_eq!((size, hot), ((2, 1), (1, 0)));
    assert_eq!((&rgba[..4], rgba[7]), (&[30, 20, 10, 255][..], 0));
}

#[test]
fn its_sound_is_played_while_it_is_wanted() {
    let server = FakeVnc::start();
    let app = App::new();
    let mut opened = opened(&app, request(&server));
    let mut there = server.open.recv().expect("it is open");
    assert!(!opened.heard.sound);
    opened.session.play_sound(true).expect("taken");
    opened.until("it says that there is none", |heard| {
        heard.notices.iter().any(|words| words.contains("no sound"))
    });

    let has = b"\0\0\0\x01\0\0\0\0\0\0\0\0\xff\xff\xfe\xfd";
    there.write_all(has).expect("it is there");
    opened.until("it says that it has some", |heard| heard.sound);
    // It begins by itself, and is stopped as long as nobody wants it.
    assert_eq!(
        [next(&server), next(&server)],
        [Done::Sound(0), Done::Sound(1)]
    );
    assert!(opened.heard.playing.is_empty());

    opened.session.play_sound(true).expect("taken");
    assert_eq!(next(&server), Done::Sound(0));
    there
        .write_all(&[255, 1, 0, 2, 0, 0, 0, 4, 1, 2, 3, 4])
        .expect("it is there");
    opened.until("it plays", |heard| heard.playing == [true]);
    let until = std::time::Instant::now() + Duration::from_secs(10);
    while *app.played.lock().expect("whole") != [1, 2, 3, 4] {
        assert!(std::time::Instant::now() < until, "nothing was played");
        std::thread::sleep(Duration::from_millis(5));
    }
    opened.session.play_sound(false).expect("taken");
    assert_eq!(next(&server), Done::Sound(1));
    opened.until("it is quiet", |heard| heard.playing == [true, false]);

    // Closing it stops it too.
    opened.session.play_sound(true).expect("taken");
    assert_eq!(next(&server), Done::Sound(0));
    opened.session.end();
    assert_eq!(opened.ended().0, Ending::Closed);
}

#[test]
fn its_screen_is_asked_to_have_another_size() {
    let server = FakeVnc::start();
    let app = App::new();
    let opened = opened(&app, request(&server));
    assert!(opened.heard.resizes);
    let none = opened.session.resize_screen(0, 9);
    assert!(matches!(none, Err(Error::BadRequest(_))), "{none:?}");
    opened.session.resize_screen(16, 9).expect("taken");
    assert_eq!(next(&server), Done::Size(16, 9));
}

#[test]
fn one_that_is_only_watched_is_sent_nothing_and_what_was_down_is_let_go() {
    let server = FakeVnc::start();
    let app = App::new();
    let mut open = request(&server);
    open.view_only = true;
    let kept = app.core.connection_of(&open).expect("it reads");
    assert_eq!(kept.options.get("view_only"), Some(&true.into()));
    let opened = opened(&app, open);
    let session = &opened.session;
    assert!(opened.heard.controls && opened.heard.view_only);
    let refused = [
        session.key(0x61, 9, true),
        session.pointer(1, 1, 1),
        session.set_clipboard(Clip::of_text("mine")),
        session.resize_screen(16, 9),
    ];
    assert_eq!(refused, [const { Err(Error::ViewOnly) }; 4]);

    session.watch(false).expect("it is there");
    session.key(0x61, 9, true).expect("taken");
    assert_eq!(next(&server), Done::Key(0x61, true));
    session.watch(true).expect("it is there");
    assert_eq!(next(&server), Done::Key(0x61, false));
    assert_eq!(session.key(0x61, 9, true), Err(Error::ViewOnly));
}

#[test]
fn a_machine_that_hangs_up_ends_it() {
    let server = FakeVnc::start();
    let app = App::new();
    let mut opened = opened(&app, request(&server));
    let there = server.open.recv().expect("it is open");
    there.shutdown(Shutdown::Both).expect("it is there");
    let (ending, words) = opened.ended();
    assert_eq!(ending, Ending::Lost, "{words}");
}

#[test]
fn only_a_screen_it_has_is_opened() {
    let server = FakeVnc::start();
    let app = App::new();
    let mut other = request(&server);
    other.surface = terminal();
    let refused = app.core.open(other).expect_err("it has no terminal");
    assert!(refused.to_string().contains("only the screen"), "{refused}");
    let ssh = Open::new("ssh://there", desktop(None));
    app.core.open(ssh).expect_err("it has no screen");
    let account = format!("vnc://ana@{}?shared=false", server.address);
    let mut opened = opened(&app, Open::new(account, desktop(Some("main"))));
    opened.session.end();
    opened.ended();
}

#[test]
fn a_kept_one_opens_its_screen() {
    let server = FakeVnc::start();
    let app = App::new();
    let kept = app.core.connection_of(&request(&server)).expect("it reads");
    assert_eq!(kept.scheme, "vnc");
    assert!(kept.options.is_empty(), "the usual is not kept: {kept:?}");
    let collection = app.core.collection().expect("there is one");
    collection
        .save(
            &bohio_app_collection::Record::Connection(kept.clone()),
            None,
        )
        .expect("it is kept");
    let id = app.core.open_saved(&kept.id).expect("it opens");
    let session = app.core.session(id).expect("it is there");
    let mut opened = Opened {
        app: &app,
        id,
        session,
        heard: Heard::default(),
    };
    opened.until("it asks", |heard| !heard.asked.is_empty());
}
