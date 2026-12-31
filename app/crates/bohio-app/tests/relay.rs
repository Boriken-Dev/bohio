//! Kept connections that go through another one: an ssh machine or a node carries the bytes, and what is asked and
//! trusted is the machine's own at each end.

mod common;

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::net::TcpListener;

use bohio::policy::Permission;
use bohio_app::Error;
use bohio_app::model::{Ending, Open, Question, Reply};
use bohio_app_collection::Record;
use guatiao::Value;

use common::ssh::{FakeSsh, PASSWORD, USER};
use common::vnc::FakeVnc;
use common::*;

/// Keeps what `request` opens as `name`, through the connection `via`, and answers its id.
fn keep(app: &App, name: &str, request: &Open, via: Option<&str>) -> String {
    let mut connection = app.core.connection_of(request).expect("it reads");
    name.clone_into(&mut connection.name);
    connection.via = via.map(str::to_owned);
    let id = connection.id.clone();
    let kept = app.core.collection().expect("a collection");
    kept.save(&Record::Connection(connection), None)
        .expect("it is kept");
    id
}

/// What opens `server` and touches nothing of whoever runs the test.
fn ssh(app: &App, server: &FakeSsh) -> Open {
    let nothing = |name: &str| {
        let path = app.settings.key_file.with_file_name(name);
        Value::from(path.to_str().expect("a path"))
    };
    let mut open = Open::new(
        format!("ssh://{USER}@{}", server.address),
        shell(None, None),
    );
    open.settings = BTreeMap::from([
        ("agent".to_owned(), Value::from(false)),
        ("known_hosts".to_owned(), nothing("known_hosts")),
        ("identity".to_owned(), nothing("no_key")),
    ]);
    open
}

fn vnc(server: &FakeVnc) -> Open {
    Open::new(format!("vnc://{}", server.address), desktop(None))
}

fn node(node: &TestNode) -> Open {
    Open::new(node.address(), terminal()).node(node.id.to_string())
}

fn begin<'a>(app: &'a App, id: &str) -> Opened<'a> {
    app.hears(app.core.open_saved(id).expect("it begins"))
}

/// Answers the question that comes `count`th, which is of `kind`, and says whose it was.
fn answer(opened: &mut Opened<'_>, kind: &str, count: usize) -> Question {
    opened.until(kind, |heard| {
        heard.ended.is_some() || heard.asked.len() == count
    });
    assert_eq!(opened.heard.ended, None);
    let (number, question) = opened.heard.asked[count - 1].clone();
    assert_eq!(question.kind, kind, "{question:?}");
    let reply = match &question.identity {
        Some(shown) => Reply::trusting(&shown.fingerprint, true),
        None => Reply::filled([("password".to_owned(), Value::from(PASSWORD))]),
    };
    opened.session.answer(number, reply).expect("it waits");
    question
}

fn of_the_relay(question: &Question, name: &str) -> bool {
    let words = format!("For the relay {name}, which this connection goes through.");
    let detail = question.detail.as_deref().unwrap_or_default();
    detail.starts_with(&words)
}

/// The identity and the password of `server`, from the `from`th question on.
fn signs_in(opened: &mut Opened<'_>, server: &FakeSsh, relay: Option<&str>, from: usize) {
    let identity = answer(opened, "identity", from);
    let shown = identity.identity.clone().expect("who it says it is");
    assert_eq!(shown.fingerprint, server.fingerprint);
    assert_eq!(shown.machine, server.address.to_string());
    let password = answer(opened, "password", from + 1);
    assert_eq!(
        password.machine.as_deref(),
        Some(&*server.address.to_string())
    );
    for question in [&identity, &password] {
        match relay {
            Some(name) => assert!(of_the_relay(question, name), "{question:?}"),
            None => assert!(!of_the_relay(question, "gate"), "{question:?}"),
        }
    }
}

fn talks(opened: &mut Opened<'_>) {
    opened.until("it opens", |heard| heard.opened);
    opened.type_in("hello");
    opened.until("it answers", |heard| heard.output.contains("said hello"));
}

fn shows(opened: &mut Opened<'_>) {
    opened.until("it shows", |heard| {
        heard.ended.is_some() || !heard.changed.is_empty()
    });
    assert_eq!(opened.heard.ended, None);
}

fn closes(opened: &mut Opened<'_>) {
    opened.session.end();
    assert_eq!(opened.ended().0, Ending::Closed);
}

fn trusted(app: &App, machine: &str) -> Option<String> {
    let kept = app.core.collection().expect("a collection");
    let trusted = kept.trusted(machine).expect("it reads");
    trusted.map(|trusted| trusted.fingerprint)
}

/// That `gate` was asked for `target` and nothing else since the last look, as often as its provider dials.
fn carried(gate: &FakeSsh, target: &str) {
    let asked = std::mem::take(&mut *gate.carried.lock().unwrap());
    assert!(!asked.is_empty(), "nothing went to {target}");
    assert!(asked.iter().all(|to| to == target), "{target}: {asked:?}");
}

#[test]
fn an_ssh_machine_carries_a_terminal_a_screen_and_a_node() {
    let (gate, far, screen) = (FakeSsh::start(), FakeSsh::start(), FakeVnc::start());
    let inside = TestNode::tcp();
    let app = App::new();
    inside.admit(&app, [Permission::Shell]);
    let relay = keep(&app, "gate", &ssh(&app, &gate), None);
    let terminal_there = keep(&app, "far", &ssh(&app, &far), Some(&relay));
    let screen_there = keep(&app, "screen", &vnc(&screen), Some(&relay));
    let node_there = keep(&app, "inside", &node(&inside), Some(&relay));

    let mut opened = begin(&app, &terminal_there);
    signs_in(&mut opened, &gate, Some("gate"), 1);
    signs_in(&mut opened, &far, None, 3);
    talks(&mut opened);
    closes(&mut opened);
    carried(&gate, &far.address.to_string());
    // Each is trusted under its own name, never the port it was dialled at.
    for server in [&gate, &far] {
        let machine = format!("ssh://{}", server.address);
        assert_eq!(trusted(&app, &machine), Some(server.fingerprint.clone()));
    }

    // The relay is known by now, so only its password is asked for.
    let mut opened = begin(&app, &screen_there);
    assert!(of_the_relay(&answer(&mut opened, "password", 1), "gate"));
    answer(&mut opened, "password", 2);
    shows(&mut opened);
    closes(&mut opened);
    carried(&gate, &screen.address);

    let mut opened = begin(&app, &node_there);
    answer(&mut opened, "password", 1);
    opened.until("it opens", |heard| heard.opened);
    assert_eq!(opened.heard.node, Some(inside.id.to_string()));
    closes(&mut opened);
    carried(&gate, &inside.address());
}

#[test]
fn a_node_carries_a_terminal_a_screen_and_another_relay() {
    let (far, screen, behind) = (FakeSsh::start(), FakeVnc::start(), FakeVnc::start());
    let gate = TestNode::tcp();
    let app = App::new();
    let targets = [
        far.address.to_string(),
        screen.address.clone(),
        // Only the node's side of the second relay: what it reaches is its own affair.
    ];
    gate.admit_forwarding(&app, &targets);
    // Kept without the node's id, so the person says that it is the one.
    let asked = Open::new(gate.address(), terminal());
    let relay = keep(&app, "gate", &asked, None);
    let terminal_there = keep(&app, "far", &ssh(&app, &far), Some(&relay));
    let screen_there = keep(&app, "screen", &vnc(&screen), Some(&relay));
    let second = keep(&app, "second", &ssh(&app, &far), Some(&relay));
    let twice = keep(&app, "behind", &vnc(&behind), Some(&second));

    let mut opened = begin(&app, &terminal_there);
    let identity = answer(&mut opened, "identity", 1);
    assert!(of_the_relay(&identity, "gate"), "{identity:?}");
    let shown = identity.identity.expect("who it says it is");
    assert_eq!(shown.fingerprint, gate.id.to_string());
    signs_in(&mut opened, &far, None, 2);
    talks(&mut opened);
    closes(&mut opened);

    let mut opened = begin(&app, &screen_there);
    answer(&mut opened, "password", 1);
    shows(&mut opened);
    closes(&mut opened);

    // The node leads to the ssh machine, and that one to the screen.
    let mut opened = begin(&app, &twice);
    let password = answer(&mut opened, "password", 1);
    assert!(of_the_relay(&password, "second"), "{password:?}");
    answer(&mut opened, "password", 2);
    shows(&mut opened);
    closes(&mut opened);
    assert_eq!(
        far.carried.lock().unwrap().as_slice(),
        std::slice::from_ref(&behind.address),
    );
}

/// How a telnet to a machine that listens here ends when it is to go through `relay`, which is opened by answering
/// `questions` of them. The machine is never come to.
fn refused_by(app: &App, relay: &str, questions: usize) -> (Ending, String) {
    let machine = TcpListener::bind("127.0.0.1:0").expect("a port");
    machine.set_nonblocking(true).expect("a listener that asks");
    let address = machine.local_addr().expect("bound");
    let asked = Open::new(format!("telnet://{address}"), shell(None, None));
    let id = keep(app, &format!("behind {address}"), &asked, Some(relay));
    let mut opened = begin(app, &id);
    for count in 1..=questions {
        opened.until("it asks", |heard| {
            heard.ended.is_some() || heard.asked.len() == count
        });
        assert_eq!(opened.heard.ended, None);
        let kind = opened.heard.asked[count - 1].1.kind.clone();
        answer(&mut opened, &kind, count);
    }
    let ended = opened.ended();
    let came = machine.accept().map(drop).map_err(|why| why.kind());
    assert_eq!(
        came,
        Err(ErrorKind::WouldBlock),
        "it was dialled: {ended:?}"
    );
    ended
}

#[test]
fn a_relay_that_refuses_ends_the_opening_and_nothing_is_dialled_directly() {
    let app = App::new();

    let gate = TestNode::tcp();
    gate.admit(&app, [Permission::Shell]);
    let relay = keep(&app, "no forwarding", &node(&gate), None);
    let (ending, words) = refused_by(&app, &relay, 0);
    assert_eq!(ending, Ending::Refused, "{words}");
    assert!(
        words.starts_with("the relay no forwarding: ") && words.contains("forward.connect"),
        "{words}"
    );

    let gate = TestNode::tcp();
    gate.admit_forwarding(&app, &["127.0.0.1:1".to_owned()]);
    let relay = keep(&app, "other targets", &node(&gate), None);
    let (ending, words) = refused_by(&app, &relay, 0);
    assert_eq!(ending, Ending::Refused, "{words}");
    assert!(
        words.starts_with("the relay other targets did not carry the connection to 127.0.0.1:"),
        "{words}"
    );

    let gate = FakeSsh::start();
    gate.forbids
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let relay = keep(&app, "forbids", &ssh(&app, &gate), None);
    let (ending, words) = refused_by(&app, &relay, 2);
    assert_eq!(ending, Ending::Refused, "{words}");
    assert!(
        words.starts_with("the relay forbids did not carry the connection to 127.0.0.1:"),
        "{words}"
    );
    assert_eq!(gate.carried.lock().unwrap().len(), 1);
}

#[test]
fn a_relay_that_cannot_be_one_is_said_before_anything_is_opened() {
    let app = App::new();
    let at = |address: &str| Open::new(address, shell(None, None));
    let telnet = keep(&app, "old", &at("telnet://127.0.0.1:1"), None);
    let gate = keep(&app, "gate", &at("127.0.0.1:1"), None);
    let why = |id: &str| match app.core.open_saved(id) {
        Err(Error::BadRequest(words)) => words,
        other => panic!("{other:?}"),
    };

    let unknown = keep(&app, "a", &at("telnet://127.0.0.1:2"), Some("gone"));
    assert!(why(&unknown).contains("not among the kept connections"));
    let through_telnet = keep(&app, "b", &at("telnet://127.0.0.1:2"), Some(&telnet));
    assert!(why(&through_telnet).contains("old is a telnet connection"));
    let serial = keep(&app, "c", &at("serial://COM7"), Some(&gate));
    assert!(why(&serial).contains("does not open serial connections through a relay"));
    let datagrams = keep(&app, "d", &at("webtransport://127.0.0.1:1"), Some(&gate));
    assert!(why(&datagrams).contains("webtransport://"));

    let mut itself = app
        .core
        .connection_of(&at("telnet://127.0.0.1:2"))
        .expect("it reads");
    itself.name = "e".to_owned();
    itself.via = Some(itself.id.clone());
    let id = itself.id.clone();
    let kept = app.core.collection().expect("a collection");
    // The collection may refuse to keep a circle, which is as good.
    if kept.save(&Record::Connection(itself), None).is_ok() {
        assert!(why(&id).contains("circle"));
    }

    let mut given = at("ssh://ana@127.0.0.1:1");
    given
        .settings
        .insert("connect_to".to_owned(), Value::from("127.0.0.1:2"));
    let given = app.core.open(given);
    assert!(
        matches!(&given, Err(Error::BadRequest(words)) if words.contains("connect_to")),
        "{given:?}"
    );
}
