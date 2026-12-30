//! What a program that shows a session its own way asks first: what an address or a kept connection opens, and to open
//! one showing something else.

mod common;

use bohio_app::model::{Reply, Surface};
use bohio_app::{has_a_terminal, request_of, usual_surface};
use bohio_app_collection::{Record, Shelf};
use guatiao::Value;

use common::kept::{connection, keep, ssh};
use common::ssh::{FakeSsh, PASSWORD};
use common::*;

#[test]
fn an_address_shows_a_screen_only_where_machines_have_one() {
    for address in [
        "host",
        "host:7600",
        "tcp://host:1",
        "ssh://ana@host",
        "serial://COM3",
    ] {
        let shown = usual_surface(address);
        assert!(
            matches!(shown, Surface::Terminal { .. }),
            "{address}: {shown:?}"
        );
    }
    for address in ["vnc://host", "rdp://host", "nt://host"] {
        let shown = usual_surface(address);
        assert!(
            matches!(shown, Surface::Desktop { .. }),
            "{address}: {shown:?}"
        );
    }
}

#[test]
fn a_kept_windows_machine_opens_its_screen_unless_a_terminal_is_kept() {
    let mut row = connection("box", "nt", "win.lan:1");
    row.port = None;
    row.username = Some("ana".to_owned());
    let opens = |row: &bohio_app_collection::Connection| {
        let shelf: Shelf = [Record::Connection(row.clone())].into_iter().collect();
        request_of(&shelf.connection("box").expect("it is there")).expect("it opens")
    };
    let screen = opens(&row);
    assert_eq!(screen.address, "nt://win.lan");
    assert!(matches!(screen.surface, Surface::Desktop { .. }));
    let mut show = guatiao::Map::new();
    show.set("surface", "terminal");
    row.options.insert("show".to_owned(), Value::from(show));
    assert!(matches!(opens(&row).surface, Surface::Terminal { .. }));
    assert!(has_a_terminal("nt://ana@win.lan") && !has_a_terminal("rdp://win.lan"));
}

#[test]
fn what_a_kept_connection_opens_is_said_without_opening_it() {
    let shelf: Shelf = [Record::Connection(connection("box", "vnc", "host:5900"))]
        .into_iter()
        .collect();
    let resolved = shelf.connection("box").expect("it is there");
    let request = request_of(&resolved).expect("it opens");
    assert_eq!(request.address, "vnc://host:5900");
    assert!(matches!(request.surface, Surface::Desktop { .. }));

    let shelf: Shelf = [Record::Connection(connection("box", "gopher", "host:70"))]
        .into_iter()
        .collect();
    let resolved = shelf.connection("box").expect("it is there");
    assert!(request_of(&resolved).is_err());
}

#[test]
fn a_kept_connection_opens_at_the_size_that_is_asked_for() {
    let server = FakeSsh::start();
    let app = App::new();
    let mut row = ssh("box", &server);
    let nothing = |name: &str| {
        let path = app.settings.key_file.with_file_name(name);
        Value::from(path.to_str().expect("a path"))
    };
    // Nothing of whoever runs the test: no agent, no key and no known hosts of theirs.
    row.options
        .insert("known_hosts".to_owned(), nothing("known_hosts"));
    row.options.insert("identity".to_owned(), nothing("no_key"));
    keep(&app, Record::Connection(row));
    let surface = Surface::Terminal {
        shell: None,
        folder: None,
        term: None,
        columns: Some(101),
        rows: Some(33),
    };
    let id = app
        .core
        .open_saved_showing("box", surface)
        .expect("it begins");
    let mut opened = Opened {
        app: &app,
        id,
        session: app.core.session(id).expect("the session"),
        heard: Heard::default(),
    };
    opened.until("who it is", |heard| heard.asked.len() == 1);
    opened.trust(true);
    opened.until("its password", |heard| heard.asked.len() == 2);
    let number = opened.heard.asked[1].0;
    let typed = Reply::filled([("password".to_owned(), Value::from(PASSWORD))]);
    opened.session.answer(number, typed).expect("it waits");
    opened.until("its size", |heard| heard.output.contains("101x33"));
    opened.session.end();
    opened.ended();
    assert!(
        app.core
            .open_saved_showing("nothing", shell(None, None))
            .is_err()
    );
}
