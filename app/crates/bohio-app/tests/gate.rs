//! Other apps see and open what the person shares with them, over loopback: machines with and without Bohío.

mod common;
#[allow(dead_code)]
mod machine;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::{Duration, Instant};

use bohio::policy::Permission;
use bohio_app::Error;
use bohio_app::model::{Event, Serving};
use bohio_app_collection::{Folder, Guest, Host, Kind, Record, Share, Trusted};
use bohio_client::Error as Refused;
use bohio_client::connect::Connection as Link;
use bohio_client::control::Control;
use bohio_client::dial::Address;
use bohio_client::exec::Exec;
use bohio_client::fs::{self, Fs, PutOptions, Reader};
use bohio_client::gateway::{self, Reached};
use bohio_client::gui::Gui;
use bohio_client::link::Settings;
use bohio_client::shell::Shell;
use bohio_proto::ErrorCode;
use bohio_proto::exec::Request;
use bohio_proto::fs::{ReadRequest, WriteRequest};
use bohio_proto::gateway::Machine;
use bohio_proto::gui::{GuiRequest, Snapshot, Want};
use bohio_proto::shell::Request as Terminal;
use cabuya::auth::{Identity, Method, Proof, Trust};
use guatiao::{Map, Timestamp, Value};

use common::kept::*;
use common::sftp::FOLDER;
use common::ssh::{FakeSsh, PASSWORD, USER};
use common::vnc::{FakeVnc, HEIGHT, WIDTH};
use common::*;

/// Another app, with a key of its own.
struct Other {
    identity: Identity,
    endpoint: Address,
}

impl Other {
    /// One that knows where `app` serves, and is not let in.
    fn of(app: &App) -> Self {
        let served = app.core.served().unwrap_or_else(|| serve(app));
        assert_eq!(served.id, app.core.client_id().to_string());
        Self {
            identity: Identity::generate(Method::DEFAULT).expect("a key"),
            endpoint: Address::parse(&served.endpoints[0]).expect("an endpoint"),
        }
    }

    /// One that is let in, and nothing is shared with.
    fn let_in(app: &App) -> Self {
        let it = Self::of(app);
        app.core
            .collection()
            .unwrap()
            .let_in(&Guest::new(
                it.id(),
                "Other",
                Timestamp::from_unix(0, 0).unwrap(),
            ))
            .expect("it is let in");
        it
    }

    fn id(&self) -> String {
        self.identity.peer_id().to_string()
    }

    fn try_link(&self) -> Result<Arc<Link>, Refused> {
        let proof = Proof::builder(self.identity.clone())
            .responders(Trust::asked(|_, _, _| true))
            .build()
            .expect("a proof");
        let settings = Settings::default();
        let link = Link::connect(&self.endpoint, &settings.opening(), &proof, &settings)?;
        link.opener().capabilities(WAIT)?;
        Ok(Arc::new(link))
    }

    fn link(&self) -> Arc<Link> {
        self.try_link().expect("it is let in")
    }

    fn list(&self) -> Vec<Machine> {
        gateway::list(&*self.link(), Some(WAIT))
            .expect("a list")
            .machines
    }

    fn open(&self, id: &str) -> Result<Reached, Refused> {
        gateway::open(
            self.link(),
            id,
            None,
            &self.identity,
            &Settings::default(),
            Some(WAIT),
        )
    }
}

fn share(app: &App, with: &Other, record: Option<&str>, rights: &[&str]) -> Share {
    let share = Share::new(with.id(), record.map(str::to_owned), rights.iter().copied());
    app.core.share(&share).expect("it is shared");
    share
}

/// Waits until `link` is down.
fn ends(link: &Link) {
    until("the link stays", || !link.is_up());
}

fn code(refused: Result<Reached, Refused>) -> ErrorCode {
    match refused {
        Err(Refused::Remote(body)) => body.code,
        other => panic!("{other:?}"),
    }
}

fn ran(link: &Link, word: &str) -> Result<String, Refused> {
    let done =
        Exec::start(link, &Request::argv(["say".to_owned(), word.to_owned()]))?.wait(Some(WAIT))?;
    Ok(String::from_utf8_lossy(&done.stdout).into_owned())
}

#[test]
fn an_app_is_told_of_let_in_and_shown_only_what_is_shared_with_it() {
    let app = App::new();
    let mut folder = Folder::default();
    folder.id = "lab".to_owned();
    folder.name = "Lab".to_owned();
    keep(&app, Record::Folder(folder));
    for (id, parent) in [("in", Some("lab")), ("kept", Some("lab")), ("out", None)] {
        let mut row = connection(id, "ssh", "127.0.0.1:1");
        row.parent = parent.map(str::to_owned);
        keep(&app, Record::Connection(row));
    }

    let other = Other::of(&app);
    assert!(other.try_link().is_err(), "nobody let it in");
    let until = Instant::now() + WAIT;
    let knocked = loop {
        assert!(Instant::now() < until, "nobody was told");
        if let Some(event) = app.core.events(Duration::from_millis(50)).pop() {
            break event;
        }
    };
    assert!(
        matches!(&knocked, Event::Knocked { app, from: Some(_) } if *app == other.id()),
        "{knocked:?}"
    );

    let collection = app.core.collection().unwrap();
    let guest = Guest::new(other.id(), "Other", Timestamp::from_unix(0, 0).unwrap());
    collection.let_in(&guest).expect("it is let in");
    assert_eq!(other.list(), [], "being let in shares nothing");
    assert_eq!(code(other.open("in")), ErrorCode::NotFound);

    share(&app, &other, Some("lab"), &["operator"]);
    // Nearer than what the folder says.
    let mut denied = Share::new(other.id(), Some("kept".to_owned()), ["exec", "fs.write"]);
    denied.denied = true;
    app.core.share(&denied).expect("it is denied");
    let rows = other.list();
    let ids: Vec<_> = rows.iter().map(|row| row.id.as_str()).collect();
    assert_eq!(ids, ["in", "kept"]);
    assert_eq!(rows[0].name, "The in");
    assert_eq!(rows[0].group, ["Lab"]);
    assert_eq!((rows[0].kind.as_deref(), rows[0].made), (Some("ssh"), true));
    assert_eq!(
        rows[0].acts,
        ["info", "fs.read", "fs.write", "exec", "shell"]
    );
    assert_eq!(rows[1].acts, ["info", "fs.read", "shell"]);
    assert_eq!(code(other.open("out")), ErrorCode::NotFound);

    // Another app has nothing of it.
    assert_eq!(Other::let_in(&app).list(), []);

    let bad = Share::new(other.id(), None, ["fly"]);
    assert!(matches!(app.core.share(&bad), Err(Error::BadRequest(_))));
    collection.turn_away(&other.id()).expect("it was there");
    assert!(other.try_link().is_err(), "it is not let in any more");
    assert_eq!(collection.shared().unwrap().shares, []);
}

#[test]
fn a_machine_without_bohio_asks_the_person_here_once_and_serves_its_terminal_and_commands() {
    let server = FakeSsh::start();
    let app = App::new();
    keep(&app, Record::Connection(ssh("box", &server)));
    let other = Other::let_in(&app);
    share(&app, &other, Some("box"), &["operator"]);

    let ((), told) = attended(&app, Some(PASSWORD), || {
        let reached = other.open("box").expect("the machine opens");
        assert!(reached.made);
        let link = &reached.link;
        let info = Control::open(link)
            .and_then(|control| control.info(Some(WAIT)))
            .expect("info");
        let vouched = info.vouched.expect("who vouches for it");
        assert_eq!(vouched.by, app.core.client_id().to_string());
        assert!(ran(link, "hello").expect("it runs").contains("hello"));

        let terminal =
            Shell::start(link, &Terminal::console(None), Some(WAIT)).expect("a terminal");
        terminal.write(b"there").expect("typed");
        terminal
            .read_until(b"said there", Some(WAIT))
            .expect("its answer");

        // Another link to it finds the same node, and nobody is asked again.
        let again = other.open("box").expect("it opens again");
        assert_eq!(again.link.host(), link.host());
        assert!(ran(&again.link, "more").expect("it runs").contains("more"));
    });
    assert_eq!(questions(&told), 2, "its key and its password: {told:?}");
    assert_eq!(*server.tried.lock().unwrap(), [PASSWORD]);
    let visit = |event: &Event| match event {
        Event::Visited {
            app, connection, ..
        } => *app == other.id() && connection == "box",
        _ => false,
    };
    assert!(told.iter().any(visit), "{told:?}");
    // The person's yes was kept as it is for a session of their own.
    let known = app.core.collection().unwrap().all_trusted().unwrap();
    assert_eq!(known[0].fingerprint, server.fingerprint);
}

#[test]
fn files_are_copied_through_it_both_ways() {
    let server = FakeSsh::start();
    let there = format!("{FOLDER}/there.txt");
    let bytes = b"from there ".repeat(20_000);
    server
        .files
        .lock()
        .unwrap()
        .insert(there.clone(), bytes.clone());
    let app = App::new();
    keep(&app, Record::Connection(ssh("box", &server)));
    let other = Other::let_in(&app);
    let shared = share(&app, &other, None, &["machine.see", "fs.read"]);

    let ((), told) = attended(&app, Some(PASSWORD), || {
        let reached = other.open("box").expect("the machine opens");
        let read = Reader::start(&reached.link, &ReadRequest::whole(&there), Some(WAIT));
        let read = read.expect("it begins").read_to_end(Some(WAIT));
        assert!(read.expect("it is read") == bytes);

        let here = format!("{FOLDER}/here.txt");
        let request = WriteRequest::replace(&here);
        let put = |link: &Link| {
            let options = PutOptions::default();
            fs::put(link, &request, &mut &b"from here"[..], &options, Some(WAIT))
        };
        assert!(put(&reached.link).is_err(), "it may only read");
        app.core
            .collection()
            .unwrap()
            .unshare(&shared.id)
            .expect("it was shared");
        share(&app, &other, None, &["operator"]);
        let reached = other.open("box").expect("the machine opens again");
        put(&reached.link).expect("it is written");
        assert_eq!(server.files.lock().unwrap()[&here], b"from here");
        let names = Fs::connect(&reached.link).and_then(|files| files.list_all(FOLDER));
        let names: Vec<_> = names
            .expect("a list")
            .into_iter()
            .map(|entry| entry.name)
            .collect();
        assert_eq!(names, ["here.txt", "there.txt"]);
    });
    assert_eq!(questions(&told), 2, "{told:?}");
}

#[test]
fn what_is_not_allowed_is_refused_and_a_share_taken_back_ends_the_link() {
    let server = FakeSsh::start();
    let app = App::new();
    keep(&app, Record::Connection(ssh("box", &server)));
    let other = Other::let_in(&app);
    let shared = share(&app, &other, None, &["machine.see", "info", "shell"]);

    let (_, told) = attended(&app, Some(PASSWORD), || {
        let reached = other.open("box").expect("the machine opens");
        assert!(
            ran(&reached.link, "hello").is_err(),
            "it may only have a terminal"
        );
        assert_eq!(
            server.tried.lock().unwrap().len(),
            0,
            "nobody signed in for that"
        );
        let terminal =
            Shell::start(&reached.link, &Terminal::console(None), Some(WAIT)).expect("a terminal");

        let collection = app.core.collection().unwrap();
        collection.unshare(&shared.id).expect("it was shared");
        ends(&reached.link);
        until("its shell goes on", || {
            server.shells.1.load(Ordering::SeqCst) == 1
        });
        assert!(terminal.write(b"more").is_err() || terminal.next(Some(WAIT)).is_err());
        assert_eq!(code(other.open("box")), ErrorCode::NotFound);
    });
    let left = |event: &Event| matches!(event, Event::Visited { here: false, .. });
    assert!(told.iter().any(left), "{told:?}");
}

#[test]
fn a_person_who_says_no_is_left_alone_and_the_app_is_refused() {
    let server = FakeSsh::start();
    let app = App::new();
    keep(&app, Record::Connection(ssh("box", &server)));
    let other = Other::let_in(&app);
    share(&app, &other, None, &["operator"]);
    let ((), told) = attended(&app, None, || {
        for _ in 0..3 {
            let reached = other.open("box");
            let used = reached.and_then(|reached| ran(&reached.link, "hello"));
            let used = format!("{:?}", used.expect_err("nobody signs in"));
            // The person knows where it is, and the app is not told.
            for word in ["127.0.0.1", USER, "log in", "known_hosts"] {
                assert!(!used.contains(word), "{used}");
            }
        }
    });
    assert_eq!(questions(&told), 1, "{told:?}");
    assert!(server.tried.lock().unwrap().is_empty());

    // What opens a screen has no pause of its own that would hide this one.
    let machine = FakeVnc::start();
    keep(
        &app,
        Record::Connection(connection("wall", "vnc", &machine.address)),
    );
    let ((), told) = attended(&app, None, || {
        for _ in 0..3 {
            let reached = other.open("wall").expect("its node is there");
            let ask = GuiRequest::new([Want::View]);
            assert!(Gui::open_within(&reached.link, &ask, Some(WAIT)).is_err());
        }
    });
    assert_eq!(questions(&told), 1, "{told:?}");
}

#[test]
fn two_apps_on_one_machine_have_a_terminal_each() {
    let server = FakeSsh::start();
    let app = App::new();
    keep(&app, Record::Connection(ssh("box", &server)));
    let (one, two) = (Other::let_in(&app), Other::let_in(&app));
    share(&app, &one, None, &["operator"]);
    share(&app, &two, None, &["operator"]);
    let ((), told) = attended(&app, Some(PASSWORD), || {
        let first = one.open("box").expect("the machine opens");
        let second = two.open("box").expect("for the other too");
        assert_eq!(first.link.host(), second.link.host());
        let of = |link: &Link| {
            Shell::start(link, &Terminal::console(None), Some(WAIT)).expect("a terminal")
        };
        let (mine, theirs) = (of(&first.link), of(&second.link));
        mine.write(b"mine").expect("typed");
        theirs.write(b"theirs").expect("typed");
        mine.read_until(b"said mine", Some(WAIT)).expect("mine");
        let seen = theirs
            .read_until(b"said theirs", Some(WAIT))
            .expect("theirs");
        assert!(!String::from_utf8_lossy(&seen).contains("mine"));
        assert_eq!(server.shells.0.load(Ordering::SeqCst), 2);

        // The one that is turned away takes its shell with it, and no other.
        let collection = app.core.collection().unwrap();
        collection.turn_away(&one.id()).expect("it was let in");
        ends(&first.link);
        until("its shell goes on", || {
            server.shells.1.load(Ordering::SeqCst) == 1
        });
        theirs.write(b"still").expect("typed");
        theirs.read_until(b"said still", Some(WAIT)).expect("still");
    });
    assert_eq!(questions(&told), 2, "one connection serves both: {told:?}");
}

#[test]
fn a_look_at_a_machine_asks_nobody_and_does_not_open_it() {
    let server = FakeSsh::start();
    let app = App::new();
    keep(&app, Record::Connection(ssh("box", &server)));
    let other = Other::let_in(&app);
    share(&app, &other, None, &["operator"]);
    let ((), told) = attended(&app, Some(PASSWORD), || {
        let reached = other.open("box").expect("its node is there");
        let info = Control::open(&reached.link)
            .and_then(|control| control.info(Some(WAIT)))
            .expect("info");
        assert!(info.access.terminal[0].available, "{:?}", info.access);
        assert!(info.access.fs[0].available, "{:?}", info.access);
    });
    assert_eq!(questions(&told), 0, "{told:?}");
}

#[test]
fn what_is_nearer_goes_first_whichever_way_it_says() {
    let app = App::new();
    let folder = |id: &str, parent: Option<&str>| {
        let mut row = Folder::default();
        row.id = id.to_owned();
        row.name = id.to_owned();
        row.parent = parent.map(str::to_owned);
        Record::Folder(row)
    };
    let mut host = Host::default();
    host.id = "rack".to_owned();
    host.name = "rack".to_owned();
    host.parent = Some("inner".to_owned());
    keep(&app, folder("outer", None));
    keep(&app, folder("inner", Some("outer")));
    keep(&app, Record::Host(host));
    for (id, parent) in [("low", "rack"), ("one", "inner"), ("two", "outer")] {
        let mut row = connection(id, "ssh", "127.0.0.1:1");
        row.parent = Some(parent.to_owned());
        keep(&app, Record::Connection(row));
    }
    let other = Other::let_in(&app);
    let deny = |record: &str| {
        let mut denied = Share::new(other.id(), Some(record.to_owned()), ["operator"]);
        denied.denied = true;
        app.core.share(&denied).expect("it is denied");
    };
    let ids = || -> Vec<String> { other.list().into_iter().map(|row| row.id).collect() };
    share(&app, &other, Some("outer"), &["operator"]);
    assert_eq!(ids(), ["low", "one", "two"]);
    deny("inner");
    assert_eq!(ids(), ["two"]);
    share(&app, &other, Some("rack"), &["viewer"]);
    assert_eq!(
        ids(),
        ["low", "two"],
        "a host may be shared out of a folder that is not"
    );
    deny("low");
    assert_eq!(ids(), ["two"]);

    // What was kept from the app stays so when only the folder goes.
    let collection = app.core.collection().unwrap();
    collection
        .remove(Kind::Folder, "inner", false)
        .expect("it goes");
    assert_eq!(ids(), ["two"]);
}

#[test]
fn an_app_does_not_stay_on_what_a_record_led_to_before() {
    let (old, new) = (FakeSsh::start(), FakeSsh::start());
    let app = App::new();
    keep(&app, Record::Connection(ssh("box", &old)));
    let other = Other::let_in(&app);
    share(&app, &other, None, &["operator"]);
    let ((), told) = attended(&app, Some(PASSWORD), || {
        let before = other.open("box").expect("the machine opens").link;
        ran(&before, "hello").expect("it runs");
        let collection = app.core.collection().unwrap();
        let moved = Record::Connection(ssh("box", &new));
        let revision = collection.contents().unwrap().records[0].revision;
        collection.save(&moved, Some(revision)).expect("changed");
        assert!(ran(&before, "again").is_err(), "nothing more goes there");
        ends(&before);
        let now = other.open("box").expect("it opens again").link;
        ran(&now, "there").expect("it runs");
        assert_eq!(new.tried.lock().unwrap().len(), 1);

        // Forgetting its key ends what was opened with it.
        let known = collection.all_trusted().unwrap();
        for each in known {
            collection.forget(&each.machine).expect("forgotten");
        }
        ends(&now);
    });
    assert_eq!(questions(&told), 4, "both were asked about: {told:?}");
}

#[test]
fn another_key_is_told_to_the_person_and_no_password_goes_there() {
    let server = FakeSsh::start();
    let app = App::new();
    keep(&app, Record::Connection(ssh("box", &server)));
    let known = Trusted::new(
        format!("ssh://{}", server.address),
        "ssh-ed25519",
        format!("sha256:{}", "0".repeat(64)),
        Timestamp::from_unix(0, 0).unwrap(),
    );
    app.core.collection().unwrap().trust(&known).expect("kept");
    let other = Other::let_in(&app);
    share(&app, &other, None, &["operator"]);
    let ((), told) = attended(&app, Some(PASSWORD), || {
        for _ in 0..2 {
            let reached = other.open("box").expect("its node is there");
            let refused = ran(&reached.link, "hello").expect_err("it is another");
            assert!(!format!("{refused:?}").contains("key"), "{refused:?}");
        }
        thread::sleep(Duration::from_millis(100));
    });
    assert_eq!(questions(&told), 0, "{told:?}");
    assert!(server.tried.lock().unwrap().is_empty());
    let said: Vec<_> = told
        .iter()
        .filter_map(|event| match event {
            Event::Notice { words, .. } => Some(words),
            _ => None,
        })
        .collect();
    assert_eq!(said.len(), 1, "once: {told:?}");
    assert!(said[0].contains("another key"), "{said:?}");
}

#[test]
fn serving_ends_at_once_though_a_question_stands() {
    let server = FakeSsh::start();
    let app = App::new();
    keep(&app, Record::Connection(ssh("box", &server)));
    let other = Other::let_in(&app);
    share(&app, &other, None, &["operator"]);
    let reached = other.open("box").expect("its node is there");
    thread::scope(|scope| {
        let runs = scope.spawn(|| ran(&reached.link, "hello"));
        let from = Instant::now();
        let asked = |event: &Event| matches!(event, Event::Asked { .. });
        while !app.core.events(Duration::from_millis(20)).iter().any(asked) {
            assert!(from.elapsed() < WAIT, "nobody was asked");
        }
        let from = Instant::now();
        app.core.stop_serving();
        assert!(
            from.elapsed() < Duration::from_secs(3),
            "{:?}",
            from.elapsed()
        );
        assert!(runs.join().unwrap().is_err());
    });
}

#[test]
fn a_screen_is_seen_through_it_and_only_seen_by_a_viewer() {
    let machine = FakeVnc::start();
    let app = App::new();
    keep(
        &app,
        Record::Connection(connection("wall", "vnc", &machine.address)),
    );
    let other = Other::let_in(&app);
    share(&app, &other, None, &["viewer"]);
    assert_eq!(other.list()[0].acts, ["info", "gui.view", "gui.sound"]);

    let ((), told) = attended(&app, Some("any"), || {
        let reached = other.open("wall").expect("the machine opens");
        assert!(Gui::open(&reached.link, &GuiRequest::new([Want::View, Want::Input])).is_err());
        let gui = Gui::open_within(&reached.link, &GuiRequest::new([Want::View]), Some(WAIT))
            .expect("its screen");
        let shot = gui
            .snapshot(&Snapshot::default(), Some(WAIT))
            .expect("a picture");
        assert_eq!(
            (shot.header.width, shot.header.height),
            (u32::from(WIDTH), u32::from(HEIGHT))
        );
    });
    assert!(questions(&told) >= 1, "it has a password: {told:?}");
}

#[test]
fn a_windows_machine_is_one_machine_with_a_screen_a_terminal_and_files() {
    let machine = machine::Machine::new();
    let app = App::new();
    let mut row = connection("win", "nt", "127.0.0.1:1");
    row.port = None;
    row.username = Some(machine::USER.to_owned());
    let mut rdp = Map::new();
    rdp.set("port", i64::from(machine.port));
    let mut off = Map::new();
    off.set("enabled", false);
    row.options.insert("rdp".to_owned(), Value::from(rdp));
    row.options.insert("winrm".to_owned(), Value::from(off));
    keep(&app, Record::Connection(row));
    let other = Other::let_in(&app);
    share(
        &app,
        &other,
        None,
        &["machine.see", "info", "gui.view", "shell"],
    );
    assert_eq!(other.list()[0].acts, ["info", "shell", "gui.view"]);

    let ((), told) = attended(&app, Some(machine::PASSWORD), || {
        let reached = other.open("win").expect("the machine opens");
        let gui = Gui::open_within(&reached.link, &GuiRequest::new([Want::View]), Some(WAIT))
            .expect("its screen");
        let shot = gui
            .snapshot(&Snapshot::default(), Some(WAIT))
            .expect("a picture");
        assert!(shot.header.width > 0 && shot.header.height > 0);
        // The part that is off is refused, and the screen goes on.
        assert!(Shell::start(&reached.link, &Terminal::console(None), Some(WAIT)).is_err());
        gui.snapshot(&Snapshot::default(), Some(WAIT))
            .expect("another picture");
    });
    assert_eq!(
        questions(&told),
        2,
        "the machine and the password: {told:?}"
    );
}

#[test]
fn a_node_is_reached_sealed_and_only_once_the_person_knows_it() {
    let node = TestNode::tcp();
    let app = App::new();
    keep(
        &app,
        Record::Connection(connection("far", "bohio", &node.address())),
    );
    let other = Other::let_in(&app);
    share(&app, &other, None, &["operator"]);
    let row = &other.list()[0];
    assert_eq!(
        (row.made, row.acts.len()),
        (false, 0),
        "only the node knows"
    );
    assert_eq!(code(other.open("far")), ErrorCode::Unreachable);

    let known = Trusted::new(
        format!("tcp://{}", node.address()),
        "bohio",
        node.id.to_string(),
        Timestamp::from_unix(0, 0).unwrap(),
    );
    app.core.collection().unwrap().trust(&known).expect("kept");
    let refused = other.open("far");
    assert!(
        matches!(
            refused,
            Err(Refused::Transport(_) | Refused::Closed | Refused::Link(_))
        ),
        "the node does not know the app: {refused:?}"
    );
    node.admit_peer(other.identity.peer_id(), [Permission::Info]);
    let reached = other.open("far").expect("the node opens");
    assert_eq!((reached.link.host(), reached.made), (node.id, false));

    // Another node behind the same record is another machine.
    let next = TestNode::tcp();
    let collection = app.core.collection().unwrap();
    let revision = collection.contents().unwrap().records[0].revision;
    let moved = Record::Connection(connection("far", "bohio", &next.address()));
    collection.save(&moved, Some(revision)).expect("changed");
    ends(&reached.link);
}

#[test]
fn serving_ends_with_all_that_is_open_and_begins_again() {
    let app = App::new();
    let first = Other::let_in(&app);
    let link = first.link();
    app.core.stop_serving();
    assert_eq!(app.core.served(), None);
    ends(&link);
    assert!(first.try_link().is_err());
    serve(&app);
    let again = Other::let_in(&app);
    assert_eq!(again.list(), []);
    let nowhere = app.core.serve(&Serving::at(["nowhere"]));
    assert!(matches!(nowhere, Err(Error::NotServed(_))), "{nowhere:?}");
}
