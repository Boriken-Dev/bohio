//! A terminal through pipes, and the questions on the way to it, against machines in the test's own process.

mod support;

use std::io::{self, Read};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};

use bohio_app_cli::{Ask, Cli, Input, World};
use bohio_app_collection::Record;
use clap::Parser;
use guatiao::{Map, Value};

use support::node::TestNode;
use support::ssh::{FakeSsh, PASSWORD};
use support::*;

/// The keys a test types, a piece at a time.
struct Keys {
    typed: mpsc::Receiver<Vec<u8>>,
}

impl Read for Keys {
    fn read(&mut self, data: &mut [u8]) -> io::Result<usize> {
        let Ok(piece) = self.typed.recv() else {
            return Ok(0);
        };
        data[..piece.len()].copy_from_slice(&piece);
        Ok(piece.len())
    }
}

/// A `connect` that goes on while the test types and reads.
struct Running {
    out: Shared,
    err: Shared,
    keys: mpsc::Sender<Vec<u8>>,
    stop: Arc<AtomicBool>,
    thread: JoinHandle<(u8, Person)>,
}

impl Running {
    fn start(home: &Home, args: &[&str], mut person: Person) -> Self {
        let cli = Cli::try_parse_from([&["bohio-app-cli"], args].concat()).expect("it parses");
        let (keys, typed) = mpsc::channel();
        let (out, err) = (Shared::default(), Shared::default());
        let stop = Arc::new(AtomicBool::new(false));
        let places = home.places();
        let thread = thread::spawn({
            let (mut out, mut err) = (out.clone(), err.clone());
            let stop = Arc::clone(&stop);
            move || {
                let mut app = NoApp::default();
                let world = World {
                    out: &mut out,
                    err: &mut err,
                    ask: Some(&mut person as &mut dyn Ask),
                    app: &mut app,
                    input: Input::Pipe(Box::new(Keys { typed })),
                    stop,
                };
                (bohio_app_cli::run(&cli, &places, world), person)
            }
        });
        Self {
            out,
            err,
            keys,
            stop,
            thread,
        }
    }

    fn types(&self, text: &str) {
        self.keys.send(text.as_bytes().to_vec()).expect("it reads");
    }

    fn status(self) -> (u8, Person) {
        until(&format!("it goes on: {}", self.err.text()), || {
            self.thread.is_finished()
        });
        self.thread.join().expect("the run")
    }
}

#[test]
fn a_machine_without_bohio_is_trusted_and_signed_in_to_and_its_status_is_the_exit_status() {
    let server = FakeSsh::start();
    let home = Home::new();
    home.keep(Record::Connection(ssh_connection(
        &home, "box", "The box", &server,
    )));
    let person = Person::answering(["yes", PASSWORD]);
    let running = Running::start(&home, &["connect", "--terminal", "The box"], person);
    running.out.until("xterm");
    running.types("there");
    running.out.until("said there");
    running.types(support::ssh::LEAVE);
    let (out, err) = (running.out.clone(), running.err.clone());
    let (status, person) = running.status();
    assert_eq!(status, 3, "{}", err.text());
    assert_eq!(*server.tried.lock().unwrap(), [PASSWORD]);
    assert!(
        person.heard.contains(&server.fingerprint),
        "{}",
        person.heard
    );
    assert!(person.heard.contains("127.0.0.1"), "{}", person.heard);
    assert_eq!(person.hidden.len(), 1, "{}", person.heard);
    for said in [out.text(), err.text(), person.heard] {
        assert!(!said.contains(PASSWORD), "{said}");
    }

    // The yes was kept, so only the password is asked the next time, and the connection is found by its id.
    let person = Person::answering([PASSWORD]);
    let running = Running::start(&home, &["connect", "--terminal", "--id", "box"], person);
    running.out.until("xterm");
    running.types(support::ssh::LEAVE);
    let (status, person) = running.status();
    assert_eq!(status, 3);
    assert!(
        !person.heard.contains(&server.fingerprint),
        "{}",
        person.heard
    );
}

#[test]
fn a_no_and_a_person_who_gives_up_and_nobody_to_ask_open_nothing() {
    let server = FakeSsh::start();
    let home = Home::new();
    home.keep(Record::Connection(ssh_connection(
        &home, "box", "The box", &server,
    )));
    let args = ["connect", "--terminal", "The box"];

    let mut no = Person::answering(["no"]);
    let said = run(&home, &args, Some(&mut no), typed(""));
    assert_eq!(said.status, 1, "{said:?}");
    assert!(said.err.contains("not trusted"), "{said:?}");

    let mut gave_up = Person::default();
    let said = run(&home, &args, Some(&mut gave_up), typed(""));
    assert_eq!(said.status, 130, "{said:?}");

    let said = run(&home, &args, None, typed(""));
    assert_eq!(said.status, 1, "{said:?}");
    assert!(said.err.contains("no terminal to ask at"), "{said:?}");
    assert!(said.err.contains(&server.fingerprint), "{said:?}");

    assert!(server.tried.lock().unwrap().is_empty(), "nothing was tried");
    assert_eq!(home.collection().all_trusted().expect("read"), []);
}

#[test]
fn a_signal_ends_a_session() {
    let server = FakeSsh::start();
    let home = Home::new();
    home.keep(Record::Connection(ssh_connection(
        &home, "box", "The box", &server,
    )));
    let person = Person::answering(["once", PASSWORD]);
    let running = Running::start(&home, &["connect", "--terminal", "The box"], person);
    running.out.until("xterm");
    running.stop.store(true, Ordering::SeqCst);
    assert_eq!(running.status().0, 130);
    // Trusted this once, so it is not remembered.
    assert_eq!(home.collection().all_trusted().expect("read"), []);
}

#[test]
fn an_address_of_a_node_opens_its_shell() {
    let node = TestNode::start();
    let home = Home::new();
    node.admit(&home);
    let person = Person::answering(["yes"]);
    let running = Running::start(&home, &["connect", "--terminal", &node.address], person);
    let line = if cfg!(windows) {
        "set /a 40000+2345\r"
    } else {
        "echo $((40000+2345))\r"
    };
    running.types(line);
    running.out.until("42345");
    running.types("exit 3\r");
    let err = running.err.clone();
    let (status, person) = running.status();
    assert_eq!(status, 3, "{}", err.text());
    assert!(person.heard.contains(&node.id), "{}", person.heard);
}

#[test]
fn a_machine_that_is_not_there_is_said_to_be_no_kept_name_either() {
    // A port nothing listens on.
    let free = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
    let address = free.local_addr().expect("bound").to_string();
    drop(free);
    let home = Home::new();
    let mut person = Person::default();
    let said = run(
        &home,
        &["connect", "--terminal", &address],
        Some(&mut person),
        typed(""),
    );
    assert_eq!(said.status, 1, "{said:?}");
    assert!(said.err.contains("no connection is named"), "{said:?}");
}

#[test]
fn what_shows_a_screen_is_the_apps_and_a_kept_one_is_told_by_its_id() {
    let home = Home::new();
    let mut screen = connection("c-screen", "screen", "vnc", None);
    screen.address = Some("10.0.0.9".to_owned());
    screen
        .secrets
        .insert("password".to_owned(), "secret:home/screen#pw".to_owned());
    home.keep(Record::Connection(screen));
    let mut windows = connection("c-win", "windows", "nt", None);
    windows.address = Some("win.example".to_owned());
    windows.username = Some("ana".to_owned());
    windows
        .options
        .insert("show".to_owned(), terminal_surface());
    home.keep(Record::Connection(windows));

    let told = |args: &[&str]| {
        let said = run(&home, args, None, typed(""));
        assert_eq!(said.status, 0, "{args:?}: {said:?}");
        assert_eq!(said.started.len(), 1, "{args:?}: {said:?}");
        said.started[0].clone()
    };
    assert_eq!(told(&["connect", "screen"]), ["--id", "c-screen"]);
    assert_eq!(
        told(&["connect", "--gui", "--id", "c-win"]),
        ["--id", "c-win"]
    );
    let vnc = "vnc://10.0.0.9";
    assert_eq!(told(&["connect", vnc]), ["--screen", vnc]);
    let nt = "nt://ana@win.example";
    assert_eq!(told(&["connect", nt]), ["--screen", nt]);
    let ssh = "ssh://ana@box.example";
    assert_eq!(told(&["connect", "--gui", ssh]), [ssh]);
    let config = home.file("bohio-app.cfg");
    let mut places = home.places();
    places.config = Some(config.clone());
    std::fs::write(&config, "").expect("written");
    let cli = Cli::try_parse_from(["bohio-app-cli", "connect", vnc]).expect("it parses");
    let (mut out, mut err, mut app) = (Vec::new(), Vec::new(), NoApp::default());
    let world = World {
        out: &mut out,
        err: &mut err,
        ask: None,
        app: &mut app,
        input: typed(""),
        stop: Arc::default(),
    };
    assert_eq!(bohio_app_cli::run(&cli, &places, world), 0);
    let config = config.to_str().expect("a path");
    assert_eq!(app.0, [["--config", config, "--screen", vnc]]);

    for (args, status) in [
        (&["connect", "--terminal", "screen"][..], 1),
        (&["connect", "--terminal", vnc], 1),
        (&["connect", "vnc://ana:hunter2@10.0.0.9"], 2),
        (&["connect", "vnc://10.0.0.9:99999?password=hunter2"], 2),
        // A connection that is set to a terminal stays in this console.
        (&["connect", "--id", "c-win"], 2),
    ] {
        let said = run(&home, args, None, typed(""));
        assert_eq!(said.status, status, "{args:?}: {said:?}");
        assert!(said.started.is_empty(), "{args:?}: {said:?}");
        assert!(!said.err.contains("hunter2"), "{said:?}");
    }
}

/// How a connection says that it opens a terminal.
fn terminal_surface() -> Value {
    let mut surface = Map::new();
    surface.set("surface", Value::from("terminal"));
    surface.into()
}
