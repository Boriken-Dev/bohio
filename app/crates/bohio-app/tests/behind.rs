//! The machines another app shares, found and opened through it: two cores in one process.

mod common;

use std::time::{Duration, Instant};

use bohio::policy::Permission;
use bohio_app::model::{Ending, Event, Machine, Open, Surface};
use bohio_app_collection::{Connection, Guest, Record, Share, Source, Trusted};
use guatiao::Timestamp;

use common::kept::*;
use common::ssh::{FakeSsh, PASSWORD};
use common::vnc::{FakeVnc, HEIGHT, WIDTH};
use common::*;

/// Where `hut` serves, once it has let `me` in and shares `record` with it, or all it has; and the id of the share.
fn shares(hut: &App, me: &App, record: Option<&str>, role: &str) -> (String, String) {
    let id = me.core.client_id().to_string();
    let served = hut.core.served().unwrap_or_else(|| {
        let guest = Guest::new(id.clone(), "Me", Timestamp::from_unix(0, 0).unwrap());
        hut.core.collection().unwrap().let_in(&guest).expect("in");
        serve(hut)
    });
    let share = Share::new(id, record.map(str::to_owned), [role]);
    hut.core.share(&share).expect("it is shared");
    (served.endpoints[0].clone(), share.id)
}

/// Has `app` keep a source of what is at `address`.
fn source(app: &App, address: &str) {
    let mut source = Source::default();
    source.id = "hut".to_owned();
    source.name = "The hut".to_owned();
    source.provider = "bohio".to_owned();
    source.options.insert("address".to_owned(), address.into());
    keep(app, Record::Source(source));
}

/// The events of the search `id` until `done`, with every question about a machine answered with yes, for good.
fn heard(app: &App, id: u64, done: impl Fn(&Event) -> bool) -> Vec<Event> {
    let until = Instant::now() + WAIT;
    let mut heard = Vec::new();
    while !heard.iter().any(&done) {
        assert!(Instant::now() < until, "{heard:?}");
        for event in app.core.events(Duration::from_millis(50)) {
            assert_eq!(event.session(), id);
            if let Event::Asked {
                number, question, ..
            } = &event
            {
                let shown = question.identity.as_ref().expect("only whom to trust");
                let reply = bohio_app::model::Reply::trusting(&shown.fingerprint, true);
                app.core
                    .session(id)
                    .unwrap()
                    .answer(*number, reply)
                    .unwrap();
            }
            heard.push(event);
        }
    }
    heard
}

/// What `me` finds at `address`.
fn finds(me: &App, address: &str) -> Vec<Machine> {
    source(me, address);
    let id = me.core.search_saved("hut", false).expect("it looks");
    let events = heard(me, id, |event| matches!(event, Event::Ended { .. }));
    let Some(Event::Ended { ending, words, .. }) = events.last() else {
        panic!("{events:?}");
    };
    assert_eq!((*ending, words.as_str()), (Ending::Exited, ""));
    let found = events.into_iter().filter_map(|event| match event {
        Event::Found { machine, .. } => Some(machine),
        _ => None,
    });
    found.collect()
}

fn way(machine: &Machine, name: &str) -> Open {
    let named = |way: &&bohio_app::model::Way| way.name.as_deref() == Some(name);
    let way = machine.ways.iter().find(named).expect(name);
    way.open.clone().expect("it opens")
}

fn trusted(machine: String, id: String) -> Trusted {
    Trusted::new(machine, "bohio", id, Timestamp::from_unix(0, 0).unwrap())
}

#[test]
fn what_another_app_shares_is_found_until_it_is_not_shared_any_more() {
    let (server, screen) = (FakeSsh::start(), FakeVnc::start());
    let (hut, me) = (App::new(), App::new());
    keep(&hut, Record::Connection(ssh("box", &server)));
    keep(
        &hut,
        Record::Connection(connection("wall", "vnc", &screen.address)),
    );
    let (address, _) = shares(&hut, &me, Some("box"), "operator");
    let (_, wall) = shares(&hut, &me, Some("wall"), "viewer");
    source(&me, &address);

    let id = me.core.search_saved("hut", true).expect("it looks");
    let events = heard(&me, id, |event| matches!(event, Event::Looked { .. }));
    assert_eq!(questions(&events), 1, "whether it is the one: {events:?}");
    let found: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            Event::Found { machine, .. } => Some(machine),
            _ => None,
        })
        .collect();
    let said: Vec<_> = found
        .iter()
        .map(|it| {
            let ways: Vec<_> = it
                .ways
                .iter()
                .map(|way| way.name.clone().unwrap())
                .collect();
            (it.name.as_str(), it.tags.clone(), ways)
        })
        .collect();
    let row = |name, kind: &str, way: &str| (name, vec![kind.to_owned()], vec![way.to_owned()]);
    assert_eq!(
        said,
        [
            row("The box", "ssh", "Terminal"),
            row("The wall", "vnc", "Screen")
        ]
    );
    assert_eq!(found[0].ways[0].address, format!("{address}#box"));

    hut.core
        .collection()
        .unwrap()
        .unshare(&wall)
        .expect("taken back");
    heard(
        &me,
        id,
        |event| matches!(event, Event::Gone { id, .. } if id == "wall"),
    );
    me.core.stop_search(id);
    heard(&me, id, |event| matches!(event, Event::Ended { .. }));
}

#[test]
fn a_terminal_is_opened_through_it_and_kept() {
    let server = FakeSsh::start();
    let (hut, me) = (App::new(), App::new());
    keep(&hut, Record::Connection(ssh("box", &server)));
    let (address, _) = shares(&hut, &me, None, "operator");
    let open = way(&finds(&me, &address)[0], "Terminal");

    let ((), told) = attended(&hut, Some(PASSWORD), || {
        let mut it = me.begin(open.clone());
        it.until("it asks", |heard| !heard.asked.is_empty());
        let question = &it.heard.asked[0].1;
        let shown = question.identity.as_ref().expect("who it is");
        assert_eq!(shown.machine, format!("{address}#box"));
        let detail = question.detail.as_deref().expect("who says so");
        assert!(
            detail.contains("The box") && detail.contains("sees what is done"),
            "{detail}"
        );
        it.trust(true);
        it.until("it opens", |heard| heard.opened);
        it.type_in("there");
        it.until("it answers", |heard| heard.output.contains("said there"));
        it.session.end();
        it.ended();
    });
    assert_eq!(questions(&told), 2, "its key and its password: {told:?}");

    // Kept, it opens again and nobody is asked, here or there.
    let kept = me.core.connection_of(&open).expect("it can be kept");
    let id = kept.id.clone();
    assert_eq!(kept.path.as_deref(), Some("#box"));
    keep(&me, Record::Connection(kept));
    let ((), told) = attended(&hut, None, || {
        let mut it = me.hears(me.core.open_saved(&id).expect("it begins"));
        it.until("it opens", |heard| heard.opened);
        assert!(it.heard.asked.is_empty());
        it.session.end();
        it.ended();
    });
    assert_eq!(questions(&told), 0, "{told:?}");
}

#[test]
fn a_screen_is_seen_through_it() {
    let machine = FakeVnc::start();
    let (hut, me) = (App::new(), App::new());
    keep(
        &hut,
        Record::Connection(connection("wall", "vnc", &machine.address)),
    );
    let (address, _) = shares(&hut, &me, None, "viewer");
    let open = way(&finds(&me, &address)[0], "Screen");
    attended(&hut, Some("any"), || {
        let mut it = me.begin(open);
        it.until("it asks", |heard| !heard.asked.is_empty());
        it.trust(false);
        let whole = (u32::from(WIDTH), u32::from(HEIGHT));
        it.until("its picture", |heard| heard.size == whole);
        assert!(!it.heard.controls, "it is only looked at");
    });
}

#[test]
fn a_node_behind_it_is_known_by_its_own_id_and_no_other_takes_its_place() {
    let (node, next) = (TestNode::tcp(), TestNode::tcp());
    let (hut, me) = (App::new(), App::new());
    keep(
        &hut,
        Record::Connection(connection("far", "bohio", &node.address())),
    );
    for each in [&node, &next] {
        let known = trusted(format!("tcp://{}", each.address()), each.id.to_string());
        hut.core.collection().unwrap().trust(&known).expect("kept");
        each.admit(&me, [Permission::Info, Permission::Shell]);
    }
    let (address, _) = shares(&hut, &me, None, "operator");
    let machine = &finds(&me, &address)[0];
    let names: Vec<_> = machine.ways.iter().map(|way| way.name.as_deref()).collect();
    assert_eq!(
        names,
        [Some("Terminal"), Some("Screen")],
        "only the node knows"
    );
    let mut open = way(machine, "Terminal");
    open.surface = terminal();

    let mut it = me.begin(open.clone());
    it.until("it asks", |heard| !heard.asked.is_empty());
    let question = &it.heard.asked[0].1;
    assert_eq!(
        question.identity.as_ref().unwrap().fingerprint,
        node.id.to_string()
    );
    assert!(question.detail.as_deref().unwrap().contains("cannot see"));
    it.trust(true);
    it.until("it opens", |heard| heard.opened);
    assert_eq!(it.heard.node, Some(node.id.to_string()));
    it.type_in(SAY);
    it.until("it answers", |heard| heard.output.contains(NEEDLE));
    it.session.end();
    it.ended();

    let collection = hut.core.collection().unwrap();
    let revision = collection.contents().unwrap().records[0].revision;
    let moved = Record::Connection(connection("far", "bohio", &next.address()));
    collection.save(&moved, Some(revision)).expect("changed");
    let mut it = me.begin(open);
    let (ending, words) = it.ended();
    assert_eq!(ending, Ending::NotTrusted);
    assert!(words.contains("another key") && !it.heard.opened, "{words}");
}

#[test]
fn what_cannot_be_opened_says_why() {
    let server = FakeSsh::start();
    let (hut, me) = (App::new(), App::new());
    keep(&hut, Record::Connection(ssh("box", &server)));
    let (address, _) = shares(&hut, &me, None, "operator");
    let id = hut.core.client_id().to_string();
    let ends = |open: Open| me.begin(open).ended();

    let open = Open::new(format!("{address}#none"), terminal()).node(&id);
    let (ending, words) = ends(open);
    assert_eq!(ending, Ending::Refused);
    assert!(words.contains("no such machine"), "{words}");

    // A person who does not know the machine.
    let mut it = me.begin(Open::new(format!("{address}#box"), terminal()).node(&id));
    it.until("it asks", |heard| !heard.asked.is_empty());
    let number = it.heard.asked[0].0;
    it.session
        .answer(number, bohio_app::model::Reply::declined())
        .expect("it waits");
    assert_eq!(it.ended().0, Ending::NotTrusted);
    assert!(server.tried.lock().unwrap().is_empty());

    // An app that is not let in is told how to be.
    let stranger = App::new();
    source(&stranger, &address);
    let search = stranger.core.search_saved("hut", false).expect("it looks");
    let events = heard(&stranger, search, |event| {
        matches!(event, Event::Ended { .. })
    });
    let Some(Event::Ended { ending, words, .. }) = events.last() else {
        panic!("{events:?}");
    };
    assert_eq!(*ending, Ending::Refused);
    assert!(words.contains("Sharing"), "{words}");
    let mut wrong = Source::default();
    wrong.id = "one".to_owned();
    wrong.name = "One".to_owned();
    wrong.provider = "bohio".to_owned();
    let one = format!("{address}#box");
    wrong
        .options
        .insert("address".to_owned(), one.as_str().into());
    keep(&stranger, Record::Source(wrong));
    assert!(stranger.core.search_saved("one", false).is_err());
}

#[test]
fn what_is_reached_through_another_app_is_not_passed_on() {
    let server = FakeSsh::start();
    let (hut, me, third) = (App::new(), App::new(), App::new());
    keep(&hut, Record::Connection(ssh("box", &server)));
    let (address, _) = shares(&hut, &me, None, "operator");
    let node = hut.core.client_id().to_string();
    me.core
        .collection()
        .unwrap()
        .trust(&trusted(address.clone(), node.clone()))
        .expect("kept");
    let open = Open::new(format!("{address}#box"), Surface::Desktop { display: None }).node(node);
    let kept: Connection = me.core.connection_of(&open).expect("kept");
    keep(&me, Record::Connection(kept));
    let (through, _) = shares(&me, &third, None, "admin");
    assert_eq!(finds(&third, &through), []);
}
