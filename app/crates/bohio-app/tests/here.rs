//! Machines without Bohío, reached with ssh by the core itself, and what the person is asked for them.

mod common;

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{TcpListener, UdpSocket};

use bohio_app::Error;
use bohio_app::model::{Ending, Open, Question, Reply, Surface};
use bohio_app_collection::{Folder, Record};
use guatiao::Value;

use common::ssh::{FakeSsh, LEAVE, PASSWORD, USER};
use common::*;

/// A request that touches nothing of whoever runs the test: no agent, no key and no known hosts of theirs.
fn request(app: &App, server: &FakeSsh) -> Open {
    let nothing = |name: &str| {
        let path = app.settings.key_file.with_file_name(name);
        Value::from(path.to_str().expect("a path"))
    };
    let mut open = Open::new(format!("ssh://{USER}@{}", server.address), terminal_here());
    open.settings = BTreeMap::from([
        ("agent".to_owned(), Value::from(false)),
        ("known_hosts".to_owned(), nothing("known_hosts")),
        ("identity".to_owned(), nothing("no_key")),
    ]);
    open
}

fn terminal_here() -> Surface {
    shell(None, None)
}

fn filled(name: &str, text: &str) -> Reply {
    Reply::filled([(name.to_owned(), Value::from(text))])
}

/// The question that waits last, once it is of `kind`.
fn asked(opened: &mut Opened<'_>, kind: &str, count: usize) -> (u64, Question) {
    opened.until(kind, |heard| {
        heard.ended.is_some() || heard.asked.len() == count
    });
    assert_eq!(opened.heard.ended, None);
    let last = opened.heard.asked.last().expect("asked").clone();
    assert_eq!(last.1.kind, kind);
    last
}

fn trusted(opened: &mut Opened<'_>, always: bool) -> Question {
    let (number, question) = asked(opened, "identity", 1);
    let shown = question.identity.clone().expect("who it says it is");
    opened
        .session
        .answer(number, Reply::trusting(&shown.fingerprint, always))
        .expect("it waits");
    question
}

fn sign_in(opened: &mut Opened<'_>, count: usize) {
    let (number, _) = asked(opened, "password", count);
    opened
        .session
        .answer(number, filled("password", PASSWORD))
        .expect("it waits");
    opened.until("it opens", |heard| heard.opened);
}

#[test]
fn a_person_says_which_machine_and_the_password_and_has_a_terminal() {
    let server = FakeSsh::start();
    let app = App::new();
    let mut open = request(&app, &server);
    open.surface = Surface::Terminal {
        shell: None,
        folder: None,
        term: Some("vt220".to_owned()),
        columns: Some(100),
        rows: Some(40),
    };
    let mut opened = app.begin(open);
    let question = trusted(&mut opened, false);
    let shown = question.identity.expect("who it says it is");
    assert_eq!(shown.fingerprint, server.fingerprint);
    assert_eq!(shown.machine, server.address.to_string());

    // A wrong password is asked for again, and the question says so.
    let (number, first) = asked(&mut opened, "password", 2);
    assert_eq!(first.account.as_deref(), Some(USER));
    assert!(!first.again);
    let session = opened.session.clone();
    session.answer(number, filled("password", "wrong")).unwrap();
    assert_eq!(
        session.answer(number, filled("password", "late")),
        Err(Error::NoQuestion)
    );
    let (_, second) = asked(&mut opened, "password", 3);
    assert!(second.again);
    sign_in(&mut opened, 3);
    assert_eq!(opened.heard.node, None, "it is no node");
    assert!(opened.heard.controls && !opened.heard.clipboard);
    assert!(!opened.heard.breaks && !opened.heard.view_only);
    assert_eq!(*server.tried.lock().unwrap(), ["wrong", PASSWORD]);

    opened.until("its size", |heard| heard.output.contains("vt220 100x40"));
    session.resize(80, 25).expect("resized");
    opened.until("the new size", |heard| heard.output.contains("now 80x25"));
    opened.type_in("hello");
    opened.until("it answers", |heard| heard.output.contains("said hello"));
    opened.type_in(LEAVE);
    opened.until("it ends", |heard| heard.ended.is_some());
    let ended = opened.heard.ended.clone().unwrap();
    assert_eq!(ended, (Ending::Exited, Some(3), String::new()));

    let kept = app.core.collection().unwrap();
    assert!(kept.all_trusted().unwrap().is_empty(), "only this time");
    assert!(kept.history().unwrap().is_empty(), "it was opened once");
}

#[test]
fn a_terminal_whose_machine_is_gone_says_that_and_not_that_it_ended() {
    let mut server = FakeSsh::start();
    let app = App::new();
    let mut opened = app.begin(request(&app, &server));
    trusted(&mut opened, false);
    sign_in(&mut opened, 2);
    server.end();
    let (ending, words) = opened.ended();
    assert_eq!(ending, Ending::Lost, "{words}");
    assert!(words.contains("connection"), "{words}");
}

#[test]
fn a_machine_trusted_for_good_is_not_asked_about_and_one_in_its_place_is_refused() {
    let mut server = FakeSsh::start();
    let app = App::new();
    let mut opened = app.begin(request(&app, &server));
    trusted(&mut opened, true);
    sign_in(&mut opened, 2);
    opened.session.end();
    assert_eq!(opened.ended().0, Ending::Closed);

    let mut again = app.begin(request(&app, &server));
    sign_in(&mut again, 1);
    again.session.end();
    assert_eq!(again.ended().0, Ending::Closed);

    let (port, before) = (server.address.port(), server.fingerprint.clone());
    server.end();
    let other = FakeSsh::on(port);
    let mut refused = app.begin(request(&app, &other));
    let (ending, words) = refused.ended();
    assert_eq!(ending, Ending::NotTrusted);
    assert!(words.contains(&before) && words.contains(&other.fingerprint));
    assert!(refused.heard.asked.is_empty(), "it is not a question");
    assert!(other.tried.lock().unwrap().is_empty());

    let kept = app.core.collection().unwrap();
    let machine = format!("ssh://{}", other.address);
    kept.forget(&machine).expect("it was trusted");
    let mut anew = app.begin(request(&app, &other));
    trusted(&mut anew, false);
    sign_in(&mut anew, 2);
}

#[test]
fn no_answer_and_the_end_of_the_session_end_the_opening() {
    let server = FakeSsh::start();
    let app = App::new();
    let mut opened = app.begin(request(&app, &server));
    let (number, _) = asked(&mut opened, "identity", 1);
    opened.session.answer(number, Reply::declined()).unwrap();
    let words = format!("{} is not trusted", server.address);
    assert_eq!(opened.ended(), (Ending::NotTrusted, words));

    let mut opened = app.begin(request(&app, &server));
    trusted(&mut opened, false);
    let (number, _) = asked(&mut opened, "password", 2);
    opened.session.answer(number, Reply::declined()).unwrap();
    assert_eq!(opened.ended().0, Ending::Refused);

    let mut opened = app.begin(request(&app, &server));
    let (number, _) = asked(&mut opened, "identity", 1);
    opened.session.end();
    assert_eq!(opened.ended().0, Ending::Closed);
    let reply = Reply::trusting(&server.fingerprint, true);
    assert_eq!(opened.session.answer(number, reply), Err(Error::NoQuestion));
    assert!(server.tried.lock().unwrap().is_empty());
}

#[test]
fn a_kept_connection_opens_with_its_account_and_what_it_inherits() {
    let server = FakeSsh::start();
    let app = App::new();
    let asked = request(&app, &server);
    let mut connection = app.core.connection_of(&asked).expect("it reads");
    assert_eq!(connection.scheme, "ssh");
    assert_eq!(connection.port, Some(server.address.port()));
    assert_eq!(connection.username.as_deref(), Some(USER));
    assert!(!connection.options.contains_key("show"));
    let mut folder = Folder::default();
    folder.id = "f".to_owned();
    // One it takes from there, and one that means nothing to it.
    folder.options.insert("agent".to_owned(), false.into());
    folder.options.insert("quality".to_owned(), 7.into());
    connection.options.remove("agent");
    connection.parent = Some(folder.id.clone());
    let id = connection.id.clone();
    let kept = app.core.collection().unwrap();
    for record in [
        Record::Folder(folder),
        Record::Connection(connection.clone()),
    ] {
        kept.save(&record, None).expect("it is kept");
    }
    let session = app.core.open_saved(&id).expect("it begins");
    let mut opened = Opened {
        app: &app,
        id: session,
        session: app.core.session(session).expect("the session"),
        heard: Heard::default(),
    };
    trusted(&mut opened, false);
    sign_in(&mut opened, 2);

    // What the connection itself says must fit.
    connection.id = "other".to_owned();
    connection.options.insert("quality".to_owned(), 7.into());
    kept.save(&Record::Connection(connection), None).unwrap();
    let refused = app.core.open_saved("other").unwrap_err();
    assert!(refused.to_string().contains("quality"), "{refused}");
}

#[test]
fn an_address_that_makes_no_sense_is_refused_before_anything_is_touched() {
    let app = App::new();
    let refused = |address: &str| {
        let open = Open::new(address, terminal_here());
        app.core.open(open).expect_err(address).to_string()
    };
    assert!(refused("ssh://").contains("no host"));
    assert!(refused("ssh://attic/srv").contains("follows the host"));
    assert!(refused("ssh://ana:hunter2@attic").contains("Leave it out"));
    assert!(!refused("ssh://ana:hunter2@attic").contains("hunter2"));
    assert!(refused("ssh://attic?colour=red").contains("colour"));
    assert!(refused("ssh://attic?host=cellar").contains("part of the address"));
    assert!(refused("ssh://attic?keepalive_max=many").contains("keepalive_max"));
    let twice = refused("ssh://attic?keepalive_max=3&keepalive_max=4");
    assert!(twice.contains("keepalive_max"), "{twice}");
    assert!(refused("ssh://attic?host.name=cellar").contains("part of the address"));
    assert!(refused("serial://").contains("names no"));
    assert!(refused("serial://ana@COM3").contains("no account"));
    assert!(refused("telnet://ana@attic").contains("no account"));
    assert!(refused("shell://attic").contains("of this computer"));
    assert!(refused("shell://ana@/").contains("of this computer"));
    assert!(refused("adb://ana@R5CX").contains("serial alone"));
    assert!(refused("adb+shell://R5CX/sdcard").contains("serial alone"));
    assert!(refused("adb://R5CX?serial=x").contains("part of the address"));
    assert!(refused("gopher://attic").contains("ssh, telnet, serial"));
    let screen = app.core.open(Open::new("ssh://attic", desktop(None)));
    assert!(screen.unwrap_err().to_string().contains("only a terminal"));
}

/// A shell every system has, which reads `exit 7`.
const SHELL: &str = if cfg!(windows) { "cmd" } else { "sh" };

#[test]
fn a_shell_of_this_computer_is_opened_in_a_folder_and_tells_how_it_ended() {
    let app = App::new();
    let place = app.settings.key_file.with_file_name("a folder");
    std::fs::create_dir_all(&place).expect("a folder");
    let slashes = place.to_str().expect("a path").replace('\\', "/");
    let address = format!(
        "shell:///{}?program={SHELL}&env.BOHIO_TEST=seen",
        slashes.trim_start_matches('/').replace(' ', "%20")
    );
    let open = Open::new(&address, terminal_here());
    let connection = app.core.connection_of(&open).expect("it reads");
    assert_eq!(
        (connection.scheme.as_str(), connection.address),
        ("shell", None)
    );

    let mut opened = app.begin(open);
    opened.until("it opens", |heard| heard.opened);
    let say = if cfg!(windows) {
        "echo [%BOHIO_TEST%] & cd"
    } else {
        "echo [$BOHIO_TEST]; pwd"
    };
    opened.type_in(&format!("{say}\r"));
    opened.until("what it was given", |heard| heard.output.contains("[seen]"));
    opened.until("its folder", |heard| heard.output.contains("a folder"));
    opened.type_in("exit 7\r");
    opened.until("it ends", |heard| heard.ended.is_some());
    let ended = opened.heard.ended.clone().unwrap();
    assert_eq!((ended.0, ended.1), (Ending::Exited, Some(7)));

    let gone = format!(
        "{}/gone?program={SHELL}",
        address.split('?').next().unwrap()
    );
    let (ending, words) = app.begin(Open::new(gone, terminal_here())).ended();
    assert_eq!(ending, Ending::Failed);
    assert!(words.contains("directory does not exist"), "{words}");
}

#[test]
fn a_telnet_machine_is_opened_and_ends_when_it_hangs_up() {
    let app = App::new();
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let address = format!("telnet://{}", listener.local_addr().expect("its address"));
    // The account of what the connection is in is not telnet's.
    let mut open = Open::new(&address, terminal_here());
    open.username = Some(USER.to_owned());
    let mut opened = app.begin(open);
    let mut machine = opened.arrives(&listener);
    // What it was asked is taken: a machine that hangs up with something unread resets the connection.
    machine.read_exact(&mut [0; 15]).expect("it is asked");
    machine.write_all(b"login: ").expect("it prints");
    opened.until("the prompt", |heard| heard.output.contains("login: "));
    assert!(opened.heard.opened && opened.heard.asked.is_empty());
    drop(machine);
    assert_eq!(opened.ended().0, Ending::Exited);
}

#[test]
fn a_line_on_the_network_is_opened_and_tells_what_its_server_set() {
    let app = App::new();
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let place = listener.local_addr().expect("its address");
    let mut opened = app.begin(Open::new(
        format!("rfc2217://{place}?baud_rate=9600"),
        terminal_here(),
    ));
    let mut server = opened.arrives(&listener);
    server.read_exact(&mut [0; 15]).expect("it is offered");
    server.write_all(&[255, 253, 44]).expect("it agrees");
    server.read_exact(&mut [0; 38]).expect("it is asked");
    // 115200 baud, 8 bits, no parity, 1 stop bit.
    let set = [
        &[255, 250, 44, 101, 0, 1, 0xC2, 0, 255, 240][..],
        &[255, 250, 44, 102, 8, 255, 240],
        &[255, 250, 44, 103, 1, 255, 240],
        &[255, 250, 44, 104, 1, 255, 240],
    ];
    server.write_all(&set.concat()).expect("it answers");
    opened.until("what it set", |heard| {
        let told = |words: &String| words.contains("baud_rate 115200 and not 9600");
        heard.notices.iter().any(told)
    });
    assert!(opened.heard.opened);
    drop(server);
    assert_eq!(opened.ended().0, Ending::Exited);

    for scheme in ["serial+tcp", "socket"] {
        let mut opened = app.begin(Open::new(format!("{scheme}://{place}"), terminal_here()));
        let mut server = opened.arrives(&listener);
        server.write_all(b"login: ").expect("it prints");
        opened.until("the prompt", |heard| heard.output.contains("login: "));
        assert!(opened.heard.notices.is_empty());
        drop(server);
        assert_eq!(opened.ended().0, Ending::Exited);
    }
}

#[test]
fn a_serial_line_that_is_not_there_says_so() {
    let app = App::new();
    let address = "serial:///nowhere/ttyS9?baud_rate=9600&reopen_after=100ms";
    let mut opened = app.begin(Open::new(address, terminal_here()));
    let (ending, words) = opened.ended();
    assert_eq!(ending, Ending::Unreachable, "{words}");
    assert!(!words.is_empty());
}

#[test]
fn a_phone_is_asked_for_by_its_serial_and_says_what_it_needs() {
    let app = App::new();
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let place = listener.local_addr().expect("its address");
    for (address, surface, wanted) in [
        ("adb://R5CX", desktop(None), "host:transport:R5CX"),
        (
            "adb+shell://10.0.0.7:5555",
            terminal_here(),
            "host:transport:10.0.0.7:5555",
        ),
        ("adb+shell:///", terminal_here(), "host:transport-any"),
    ] {
        let address = format!("{address}?adb_server={place}");
        let mut opened = app.begin(Open::new(address, surface));
        let mut adb = opened.arrives(&listener);
        let mut request = vec![0; 4 + wanted.len()];
        adb.read_exact(&mut request).expect("it is asked");
        let length = format!("{:04x}", wanted.len());
        assert_eq!(String::from_utf8_lossy(&request), length + wanted);
        adb.write_all(b"FAIL0014device unauthorized.")
            .expect("it answers");
        let (ending, words) = opened.ended();
        assert_eq!(ending, Ending::Unreachable, "{words}");
        assert!(words.contains("allow USB debugging"), "{words}");
    }
}

#[test]
fn a_server_console_is_asked_for_its_password_and_says_when_no_controller_answers() {
    let app = App::new();
    let silent = UdpSocket::bind("127.0.0.1:0").expect("a port");
    let port = silent.local_addr().expect("its address").port();
    let address = format!("ipmi://admin@127.0.0.1:{port}?timeout=100ms&retries=2");
    let mut opened = app.begin(Open::new(address, terminal_here()));
    let (number, question) = asked(&mut opened, "password", 1);
    assert_eq!(question.title, "The password of admin");
    opened
        .session
        .answer(number, filled("password", "a-test-password"))
        .expect("it waits");
    let (ending, words) = opened.ended();
    assert_eq!(ending, Ending::Unreachable, "{words}");
    assert!(words.contains("nothing answers"), "{words}");
    assert!(!words.contains("a-test-password"), "{words}");
}
