//! A node that leads to other machines: the list, its news, and a link to a machine behind it, over loopback with real
//! nodes.

#![forbid(unsafe_code)]

mod support;

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use bohio::config::{GatewayConfig, LinkConfig, NodeConfig, Span};
use bohio::gateway::{Gateway, Machine, MadeFor, NoWay, Reach, Way, Why};
use bohio::node::{MemoryGrants, MemoryKeys, Node};
use bohio::policy::{Grant, Permission};
use bohio_client::connect::Connection;
use bohio_client::control::Control;
use bohio_client::dial::Address;
use bohio_client::exec::Exec;
use bohio_client::fs::Reader;
use bohio_client::gateway::{self, Change, Reached, Watch};
use bohio_client::link::Settings;
use bohio_client::routes::{NoRoute, Route, Routes, SharedMemory, To};
use bohio_client::{Error, Open};
use bohio_proto::ErrorCode;
use bohio_proto::exec::{Request, Signal, Stdin};
use bohio_proto::fs::ReadRequest;
use bohio_proto::gateway::{MAX_ENTRIES, MAX_TEXT};
use cabuya::auth::{Identity, Method};
use coqui_peer::PeerId;
use coqui_transport::Failure;
use support::embedded::{Deadline, RECHECK, Running, SLACK, WAIT, closed_port};
use support::helper;

/// The address of a TCP listener at `at`.
fn tcp(at: std::net::SocketAddr) -> Address {
    Address::parse(&format!("tcp://{at}")).expect("an address")
}

/// How a machine stands for the one peer these tests have.
#[derive(Clone)]
struct Entry {
    row: Machine,
    stands: Result<(), NoWay>,
    way: Option<Way>,
}

/// A gateway over a table that a test changes.
#[derive(Default)]
struct Table {
    state: Mutex<(u64, BTreeMap<String, Entry>)>,
    changed: Condvar,
    /// Its code panics when it is asked whether a machine is offered.
    panics: AtomicBool,
    /// A machine is withdrawn while the way to it is made.
    fickle: AtomicBool,
}

impl Table {
    fn change(&self, change: impl FnOnce(&mut BTreeMap<String, Entry>)) {
        let mut state = self.state.lock().unwrap();
        change(&mut state.1);
        state.0 += 1;
        self.changed.notify_all();
    }

    fn put(&self, row: Machine, way: Option<Way>) {
        self.change(|table| {
            let entry = Entry {
                row: row.clone(),
                stands: Ok(()),
                way,
            };
            table.insert(row.id, entry);
        });
    }

    fn stand(&self, id: &str, stands: Result<(), NoWay>) {
        self.change(|table| table.get_mut(id).expect("a machine").stands = stands);
    }
}

impl Gateway for Table {
    fn machines(&self, _peer: &PeerId) -> Result<Vec<Machine>, String> {
        Ok(self
            .state
            .lock()
            .unwrap()
            .1
            .values()
            .filter(|entry| matches!(entry.stands, Ok(()) | Err(NoWay::Away(_))))
            .map(|entry| entry.row.clone())
            .collect())
    }

    fn offers(&self, _peer: &PeerId, id: &str) -> Result<(), NoWay> {
        assert!(!self.panics.load(Ordering::SeqCst), "as the test asked");
        let state = self.state.lock().unwrap();
        state
            .1
            .get(id)
            .map_or(Err(NoWay::Unknown), |entry| entry.stands.clone())
    }

    fn way(&self, _peer: &PeerId, id: &str) -> Result<Way, NoWay> {
        if self.fickle.load(Ordering::SeqCst) {
            self.stand(id, Err(NoWay::Withdrawn));
        }
        let state = self.state.lock().unwrap();
        let entry = state.1.get(id).ok_or(NoWay::Unknown)?;
        entry
            .way
            .clone()
            .ok_or_else(|| NoWay::Away("it sleeps".to_owned()))
    }

    fn stands(&self, peer: &PeerId, id: &str, way: &Way) -> Result<(), NoWay> {
        self.offers(peer, id)?;
        let state = self.state.lock().unwrap();
        let now = state.1.get(id).and_then(|entry| entry.way.as_ref());
        match (way, now) {
            (Way::Here(before), Some(Way::Here(now))) if !Arc::ptr_eq(before, now) => {
                Err(NoWay::Moved)
            }
            _ => Ok(()),
        }
    }

    fn changed(&self, seen: u64, limit: Duration) -> u64 {
        let state = self.state.lock().unwrap();
        self.changed
            .wait_timeout_while(state, limit, |state| state.0 == seen)
            .unwrap()
            .0
            .0
    }
}

struct Test {
    _deadline: Deadline,
    gateway: Running,
    table: Arc<Table>,
    identity: Identity,
    link: Arc<Connection>,
}

fn config() -> NodeConfig {
    NodeConfig {
        link: LinkConfig {
            recheck: Span(RECHECK),
            ..LinkConfig::default()
        },
        ..NodeConfig::default()
    }
}

/// A gateway with an empty table, and a peer that holds `machines` and nothing else on it.
fn begun_with(config: NodeConfig) -> Test {
    let deadline = Deadline::start();
    let table = Arc::new(Table::default());
    let gateway = Running::with_built(config, |node| {
        node.with_gateway(Arc::clone(&table) as Arc<dyn Gateway>)
    });
    let identity = gateway.peer(Grant::allowing([Permission::Machines]));
    let link = Arc::new(gateway.link_as(&identity, gateway.address));
    Test {
        _deadline: deadline,
        gateway,
        table,
        identity,
        link,
    }
}

fn begun() -> Test {
    begun_with(config())
}

impl Test {
    fn open(&self, id: &str, known: Option<&PeerId>) -> Result<Reached, Error> {
        gateway::open(
            Arc::clone(&self.link) as Arc<dyn Open>,
            id,
            known,
            &self.identity,
            &Settings::default(),
            Some(WAIT),
        )
    }

    fn far(&self, id: &str, node: &Running) {
        let way = Way::far(tcp(node.address), node.id);
        self.table.put(Machine::new(id, id), Some(way));
    }

    /// A node made in this process for the peer, which may run the helper on it.
    fn here(&self, id: &str) -> PeerId {
        let peer = self.identity.peer_id();
        let mut config = config();
        config.made_for = Some(MadeFor {
            by: self.gateway.id,
            kind: Some("ssh".to_owned()),
            os: Some("plan9".to_owned()),
            arch: None,
        });
        let node = Node::new(
            config,
            Identity::generate(Method::DEFAULT).expect("an identity"),
            Arc::new(MemoryKeys::from_iter([peer])),
            Arc::new(MemoryGrants::from_iter([(peer, runs_the_helper())])),
        )
        .expect("a node");
        let host = node.host();
        self.table
            .put(Machine::new(id, id), Some(Way::Here(Arc::new(node))));
        host
    }
}

fn runs_the_helper() -> Grant {
    Grant::allowing([Permission::Exec, Permission::Info]).with_programs([helper()])
}

fn accepted_by(node: &Running, identity: &Identity, grant: Grant) {
    node.keys.accept(identity.peer_id());
    node.grants.set(identity.peer_id(), grant);
}

fn echoed(link: &dyn Open, word: &str) -> String {
    let done = Exec::start(
        link,
        &Request::argv([helper(), "echo".to_owned(), word.to_owned()]),
    )
    .expect("the stream opens")
    .wait(Some(WAIT))
    .expect("the program ends");
    String::from_utf8_lossy(&done.stdout).trim().to_owned()
}

fn code(error: &Error) -> Option<ErrorCode> {
    match error {
        Error::Remote(body) => Some(body.code),
        _ => None,
    }
}

/// Waits until `link` is down, for as long as a machine withdrawn may take.
fn ends(link: &Connection) {
    let from = Instant::now();
    while link.is_up() {
        assert!(from.elapsed() < RECHECK * 2 + SLACK, "the link stayed");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Tries until a place that was held is given back.
fn once_free<T>(mut attempt: impl FnMut() -> Result<T, Error>) -> T {
    let from = Instant::now();
    loop {
        match attempt() {
            Ok(done) => return done,
            Err(error) => assert_eq!(code(&error), Some(ErrorCode::Busy), "{error:?}"),
        }
        assert!(
            from.elapsed() < RECHECK * 2 + SLACK,
            "the place was not given back"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn next(watch: &Watch) -> Change {
    watch
        .next(Some(WAIT))
        .expect("news")
        .expect("the list goes on")
}

#[test]
fn a_real_node_and_a_made_one_are_listed_opened_and_used_alike() {
    let test = begun();
    let far = Running::with_node(config());
    accepted_by(&far, &test.identity, runs_the_helper());
    test.far("far", &far);
    let made = test.here("made");

    let listing = gateway::list(&*test.link, Some(WAIT)).expect("a list");
    let ids: Vec<&str> = listing.machines.iter().map(|row| row.id.as_str()).collect();
    assert_eq!((ids, listing.untold), (vec!["far", "made"], 0));

    for (id, node, is_made) in [("far", far.id, false), ("made", made, true)] {
        let reached = test.open(id, Some(&node)).expect("the machine opens");
        assert_eq!((reached.link.host(), reached.made), (node, is_made));
        assert_eq!(echoed(&reached.link, id), id);
        let info = Control::open(&reached.link)
            .and_then(|control| control.info(Some(WAIT)))
            .expect("info");
        assert_eq!(info.host_id, Some(node.to_string()));
        let vouched = info.vouched.map(|word| (word.by, word.kind));
        if is_made {
            assert_eq!(
                vouched,
                Some((test.gateway.id.to_string(), Some("ssh".to_owned())))
            );
            assert_eq!((info.os.as_str(), info.arch.as_str()), ("plan9", ""));
            // What is said of the machine is not what this computer has.
            assert!(info.shells.is_empty(), "{:?}", info.shells);
            let files = &info.filesystem;
            assert_eq!(files.separator, "/");
            assert!(files.unix_modes && files.case_sensitive && !files.windows_attributes);
            assert_eq!(info.exec.signals, Signal::ALL);
            assert_eq!(info.shell.signals, Signal::ALL);
        } else {
            assert_eq!(vouched, None);
            assert_eq!(info.os, std::env::consts::OS);
        }
    }

    // The gateway itself runs nothing for this peer.
    let refused = Exec::start(&*test.link, &Request::argv([helper(), "echo".to_owned()]))
        .expect("the stream opens")
        .wait(Some(WAIT));
    assert!(refused.is_err(), "{refused:?}");
}

#[test]
fn a_watch_tells_what_came_changed_and_left_and_why() {
    let test = begun();
    test.table.put(Machine::new("a", "a"), None);
    test.table.put(Machine::new("b", "b"), None);
    let watch = Watch::start(&*test.link).expect("a watch");
    let first = [next(&watch), next(&watch), next(&watch)];
    assert!(
        matches!(&first, [Change::Machine(a), Change::Machine(b), Change::Complete { untold: 0 }]
            if a.id == "a" && b.id == "b"),
        "{first:?}"
    );

    let mut row = Machine::new("a", "renamed");
    row.reach = Reach::Up;
    test.table.put(row.clone(), None);
    assert_eq!(next(&watch), Change::Machine(Box::new(row)));

    test.table.stand("a", Err(NoWay::Withdrawn));
    test.table.stand("b", Err(NoWay::Gone));
    for (id, why) in [("a", Why::Withdrawn), ("b", Why::Gone)] {
        match next(&watch) {
            Change::Left(left) => assert_eq!((left.id.as_str(), left.why), (id, why)),
            other => panic!("{other:?}"),
        }
    }
    assert!(matches!(watch.next(Some(RECHECK * 3)), Err(Error::Timeout)));
}

#[test]
fn one_never_offered_is_as_one_that_is_not_there() {
    let test = begun();
    for (id, stands) in [
        ("secret", NoWay::Unknown),
        ("gone", NoWay::Gone),
        ("taken", NoWay::Withdrawn),
    ] {
        test.table.put(Machine::new(id, id), None);
        test.table.stand(id, Err(stands));
    }
    test.table.put(Machine::new("asleep", "asleep"), None);
    let ask = |id: &str| test.open(id, None).expect_err("no way");
    assert_eq!(ask("secret"), ask("no such"));
    assert_eq!(ask("secret"), ask(""));
    assert_eq!(code(&ask("secret")), Some(ErrorCode::NotFound));
    assert_eq!(code(&ask("gone")), Some(ErrorCode::NotFound));
    assert_eq!(code(&ask("taken")), Some(ErrorCode::Denied));
    assert_eq!(code(&ask("asleep")), Some(ErrorCode::Unreachable));

    let way = Way::far(tcp(([127, 0, 0, 1], closed_port()).into()), test.gateway.id);
    test.table.put(Machine::new("off", "off"), Some(way));
    assert_eq!(code(&ask("off")), Some(ErrorCode::Unreachable));
    let rows = gateway::list(&*test.link, Some(WAIT)).expect("a list");
    let ids: Vec<&str> = rows.machines.iter().map(|row| row.id.as_str()).collect();
    assert_eq!(ids, ["asleep", "off"]);
}

#[test]
fn a_machine_withdrawn_ends_the_link_to_it_and_no_other() {
    let test = begun();
    test.here("kept");
    test.here("taken");
    let kept = test.open("kept", None).expect("a link").link;
    let taken = test.open("taken", None).expect("a link").link;
    assert_eq!(echoed(&taken, "before"), "before");

    // One that does not answer for a while keeps the links it has.
    test.table
        .stand("kept", Err(NoWay::Away("no answer".to_owned())));
    test.table.stand("taken", Err(NoWay::Withdrawn));
    ends(&taken);
    test.table.stand("kept", Ok(()));
    assert_eq!(echoed(&kept, "after"), "after");
    assert!(test.link.is_up());

    // For longer, nobody knows whether it is offered still.
    test.table
        .stand("kept", Err(NoWay::Away("no answer".to_owned())));
    let from = Instant::now();
    while kept.is_up() {
        assert!(from.elapsed() < RECHECK * 8 + SLACK, "the link stayed");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_machine_with_another_behind_it_ends_the_link_and_opens_again() {
    let test = begun();
    let before = test.here("box");
    let link = test.open("box", None).expect("a link").link;
    let now = test.here("box");
    ends(&link);
    let again = test.open("box", None).expect("it is still offered").link;
    assert_eq!((link.host(), again.host()), (before, now));
}

#[test]
fn another_node_than_the_known_one_is_told_and_gets_nothing() {
    let test = begun();
    let before = test.here("box");
    let now = test.here("box");
    assert_eq!(
        test.open("box", Some(&before)).expect_err("another node"),
        Error::OtherKey {
            known: before.to_string(),
            found: now.to_string(),
        }
    );

    // A gateway that names one node and leads to another gives no link either.
    let (named, other) = (Running::with_node(config()), Running::with_node(config()));
    accepted_by(&other, &test.identity, runs_the_helper());
    let way = Way::far(tcp(other.address), named.id);
    test.table
        .put(Machine::new("swapped", "swapped"), Some(way));
    assert_eq!(
        test.open("swapped", None).expect_err("it is not that node"),
        Error::OtherKey {
            known: named.id.to_string(),
            found: other.id.to_string(),
        }
    );
}

#[test]
fn the_far_nodes_refusal_is_not_the_gateways() {
    let test = begun();
    let far = Running::with_node(config());
    test.far("far", &far);
    let error = test
        .open("far", None)
        .expect_err("the far node knows no such key");
    assert_eq!(code(&error), None, "no answer of the gateway: {error:?}");
    accepted_by(&far, &test.identity, runs_the_helper());
    let reached = test.open("far", None).expect("granted there");
    assert_eq!(echoed(&reached.link, "granted"), "granted");
}

#[test]
fn a_peer_without_the_permission_and_a_node_without_machines_are_refused() {
    let test = begun();
    test.here("box");
    let other = test.gateway.peer(Grant::allowing([Permission::Info]));
    let link = Arc::new(test.gateway.link_as(&other, test.gateway.address));
    assert_eq!(
        gateway::list(&*link, Some(WAIT)).expect_err("not granted"),
        Error::Transport(Failure::Permission)
    );
    let refused = gateway::open(link, "box", None, &other, &Settings::default(), Some(WAIT));
    assert!(
        matches!(&refused, Err(Error::Remote(body))
            if body.code == ErrorCode::Denied && body.message.contains("`machines`")),
        "{refused:?}"
    );

    let plain = Running::with_node(config());
    let (link, _) = plain.link(Grant::allowing([Permission::Machines]));
    let error = gateway::list(&link, Some(WAIT)).expect_err("it leads nowhere");
    assert_eq!(code(&error), Some(ErrorCode::Unsupported));
}

#[test]
fn the_bounds_hold_and_are_told() {
    let mut config = config();
    config.gateway = GatewayConfig {
        max_machines: 3,
        max_links_per_peer: 1,
        max_lists_per_peer: 1,
        ..GatewayConfig::default()
    };
    let test = begun_with(config);
    for id in ["a", "b", "c", "d", "e"] {
        test.here(id);
    }
    let listing = gateway::list(&*test.link, Some(WAIT)).expect("a list");
    assert_eq!((listing.machines.len(), listing.untold), (3, 2));

    let held = test.open("a", None).expect("a link");
    let error = test.open("b", None).expect_err("one at a time");
    assert_eq!(code(&error), Some(ErrorCode::Busy));
    drop(held);
    drop(once_free(|| test.open("b", None)));

    let watch = Watch::start(&*test.link).expect("a watch");
    let _ = next(&watch);
    let error = gateway::list(&*test.link, Some(WAIT)).expect_err("one list at a time");
    assert_eq!(code(&error), Some(ErrorCode::Busy));
}

#[test]
fn a_large_output_crosses_both_kinds_whole() {
    let test = begun();
    let far = Running::with_node(config());
    let dir = tempfile::tempdir().expect("a folder");
    let grant = Grant::allowing([Permission::FsRead]).with_fs_roots([dir.path()]);
    accepted_by(&far, &test.identity, grant);
    test.far("far", &far);
    let bytes: Vec<u8> = (0..3_000_000_u32).map(|at| (at % 251) as u8).collect();
    let file = dir.path().join("large");
    std::fs::write(&file, &bytes).expect("written");
    let reached = test.open("far", None).expect("a link");
    let request = ReadRequest::whole(file.to_string_lossy());
    let read = Reader::start(&reached.link, &request, Some(WAIT))
        .and_then(|reader| reader.read_to_end(Some(WAIT)))
        .expect("read");
    assert!(read == bytes, "{} of {}", read.len(), bytes.len());
}

#[test]
fn much_goes_both_ways_at_once_through_both_kinds() {
    let test = begun();
    let far = Running::with_node(config());
    accepted_by(&far, &test.identity, runs_the_helper());
    test.far("far", &far);
    test.here("made");
    // One stream's window hardly fills the queues on the way; several do, in both directions.
    let bytes: Vec<u8> = (0..12_000_000_u32).map(|at| (at % 251) as u8).collect();
    for id in ["far", "made"] {
        let reached = test.open(id, None).expect("a link");
        let mut request = Request::argv([helper(), "cat".to_owned()]);
        request.stdin = Stdin::Open;
        let programs: Vec<Exec> = (0..6)
            .map(|_| Exec::start(&reached.link, &request).expect("the stream opens"))
            .collect();
        std::thread::scope(|scope| {
            for program in &programs {
                let bytes = &bytes;
                scope.spawn(move || {
                    for part in bytes.chunks(60_000) {
                        program.write_stdin(part).expect("written");
                    }
                    program.finish_stdin().expect("finished");
                });
                scope.spawn(move || {
                    let done = program.wait(Some(WAIT * 2)).expect("the program ends");
                    assert!(done.stdout == *bytes, "{id}: {}", done.stdout.len());
                });
            }
        });
        assert_eq!(echoed(&reached.link, "still"), "still");
    }
}

#[test]
fn a_list_whose_peer_left_ends_while_machines_change() {
    let mut config = config();
    config.gateway.max_lists_per_peer = 1;
    let test = begun_with(config);
    test.table.put(Machine::new("a", "a"), None);
    test.table.put(Machine::new("hidden", "hidden"), None);
    let is_done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        // Nothing of it is told to this peer.
        scope.spawn(|| {
            while !is_done.load(Ordering::SeqCst) {
                test.table.stand("hidden", Err(NoWay::Unknown));
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        let watch = Watch::start(&*test.link).expect("a watch");
        let _ = next(&watch);
        drop(watch);
        let listed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            once_free(|| gateway::list(&*test.link, Some(WAIT)))
        }));
        is_done.store(true, Ordering::SeqCst);
        assert_eq!(listed.expect("a list").machines.len(), 1);
    });
}

#[test]
fn rows_as_large_as_they_may_be_all_arrive() {
    let test = begun();
    // A little over every bound: all rows are in memory at once, twice.
    let (text, entries) = (MAX_TEXT + 100, MAX_ENTRIES + 10);
    test.table.change(|table| {
        for at in 0..200 {
            let mut row = Machine::new(format!("m{at:03}"), "n".repeat(text));
            row.group = vec!["g".repeat(text); entries];
            row.acts = vec!["a".repeat(text); entries];
            row.reason = Some("r".repeat(text));
            let entry = Entry {
                row: row.clone(),
                stands: Ok(()),
                way: None,
            };
            table.insert(row.id, entry);
        }
    });
    let listing = gateway::list(&*test.link, Some(WAIT)).expect("a list");
    assert_eq!((listing.machines.len(), listing.untold), (200, 0));
    let sent = Machine::clone(&test.table.state.lock().unwrap().1["m007"].row);
    assert_eq!(listing.machines[7], sent.bounded());
}

#[test]
fn a_list_too_long_for_a_client_is_told_as_far_as_it_goes() {
    let test = begun();
    test.table.change(|table| {
        for at in 0..300 {
            let mut row = Machine::new(format!("m{at:03}"), "n");
            row.group = vec!["g".repeat(512); 64];
            row.acts = vec!["a".repeat(512); 64];
            let entry = Entry {
                row: row.clone(),
                stands: Ok(()),
                way: None,
            };
            table.insert(row.id, entry);
        }
    });
    let listing = gateway::list(&*test.link, Some(WAIT)).expect("a list");
    assert!(listing.untold > 0 && listing.machines.len() > 200);
    assert_eq!(listing.machines.len() as u64 + listing.untold, 300);
}

#[test]
fn a_gateway_that_names_itself_is_refused() {
    let test = begun();
    test.far("lab", &test.gateway);
    for known in [None, Some(test.gateway.id)] {
        let refused = test.open("lab", known.as_ref());
        assert!(matches!(refused, Err(Error::GatewayItself)), "{refused:?}");
    }
}

#[test]
fn machines_told_stay_when_there_are_too_many_and_the_rest_is_counted_again() {
    let mut config = config();
    config.gateway.max_machines = 2;
    let test = begun_with(config);
    test.table.put(Machine::new("m", "m"), None);
    test.table.put(Machine::new("n", "n"), None);
    let watch = Watch::start(&*test.link).expect("a watch");
    let first = [next(&watch), next(&watch), next(&watch)];
    assert!(
        matches!(first[2], Change::Complete { untold: 0 }),
        "{first:?}"
    );
    // Before them in the order, and one too many.
    test.table.put(Machine::new("a", "a"), None);
    assert!(matches!(next(&watch), Change::Complete { untold: 1 }));
    test.table.stand("m", Err(NoWay::Gone));
    let after = [next(&watch), next(&watch), next(&watch)];
    assert!(
        matches!(&after, [Change::Left(left), Change::Machine(row), Change::Complete { untold: 0 }]
            if left.id == "m" && row.id == "a"),
        "{after:?}"
    );
}

#[test]
fn a_panic_of_the_application_ends_what_it_was_asked_for_and_holds_no_place() {
    let mut config = config();
    config.gateway.max_links_per_peer = 1;
    let test = begun_with(config);
    test.here("box");
    let held = test.open("box", None).expect("a link").link;
    test.table.panics.store(true, Ordering::SeqCst);
    ends(&held);
    let error = test.open("box", None).expect_err("it panics");
    assert_eq!(code(&error), Some(ErrorCode::Internal));
    test.table.panics.store(false, Ordering::SeqCst);
    let again = once_free(|| test.open("box", None));
    assert_eq!(echoed(&again.link, "again"), "again");
    assert!(test.link.is_up());
}

#[test]
fn places_are_given_back_and_counted_over_peers_and_per_machine() {
    let mut config = config();
    config.gateway.max_links = 2;
    config.gateway.max_links_per_machine = 1;
    let test = begun_with(config);
    let off = Way::far(tcp(([127, 0, 0, 1], closed_port()).into()), test.gateway.id);
    test.table.put(Machine::new("off", "off"), Some(off));
    for _ in 0..3 {
        let error = test.open("off", None).expect_err("nothing listens");
        assert_eq!(code(&error), Some(ErrorCode::Unreachable));
    }
    for id in ["a", "b", "c"] {
        test.here(id);
    }
    let first = test.open("a", None).expect("a link");
    let error = test.open("a", None).expect_err("one to that machine");
    assert_eq!(code(&error), Some(ErrorCode::Busy));
    let _second = test.open("b", None).expect("another machine");

    let other = test.gateway.peer(Grant::allowing([Permission::Machines]));
    let far = Running::with_node(self::config());
    accepted_by(&far, &other, runs_the_helper());
    test.far("far", &far);
    let link = Arc::new(test.gateway.link_as(&other, test.gateway.address));
    let open = || {
        gateway::open(
            Arc::clone(&link) as Arc<dyn Open>,
            "far",
            None,
            &other,
            &Settings::default(),
            Some(WAIT),
        )
    };
    assert_eq!(
        code(&open().expect_err("two are open")),
        Some(ErrorCode::Busy)
    );
    drop(first);
    assert_eq!(echoed(&once_free(open).link, "free"), "free");
}

#[test]
fn the_permission_taken_back_ends_a_list_and_a_link() {
    let test = begun();
    test.here("box");
    let watch = Watch::start(&*test.link).expect("a watch");
    let _ = (next(&watch), next(&watch));
    let reached = test.open("box", None).expect("a link");
    test.gateway
        .grants
        .set(test.identity.peer_id(), Grant::allowing([Permission::Info]));
    ends(&reached.link);
    assert!(!matches!(
        watch.next(Some(RECHECK * 2 + SLACK)),
        Ok(Some(_)) | Err(Error::Timeout)
    ));
}

#[test]
fn a_machine_withdrawn_while_it_is_reached_is_not_opened() {
    let test = begun();
    test.here("box");
    test.table.fickle.store(true, Ordering::SeqCst);
    let error = test.open("box", None).expect_err("withdrawn meanwhile");
    assert_eq!(code(&error), Some(ErrorCode::Denied));
}

#[test]
fn a_made_node_serves_only_the_peer_its_machine_was_opened_for() {
    let test = begun();
    let other = Identity::generate(Method::DEFAULT).expect("an identity");
    let keys = [test.identity.peer_id(), other.peer_id()];
    let node = Node::new(
        config(),
        Identity::generate(Method::DEFAULT).expect("an identity"),
        Arc::new(MemoryKeys::from_iter(keys)),
        Arc::new(MemoryGrants::from_iter(
            keys.map(|key| (key, runs_the_helper())),
        )),
    )
    .expect("a node");
    test.table
        .put(Machine::new("box", "box"), Some(Way::Here(Arc::new(node))));
    assert!(test.open("box", None).is_ok());
    let refused = gateway::open(
        Arc::clone(&test.link) as Arc<dyn Open>,
        "box",
        None,
        &other,
        &Settings::default(),
        Some(WAIT),
    );
    assert!(refused.is_err(), "{refused:?}");
}

/// The routes to one far machine over two gateways, which one peer has.
struct Doubled {
    first: Test,
    second: Arc<Connection>,
    /// Serves as long as the test runs.
    _second_gateway: Running,
    second_table: Arc<Table>,
    far: Running,
}

fn doubled() -> Doubled {
    let first = begun();
    let far = Running::with_node(config());
    accepted_by(&far, &first.identity, runs_the_helper());
    first.far("box", &far);
    let second_table = Arc::new(Table::default());
    let gateway = Running::with_built(config(), |node| {
        node.with_gateway(Arc::clone(&second_table) as Arc<dyn Gateway>)
    });
    accepted_by(
        &gateway,
        &first.identity,
        Grant::allowing([Permission::Machines]),
    );
    let way = Way::far(tcp(far.address), far.id);
    second_table.put(Machine::new("other-name", "box"), Some(way));
    let second = Arc::new(gateway.link_as(&first.identity, gateway.address));
    Doubled {
        first,
        second,
        _second_gateway: gateway,
        second_table,
        far,
    }
}

impl Doubled {
    fn routes(&self) -> [Route; 2] {
        let to = |link: &Arc<Connection>, id: &str| To::Machine {
            link: Arc::clone(link) as Arc<dyn Open>,
            id: id.to_owned(),
        };
        [
            Route::new("first", to(&self.first.link, "box")),
            Route::new("second", to(&self.second, "other-name")),
        ]
    }

    fn open(
        &self,
        routes: &[Route],
        memory: &SharedMemory,
    ) -> Result<bohio_client::routes::Arrived, NoRoute> {
        Routes::new("box", routes, memory).open(
            Some(&self.far.id),
            &self.first.identity,
            &Settings::default(),
            Some(WAIT),
        )
    }
}

#[test]
fn equal_routes_take_turns_and_the_preferred_one_goes_first() {
    let test = doubled();
    let memory = SharedMemory::new();
    let mut routes = test.routes();
    let mut taken = Vec::new();
    for _ in 0..3 {
        let arrived = test.open(&routes, &memory).expect("both lead there");
        assert_eq!(echoed(&arrived.link, "routed"), "routed");
        taken.push(arrived.route);
    }
    assert_eq!(taken, ["first", "second", "first"]);
    routes[0].priority = 1;
    for _ in 0..2 {
        assert_eq!(test.open(&routes, &memory).expect("a link").route, "first");
    }
}

#[test]
fn a_route_that_fails_or_is_away_is_passed_over_and_told() {
    let test = doubled();
    let memory = SharedMemory::new();
    let mut routes = test.routes();
    routes[0].priority = 1;
    test.first
        .table
        .stand("box", Err(NoWay::Away("it sleeps".to_owned())));
    let arrived = test.open(&routes, &memory).expect("the second leads there");
    assert_eq!(arrived.route, "second");
    assert_eq!(arrived.failed[0].0, "first");
    assert_eq!(
        code(&arrived.failed[0].1),
        Some(ErrorCode::Unreachable),
        "the gateway said why"
    );

    // The machine's own address is a route like the others.
    let direct = Route::new(
        "direct",
        To::direct(
            tcp(test.far.address),
            Settings::default().opening(),
            test.far.id,
        ),
    );
    routes[1].away = Some("known to be down".to_owned());
    let [first, second] = routes.clone();
    let arrived = test
        .open(&[first, second, direct], &memory)
        .expect("its own address");
    assert_eq!(arrived.route, "direct");
    assert_eq!(echoed(&arrived.link, "near"), "near");

    let Err(NoRoute::None {
        failed, skipped, ..
    }) = test.open(&routes, &memory)
    else {
        panic!("no route is left");
    };
    assert_eq!(failed.len(), 1);
    assert_eq!(
        skipped,
        [("second".to_owned(), "known to be down".to_owned())]
    );
}

#[test]
fn a_route_that_ends_at_another_node_ends_the_search() {
    let test = doubled();
    let other = Running::with_node(config());
    accepted_by(&other, &test.first.identity, runs_the_helper());
    let way = Way::far(tcp(other.address), other.id);
    test.second_table
        .put(Machine::new("other-name", "box"), Some(way));
    let mut routes = test.routes();
    routes[1].priority = 1;
    let error = test
        .open(&routes, &SharedMemory::new())
        .expect_err("a person decides about that");
    assert!(
        matches!(&error, NoRoute::OtherKey { route, .. } if route == "second"),
        "{error:?}"
    );

    // Also when the gateway names the node that is known, and when it is its own address.
    let way = Way::far(tcp(other.address), test.far.id);
    test.second_table
        .put(Machine::new("other-name", "box"), Some(way));
    let direct = To::direct(
        tcp(other.address),
        Settings::default().opening(),
        test.far.id,
    );
    let mut route = Route::new("direct", direct);
    route.priority = 2;
    for (routes, last) in [
        (routes.to_vec(), "second"),
        (vec![routes[0].clone(), route], "direct"),
    ] {
        let error = test
            .open(&routes, &SharedMemory::new())
            .expect_err("another key proved itself");
        assert!(
            matches!(&error, NoRoute::OtherKey { route, .. } if route == last),
            "{error:?}"
        );
    }
}
