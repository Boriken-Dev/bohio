//! What the collection keeps, refuses and gives back.

use bohio_app_collection::{
    Choices, Collection, Connection, Error, Folder, Guest, Host, Kind, Opening, Record, Share,
    Shelf, Trusted,
};
use coqui_db::Location;
use guatiao::{Timestamp, Value};

fn empty() -> Collection {
    Collection::open(Location::memory()).expect("a collection in memory")
}

fn folder(id: &str, parent: Option<&str>) -> Record {
    let mut row = Folder::default();
    row.id = id.to_owned();
    row.name = id.to_uppercase();
    row.parent = parent.map(str::to_owned);
    Record::Folder(row)
}

fn host(id: &str, address: &str, parent: Option<&str>) -> Record {
    let mut row = Host::default();
    row.id = id.to_owned();
    row.name = id.to_uppercase();
    row.address = Some(address.to_owned());
    row.parent = parent.map(str::to_owned);
    Record::Host(row)
}

fn connection(id: &str, parent: Option<&str>) -> Connection {
    let mut row = Connection::default();
    row.id = id.to_owned();
    row.name = id.to_uppercase();
    row.scheme = "ssh".to_owned();
    row.parent = parent.map(str::to_owned);
    row
}

fn keep(collection: &Collection, records: &[Record]) {
    for record in records {
        collection.save(record, None).expect("it is kept");
    }
}

fn shelf(collection: &Collection) -> Shelf {
    collection.contents().expect("it reads").into()
}

#[test]
fn a_record_comes_back_as_it_was() {
    let collection = empty();
    let mut row = connection("c", None);
    row.port = Some(2222);
    row.tags = vec!["lab".to_owned(), "linux".to_owned()];
    row.username = Some(String::new());
    row.secrets
        .insert("password".to_owned(), "vault:lab/root".to_owned());
    row.options.insert("agent".to_owned(), Value::from(true));
    row.options.insert("keepalive".to_owned(), Value::from(30));
    keep(&collection, &[Record::Connection(row.clone())]);

    let contents = collection.contents().expect("it reads");
    assert_eq!(contents.records.len(), 1);
    assert_eq!(contents.records[0].record, Record::Connection(row));
}

#[test]
fn a_change_to_what_somebody_else_changed_is_refused() {
    let folder_ = tempfile::tempdir().expect("a folder");
    let file = folder_.path().join("collection.sqlite3");
    let here = Collection::open(Location::file(&file)).expect("here");
    let there = Collection::open(Location::file(&file)).expect("there");

    let first = here.save(&folder("f", None), None).expect("new");
    let before = here.changes().expect("a number");
    let mut row = Folder::default();
    row.id = "f".to_owned();
    row.name = "theirs".to_owned();
    there
        .save(&Record::Folder(row), Some(first))
        .expect("their change");

    assert!(here.changes().expect("a number") > before);
    let refused = here.save(&folder("f", None), Some(first));
    assert!(matches!(refused, Err(Error::Changed)), "{refused:?}");
    assert_eq!(shelf(&here).folders["f"].name, "theirs");
}

#[test]
fn a_record_that_does_not_fit_is_refused() {
    let collection = empty();
    keep(
        &collection,
        &[
            folder("a", None),
            folder("b", Some("a")),
            host("h", "h.lan", Some("b")),
        ],
    );
    let bad = |record: &Record, revision| {
        let refused = collection.save(record, revision);
        assert!(matches!(refused, Err(Error::BadRecord(_))), "{refused:?}");
    };
    bad(&folder("", None), None);
    bad(&folder("c", Some("nowhere")), None);
    bad(&folder("c", Some("h")), None);
    bad(&host("i", "i.lan", Some("h")), None);
    bad(&Record::Connection(connection("c", Some("nowhere"))), None);
    let contents = collection.contents().expect("it reads");
    let a = contents
        .records
        .iter()
        .find(|kept| kept.record == folder("a", None))
        .expect("a");
    bad(&folder("a", Some("b")), Some(a.revision));
    bad(&folder("a", Some("a")), Some(a.revision));

    for taken in [folder("a", None), folder("h", None), host("a", "x", None)] {
        let refused = collection.save(&taken, None);
        assert!(matches!(refused, Err(Error::Taken)), "{refused:?}");
    }
}

#[test]
fn what_was_in_a_removed_record_moves_out_and_still_opens() {
    let collection = empty();
    keep(
        &collection,
        &[
            folder("a", None),
            folder("b", Some("a")),
            host("h", "h.lan", Some("b")),
            Record::Connection(connection("inherits", Some("h"))),
            Record::Connection(connection("direct", Some("b"))),
        ],
    );
    let mut own = connection("own", Some("h"));
    own.address = Some("bmc.lan".to_owned());
    keep(&collection, &[Record::Connection(own)]);

    collection.remove(Kind::Host, "h", false).expect("removed");
    let now = shelf(&collection);
    assert_eq!(
        now.connections["inherits"].address.as_deref(),
        Some("h.lan")
    );
    assert_eq!(now.connections["own"].address.as_deref(), Some("bmc.lan"));
    assert_eq!(now.connections["own"].parent.as_deref(), Some("b"));

    collection
        .remove(Kind::Folder, "b", false)
        .expect("removed");
    collection
        .remove(Kind::Folder, "a", false)
        .expect("removed");
    let now = shelf(&collection);
    assert!(now.folders.is_empty());
    assert_eq!(now.connections.len(), 3);
    assert!(now.connections.values().all(|row| row.parent.is_none()));

    let gone = collection.remove(Kind::Folder, "a", false);
    assert!(matches!(gone, Err(Error::NotThere("folder"))), "{gone:?}");
}

#[test]
fn a_folder_goes_with_all_it_holds_when_asked() {
    let collection = empty();
    keep(
        &collection,
        &[
            folder("a", None),
            folder("b", Some("a")),
            host("h", "h.lan", Some("b")),
            Record::Connection(connection("in-host", Some("h"))),
            Record::Connection(connection("in-folder", Some("a"))),
            Record::Connection(connection("elsewhere", None)),
            folder("other", None),
        ],
    );
    collection.remove(Kind::Folder, "a", true).expect("removed");
    let now = shelf(&collection);
    assert_eq!(now.folders.keys().collect::<Vec<_>>(), ["other"]);
    assert!(now.hosts.is_empty());
    assert_eq!(now.connections.keys().collect::<Vec<_>>(), ["elsewhere"]);
}

#[test]
fn only_the_newest_hundred_openings_are_remembered() {
    let collection = empty();
    let at = |second: i64| Timestamp::from_unix(1_790_000_000 + second, 0).expect("a time");
    let mut last = String::new();
    for second in 0..103 {
        let opening = Opening::new("ssh", format!("h{second}"), at(second));
        collection.opened(&opening).expect("remembered");
        last = opening.id;
    }
    collection.went(&last, "opened").expect("told");
    collection.went("unknown", "opened").expect("passed over");
    let history = collection.history().expect("it reads");
    assert_eq!(history.len(), 100);
    assert_eq!(history[0].address, "h102");
    assert_eq!(history[0].outcome.as_deref(), Some("opened"));
    assert_eq!(history[99].address, "h3");

    let mut choices = Choices::default();
    choices.keep_history = false;
    collection.choose(&choices).expect("chosen");
    assert_eq!(collection.choices().expect("it reads"), choices);
    collection
        .opened(&Opening::new("ssh", "secret", at(900)))
        .expect("passed over");
    assert_eq!(collection.history().expect("it reads"), history);
    collection.clear_history().expect("cleared");
    assert!(collection.history().expect("it reads").is_empty());
}

#[test]
fn a_trusted_machine_is_known_by_one_key_until_it_is_forgotten() {
    let collection = empty();
    let at = Timestamp::from_unix(1_790_000_000, 0).expect("a time");
    let by = |key: &str| Trusted::new("ssh://attic:22", "ssh-ed25519", key, at);
    assert_eq!(collection.trusted("ssh://attic:22").expect("read"), None);
    collection.trust(&by("sha256:1")).expect("trusted");
    collection.trust(&by("sha256:1")).expect("it is already");
    assert!(matches!(
        collection.trust(&by("sha256:2")),
        Err(Error::Changed)
    ));
    let known = collection.trusted("ssh://attic:22").expect("read");
    assert_eq!(known, Some(by("sha256:1")));
    assert_eq!(collection.all_trusted().expect("read"), [by("sha256:1")]);

    collection.forget("ssh://attic:22").expect("forgotten");
    assert!(matches!(
        collection.forget("ssh://attic:22"),
        Err(Error::NotThere(_))
    ));
    collection
        .trust(&by("sha256:2"))
        .expect("a stranger is trusted");
}

#[test]
fn what_is_shared_goes_with_its_app_and_with_what_it_shares() {
    let collection = empty();
    keep(
        &collection,
        &[
            folder("lab", None),
            host("box", "10.0.0.1", Some("lab")),
            Record::Connection(connection("c", Some("box"))),
        ],
    );
    let at = Timestamp::from_unix(7, 0).unwrap();
    let app = Guest::new("app", "The app", at);
    let early = Share::new("app", None, ["viewer"]);
    assert!(matches!(collection.share(&early), Err(Error::BadRecord(_))));
    collection.let_in(&app).expect("it is let in");
    let lost = Share::new("app", Some("nowhere".to_owned()), ["viewer"]);
    assert!(matches!(collection.share(&lost), Err(Error::BadRecord(_))));

    let of = |record: &str| Share::new("app", Some(record.to_owned()), ["exec", "shell"]);
    let (mut lab, on_box, on_c) = (of("lab"), of("box"), of("c"));
    for share in [&early, &lab, &on_box, &on_c] {
        collection.share(share).expect("it is shared");
    }
    let changes = collection.shared_changes().unwrap();
    lab.denied = true;
    collection.share(&lab).expect("it is changed");
    assert!(collection.shared_changes().unwrap() > changes);
    let shared = collection.shared().expect("it reads");
    assert_eq!(shared.guests, [app]);
    assert_eq!(shared.shares.len(), 4);
    assert!(shared.shares.contains(&lab) && shared.shares.contains(&on_c));

    collection.remove(Kind::Host, "box", true).expect("it goes");
    let left = collection.shared().unwrap().shares;
    assert_eq!(left.len(), 2, "{left:?}");
    assert!(left.contains(&early) && left.contains(&lab));
    collection.unshare(&lab.id).expect("it was shared");
    assert!(matches!(
        collection.unshare(&lab.id),
        Err(Error::NotThere(_))
    ));

    // Of a folder that goes alone, what it denied is denied on what it held, and what it allowed is not allowed there.
    keep(&collection, &[host("other", "10.0.0.2", Some("lab"))]);
    collection.share(&lab).expect("it is denied");
    let mut allowed = of("lab");
    allowed.rights = vec!["viewer".to_owned()];
    collection.share(&allowed).expect("it is shared");
    collection
        .remove(Kind::Folder, "lab", false)
        .expect("it goes");
    let left = collection.shared().unwrap().shares;
    let on_other: Vec<_> = left
        .iter()
        .filter(|share| share.record.as_deref() == Some("other"))
        .collect();
    assert!(
        matches!(on_other[..], [share] if share.denied && share.rights == lab.rights),
        "{left:?}"
    );
    let same = Record::Connection(connection("other", None));
    assert!(matches!(collection.save(&same, None), Err(Error::Taken)));
    collection.turn_away("app").expect("it was let in");
    assert_eq!(collection.shared().unwrap(), Default::default());
    assert!(matches!(
        collection.turn_away("app"),
        Err(Error::NotThere(_))
    ));
}
