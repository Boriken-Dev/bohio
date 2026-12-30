//! Terminals of a real node.

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use bohio::policy::Permission;
use bohio_app::model::{Ending, Event, Open, Reply, Surface};
use bohio_app::{BohioApp, Error};
use bohio_client::connect::Connection;
use bohio_client::dial::Address;
use bohio_client::link::Settings as LinkSettings;
use bohio_client::shell::Shell;
use bohio_proto::session::SessionRequest;
use bohio_proto::shell::Request;
use cabuya::auth::{Identity, Method, Proof, Trust};

use common::*;

fn runs_a_command(carrier: &str) {
    let node = TestNode::start(carrier, Duration::from_secs(10));
    let app = App::new();
    node.admit(&app, [Permission::Shell]);
    let address = format!("{carrier}://{}", node.address());
    let mut opened = app.begin(Open::new(address, terminal()));
    opened.until("it asks", |heard| !heard.asked.is_empty());
    let (question, asked) = opened.heard.asked[0].clone();
    let shown = asked.identity.expect("who it says it is");
    assert_eq!(shown.fingerprint, node.id.to_string());
    assert_eq!(shown.machine, format!("{carrier}://{}", node.address()));
    assert_eq!(opened.session.write(b"x"), Err(Error::NotNow));
    assert_eq!(
        opened.session.answer(question + 1, Reply::declined()),
        Err(Error::NoQuestion)
    );
    opened.trust(false);
    opened.until("it opens", |heard| heard.opened);
    assert_eq!(opened.heard.asked.len(), 1, "asked once");
    assert!(opened.session.resize(0, 30).is_err());
    opened.session.resize(100, 30).expect("resized");
    opened.type_in(SAY);
    opened.until("the command answers", |heard| heard.output.contains(NEEDLE));
    opened.type_in(LEAVE);
    opened.until("it ends", |heard| heard.ended.is_some());
    let ended = opened.heard.ended.clone().unwrap();
    assert_eq!(ended, (Ending::Exited, Some(3), String::new()));
    assert_eq!(opened.session.write(b"x"), Err(Error::NotNow));
    assert_eq!(
        app.core.session(opened.id).unwrap_err(),
        Error::NoSession(opened.id)
    );
}

#[test]
fn a_command_runs_on_the_node_and_its_exit_ends_the_session() {
    runs_a_command("tcp");
}

#[test]
fn a_websocket_carries_the_same_terminal() {
    runs_a_command("ws");
}

#[test]
fn with_no_shell_named_the_node_opens_its_own() {
    let node = TestNode::tcp();
    let app = App::new();
    node.admit(&app, [Permission::Shell]);
    let mut opened = app.opened(&node, shell(None, None));
    opened.until("the node's shell prompts", |heard| !heard.output.is_empty());
}

#[test]
fn a_terminal_is_its_tabs_own_unless_the_console_is_named() {
    let node = TestNode::tcp();
    // Two apps, as each has one reader for all its events; a console is shared between apps as between tabs.
    let (here, there) = (App::new(), App::new());
    node.admit(&here, [Permission::Shell]);
    node.admit(&there, [Permission::Shell]);
    let mut one = here.opened(&node, shell(None, None));
    let mut two = there.opened(&node, shell(None, None));
    one.type_in(SAY);
    one.until("the first answers", |heard| heard.output.contains(NEEDLE));
    two.until("the second prompts", |heard| !heard.output.is_empty());
    assert!(!two.heard.output.contains(NEEDLE), "{}", two.heard.output);
    one.type_in(LEAVE);
    one.until("the first ends by itself", |heard| heard.ended.is_some());
    two.type_in(SAY);
    two.until("the second goes on", |heard| heard.output.contains(NEEDLE));
    two.session.end();
    assert_eq!(two.ended().0, Ending::Closed);

    let mut one = here.opened(&node, shell(Some("console"), None));
    let mut two = there.opened(&node, shell(Some("console"), None));
    two.type_in(SAY);
    two.until("it answers", |heard| heard.output.contains(NEEDLE));
    one.until("its place was taken", |heard| heard.ended.is_some());
}

#[test]
fn a_node_that_is_not_trusted_is_not_used() {
    let node = TestNode::tcp();
    let app = App::new();
    node.admit(&app, [Permission::Shell]);
    let mut opened = app.begin(Open::new(node.address(), terminal()));
    opened.until("it asks", |heard| !heard.asked.is_empty());
    let number = opened.heard.asked[0].0;
    opened.session.answer(number, Reply::declined()).unwrap();
    let words = format!("tcp://{} is not trusted", node.address());
    assert_eq!(opened.ended(), (Ending::NotTrusted, words));
    assert_eq!(opened.heard.asked.len(), 1, "a no is not asked again");
    assert!(!opened.heard.opened);
}

#[test]
fn another_node_than_the_expected_one_is_refused_without_a_question() {
    let (node, other) = (TestNode::tcp(), TestNode::tcp());
    let app = App::new();
    node.admit(&app, [Permission::Shell]);
    let request = Open::new(node.address(), terminal()).node(other.id.to_string());
    let mut opened = app.begin(request);
    let (ending, words) = opened.ended();
    assert_eq!(ending, Ending::NotTrusted);
    assert!(words.contains(&node.id.to_string()) && words.contains(&other.id.to_string()));
    assert!(opened.heard.asked.is_empty() && !opened.heard.opened);
}

#[test]
fn a_node_trusted_for_good_is_not_asked_about_and_another_in_its_place_is_refused() {
    let mut node = TestNode::tcp();
    let app = App::new();
    node.admit(&app, [Permission::Shell]);
    let mut opened = app.begin(Open::new(node.address(), terminal()));
    opened.until("it asks", |heard| !heard.asked.is_empty());
    opened.trust(true);
    opened.until("it opens", |heard| heard.opened);
    opened.session.end();
    assert_eq!(opened.ended().0, Ending::Closed);

    let mut again = app.begin(Open::new(node.address(), terminal()));
    again.until("it opens", |heard| heard.opened);
    assert!(again.heard.asked.is_empty());
    again.session.end();
    assert_eq!(again.ended().0, Ending::Closed);
    node.end();

    // Another node that the collection takes for the first one's.
    let other = TestNode::tcp();
    let kept = app.core.collection().unwrap();
    let mut known = kept.all_trusted().unwrap().remove(0);
    known.machine = format!("tcp://{}", other.address());
    kept.trust(&known).unwrap();
    let mut refused = app.begin(Open::new(other.address(), terminal()));
    let (ending, words) = refused.ended();
    assert_eq!(ending, Ending::NotTrusted);
    assert!(words.contains(&node.id.to_string()) && words.contains(&other.id.to_string()));
    assert!(refused.heard.asked.is_empty());
}

#[test]
fn an_answer_slower_than_the_handshake_still_opens_the_session() {
    let node = TestNode::start("tcp", Duration::from_millis(500));
    let app = App::new();
    node.admit(&app, [Permission::Shell]);
    let mut opened = app.begin(Open::new(node.address(), terminal()));
    opened.until("it asks", |heard| !heard.asked.is_empty());
    std::thread::sleep(Duration::from_secs(2));
    opened.trust(false);
    opened.until("it opens", |heard| heard.opened);
    assert_eq!(opened.heard.asked.len(), 1);
    opened.type_in(SAY);
    opened.until("the command answers", |heard| heard.output.contains(NEEDLE));
}

#[test]
fn ending_a_session_withdraws_its_question() {
    let node = TestNode::tcp();
    let app = App::new();
    let mut opened = app.begin(Open::new(node.address(), terminal()));
    opened.until("it asks", |heard| !heard.asked.is_empty());
    opened.session.end();
    assert_eq!(opened.ended(), (Ending::Closed, String::new()));
    let until = Instant::now() + WAIT;
    while app.core.session(opened.id).is_ok() {
        assert!(Instant::now() < until, "the session is still there");
        std::thread::sleep(Duration::from_millis(10));
    }
    let question = opened.heard.asked[0].0;
    assert_eq!(
        opened.session.answer(question, Reply::declined()),
        Err(Error::NoQuestion)
    );
    assert_eq!(app.core.events(Duration::from_millis(100)), []);
}

#[test]
fn a_key_the_node_does_not_know_is_told_what_to_approve() {
    let node = TestNode::tcp();
    let app = App::new();
    let (ending, words) = app.refused(&node, terminal());
    assert_eq!(ending, Ending::Refused);
    let command = format!("bohio peer approve {}", app.core.client_id());
    assert!(words.contains(&command), "{words}");
}

#[test]
fn a_permission_that_is_lacking_is_named() {
    let node = TestNode::tcp();
    let app = App::new();
    node.admit(&app, [Permission::Info]);
    let (ending, words) = app.refused(&node, terminal());
    assert_eq!(ending, Ending::Refused);
    assert!(words.ends_with("--add --allow shell"), "{words}");
    node.admit(&app, [Permission::Shell]);
    let attached = Surface::Attached {
        id: "s-1".to_owned(),
    };
    let (_, words) = app.refused(&node, attached);
    assert!(words.ends_with("--add --allow shell,session"), "{words}");
}

/// Opens a terminal of type `vt100` and has its shell print the type.
fn terminal_type_reaches(named: Option<&str>) {
    let node = TestNode::tcp();
    let app = App::new();
    node.admit(&app, [Permission::Shell]);
    let mut opened = app.opened(&node, shell(named, Some("vt100")));
    // `cmd` expands the first and a Bourne shell the second. Quoted, or the latter takes it for a pattern.
    opened.type_in("echo \"%TERM%$TERM\"\r");
    opened.until("the type is printed", |heard| {
        heard.output.contains("vt100")
    });
}

#[test]
fn the_terminal_type_reaches_a_named_shell() {
    terminal_type_reaches(Some(SHELL));
}

#[test]
fn the_terminal_type_reaches_the_nodes_own_shell() {
    terminal_type_reaches(None);
}

#[test]
fn a_node_that_goes_away_ends_the_session_with_its_reason() {
    let mut node = TestNode::tcp();
    let app = App::new();
    node.admit(&app, [Permission::Shell]);
    let mut opened = app.opened(&node, terminal());
    node.end();
    let (ending, words) = opened.ended();
    assert!(
        matches!(ending, Ending::Lost | Ending::ByNode),
        "{ending:?}"
    );
    assert_ne!(words, "", "a lost node is not a clean end");
    let (ending, words) = app.refused(&node, terminal());
    assert_eq!(ending, Ending::Unreachable);
    assert!(
        words.starts_with("could not connect to 127.0.0.1:")
            && words.ends_with(": nothing answers there"),
        "{words}"
    );
}

#[test]
fn ending_an_attached_session_leaves_it_running() {
    let node = TestNode::tcp();
    let app = App::new();
    node.admit(&app, [Permission::Shell, Permission::Session]);
    let (folder, name) = coqui_peer::storage::Folder::of_file(&app.settings.key_file).unwrap();
    let identity = Identity::open_or_create(&folder, &name, Method::DEFAULT).unwrap();
    let proof = Proof::builder(identity)
        .responders(Trust::pinned([node.id]))
        .build()
        .unwrap();
    let endpoint = Address::parse(&format!("tcp://{}", node.address())).unwrap();
    let connection = Connection::connect(
        &endpoint,
        &LinkSettings::default().opening(),
        &proof,
        &LinkSettings::default(),
    )
    .unwrap();
    let kind = bohio_proto::shell::ShellKind::KNOWN
        .into_iter()
        .find(|kind| kind.program() == SHELL)
        .unwrap();
    let mut request = Request::kind(kind);
    request.session = Some(SessionRequest {
        detach: true,
        ..SessionRequest::default()
    });
    let started = Shell::start(&connection, &request, Some(WAIT)).expect("it starts");
    let id = started.session().expect("a session").to_owned();

    for time in ["the first time", "after it was closed"] {
        let mut opened = app.opened(&node, Surface::Attached { id: id.clone() });
        let before = opened.heard.output.matches(NEEDLE).count();
        opened.type_in(SAY);
        opened.until(time, |heard| heard.output.matches(NEEDLE).count() > before);
        opened.session.end();
        assert_eq!(opened.ended(), (Ending::Closed, String::new()));
    }
}

#[test]
fn a_request_that_makes_no_sense_is_refused_at_once() {
    let app = App::new();
    let refused = |request| match app.core.open(request) {
        Err(Error::BadRequest(words)) => words,
        other => panic!("{other:?}"),
    };
    let words = refused(Open::new("node", shell(Some("fish"), None)));
    assert!(words.contains("powershell") && words.contains("\"fish\""));
    assert!(refused(Open::new("", terminal())).contains("no host"));
    let program = refused(Open::new("stdio://cmd /c calc", terminal()));
    assert!(program.contains("stdio:// is not one of"), "{program}");
    let id = refused(Open::new("node", terminal()).node("not an id"));
    assert!(id.contains("not the id of a node"));
    assert_eq!(app.core.events(Duration::ZERO), []);
}

#[test]
fn the_key_is_made_once_and_kept() {
    let app = App::new();
    let again = BohioApp::new(&app.settings).expect("a core");
    assert_eq!(app.core.client_id(), again.client_id());
}

#[test]
fn two_sessions_are_told_apart_and_a_dropped_core_ends_them() {
    let node = TestNode::tcp();
    let app = App::new();
    node.admit(&app, [Permission::Shell]);
    let request = || Open::new(node.address(), terminal()).node(node.id.to_string());
    let ids = [
        app.core.open(request()).unwrap(),
        app.core.open(request()).unwrap(),
    ];
    let mut open = Vec::new();
    let until = Instant::now() + WAIT;
    while open.len() < 2 {
        assert!(Instant::now() < until);
        for event in app.core.events(Duration::from_millis(50)) {
            if let Event::Opened { session, .. } = event {
                open.push(session);
            }
        }
    }
    open.sort_unstable();
    assert_eq!(open, ids);
    let sessions = ids.map(|id| app.core.session(id).unwrap());
    drop(app);
    let until = Instant::now() + WAIT;
    // The core's threads let go of a session when it is over.
    while sessions
        .iter()
        .any(|session| Arc::strong_count(session) > 1)
    {
        assert!(Instant::now() < until, "a session outlived its core");
        std::thread::sleep(Duration::from_millis(20));
    }
}
