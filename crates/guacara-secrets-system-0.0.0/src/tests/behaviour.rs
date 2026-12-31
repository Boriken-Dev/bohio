//! What the provider does beyond the contract: chunks, a write that stops half way, a locked store, the lock between
//! writers, its settings, and what it never lets out.

use alloc::sync::Arc;
use core::sync::atomic::{AtomicBool, Ordering};
use core::time::Duration;

use guacara_api::guatiao::{FromValue, Map, Value};
use guacara_api::testing::NoHost;
use guacara_api::{
    Answer, Field, ItemInfo, Listing, LockState, Looking, Outcome, Place, Read, Reading, Removing,
    SecretProvider, Stating, Unlocked, Unlocking, Writing, Written,
};

use super::Rig;
use super::double::{ENTRY_LIMIT, Person};
use crate::lock::ServiceLock;
use crate::{System, SystemSettings};

const SECRET: &str = "planted-secret-0451";

fn put(rig: &Rig, id: &str, fields: Vec<Field>) -> Written {
    let mut request = Writing::default();
    request.item = Some(id.to_owned());
    request.fields = fields;
    write(rig, request)
}

fn write(rig: &Rig, request: Writing) -> Written {
    Written::from_answer(&rig.system.write(request, &NoHost).expect("answers")).expect("a Written")
}

fn get(rig: &Rig, id: &str, names: &[&str]) -> Read {
    let mut request = Reading::default();
    request.item = id.to_owned();
    request.fields = names.iter().map(|name| (*name).to_owned()).collect();
    Read::from_answer(&rig.system.read(request, &NoHost).expect("answers")).expect("a Read")
}

fn look(rig: &Rig, id: &str) -> Option<ItemInfo> {
    let mut request = Looking::default();
    request.item = id.to_owned();
    rig.system.look(request, &NoHost).expect("answers").item
}

fn text(read: &Read, name: &str) -> Option<String> {
    read.fields
        .iter()
        .find(|field| field.name == name)
        .map(|field| field.value.expose().clone())
}

fn entries_of(rig: &Rig, prefix: &str) -> Vec<String> {
    rig.double
        .names()
        .into_iter()
        .filter(|name| name.starts_with(prefix))
        .collect()
}

#[test]
fn an_item_over_what_credential_manager_holds_is_cut_in_chunks_and_put_together() {
    let rig = Rig::new(true);
    let long = "x".repeat(3 * ENTRY_LIMIT + 123);
    let written = put(&rig, "big", vec![Field::new("password", long.as_str())]);
    assert_eq!(written.outcome, Outcome::Done);
    assert!(
        entries_of(&rig, "c/big/").len() >= 4,
        "the record is in several entries"
    );
    assert_eq!(
        text(&get(&rig, "big", &["password"]), "password").as_deref(),
        Some(long.as_str())
    );

    // A smaller copy takes the extra chunks away with the old copy.
    put(&rig, "big", vec![Field::new("password", "short")]);
    assert_eq!(entries_of(&rig, "c/big/").len(), 1);
    assert_eq!(
        text(&get(&rig, "big", &["password"]), "password").as_deref(),
        Some("short")
    );
}

#[test]
fn a_write_that_stops_half_way_leaves_the_old_value() {
    let rig = Rig::new(true);
    put(&rig, "keep", vec![Field::new("password", "old")]);
    let before = entries_of(&rig, "c/keep/");

    // The counter and the first chunk are written; the second chunk is where the store fails.
    rig.double.fail_writes_after(2);
    let long = "y".repeat(3 * ENTRY_LIMIT);
    let mut request = Writing::default();
    request.item = Some("keep".to_owned());
    request.fields = vec![Field::new("password", long.as_str())];
    let answer = rig.system.write(request, &NoHost).expect("answers");
    let written = Written::from_answer(&answer).expect("a Written");
    assert_eq!(written.outcome, Outcome::Unreachable);

    rig.double.fail_writes_after(usize::MAX);
    assert_eq!(
        text(&get(&rig, "keep", &["password"]), "password").as_deref(),
        Some("old"),
        "the old copy is whole"
    );
    assert_eq!(
        entries_of(&rig, "c/keep/"),
        before,
        "the copy that stopped leaves no chunk behind"
    );
}

#[test]
fn an_item_keeps_its_fields_kinds_hosts_title_and_encoding() {
    let rig = Rig::new(true);
    let mut request = Writing::default();
    request.item = Some("site".to_owned());
    request.title = Some("The site".to_owned());
    request.kind = Some("token".to_owned());
    request.hosts = Some(vec!["Example.COM".to_owned()]);
    let mut user = Field::new("username", "ana");
    user.public = true;
    let mut blob = Field::new("blob", "AAEC");
    blob.encoding = Some("base64".to_owned());
    blob.kind = Some("file".to_owned());
    request.fields = vec![user, Field::new("password", SECRET), blob];
    assert_eq!(write(&rig, request).outcome, Outcome::Done);

    let item = look(&rig, "site").expect("the item is there");
    assert_eq!(item.title.as_deref(), Some("The site"));
    assert_eq!(item.kind, "token");
    assert_eq!(item.hosts, ["Example.COM"]);
    let names: Vec<_> = item
        .fields
        .iter()
        .map(|f| (f.name.as_str(), f.kind.as_str(), f.public, f.main))
        .collect();
    assert_eq!(
        names,
        [
            ("username", "text", true, false),
            ("password", "password", false, true),
            ("blob", "file", false, false),
        ]
    );
    let read = get(&rig, "site", &["blob", "username"]);
    let blob = &read.fields[0];
    assert_eq!(blob.encoding.as_deref(), Some("base64"));
    assert_eq!(blob.value.expose(), "AAEC");
    assert!(read.fields[1].public);
}

#[test]
fn a_revision_counts_up_across_items_and_a_removed_item_never_repeats_one() {
    let rig = Rig::new(true);
    let first: u64 = put(&rig, "a", vec![Field::new("password", SECRET)])
        .revision
        .expect("a revision")
        .parse()
        .expect("a number");
    let second: u64 = put(&rig, "b", vec![Field::new("password", SECRET)])
        .revision
        .expect("a revision")
        .parse()
        .expect("a number");
    assert!(second > first);
    let mut remove = Removing::default();
    remove.item = "a".to_owned();
    assert_eq!(
        rig.system.remove(remove, &NoHost).expect("answers").outcome,
        Outcome::Done
    );
    let again: u64 = put(&rig, "a", vec![Field::new("password", SECRET)])
        .revision
        .expect("a revision")
        .parse()
        .expect("a number");
    assert!(
        again > second,
        "the counter does not go back when an item is removed"
    );
}

#[test]
fn the_counter_goes_with_the_last_item_and_a_later_item_repeats_no_revision() {
    let rig = Rig::new(true);
    put(&rig, "a", vec![Field::new("password", SECRET)]);
    let before: u64 = put(&rig, "b", vec![Field::new("password", SECRET)])
        .revision
        .and_then(|revision| revision.parse().ok())
        .expect("a revision");
    for (item, counter_stays) in [("a", true), ("b", false)] {
        let mut remove = Removing::default();
        remove.item = item.to_owned();
        assert_eq!(
            rig.system.remove(remove, &NoHost).expect("answers").outcome,
            Outcome::Done
        );
        let held = rig.double.names();
        assert_eq!(
            held.iter().any(|name| name == "n/revision"),
            counter_stays,
            "entries: {held:?}"
        );
    }
    assert!(rig.double.names().is_empty(), "nothing is left");
    // Two writes and a removal took less than two milliseconds only on a clock that stands still.
    std::thread::sleep(core::time::Duration::from_millis(5));
    let after: u64 = put(&rig, "b", vec![Field::new("password", SECRET)])
        .revision
        .and_then(|revision| revision.parse().ok())
        .expect("a revision");
    assert!(after > before);
}

#[test]
fn a_store_that_cannot_list_keeps_its_counter() {
    let rig = Rig::new(false);
    put(&rig, "a", vec![Field::new("password", SECRET)]);
    let mut remove = Removing::default();
    remove.item = "a".to_owned();
    rig.system.remove(remove, &NoHost).expect("answers");
    assert_eq!(rig.double.names(), ["n/revision"]);
}

#[test]
fn a_locked_store_answers_locked_and_says_only_a_person_can_open_it() {
    let rig = Rig::new(true);
    put(&rig, "item", vec![Field::new("password", SECRET)]);
    rig.double.lock(true);

    let state = rig
        .system
        .state(Stating::default(), &NoHost)
        .expect("state answers");
    assert_eq!(state.state, LockState::Locked);
    assert!(
        !state.takes_secret,
        "no secret of ours unlocks the system's store"
    );
    assert!(rig.system.describe().is_ok(), "describe needs no store");

    let read = get(&rig, "item", &["password"]);
    assert_eq!(read.outcome, Outcome::Locked);
    assert!(read.needs_person);
    assert!(read.fields.is_empty());
    let listed = rig
        .system
        .list(Listing::default(), &NoHost)
        .expect("answers");
    assert_eq!(listed.outcome, Outcome::Locked);
    assert!(listed.needs_person);
    let mut request = Writing::default();
    request.item = Some("item".to_owned());
    request.fields = vec![Field::new("password", "new")];
    let written = write(&rig, request);
    assert_eq!(written.outcome, Outcome::Locked);
    assert!(written.needs_person);
    let mut remove = Removing::default();
    remove.item = "item".to_owned();
    let removed = rig.system.remove(remove, &NoHost).expect("answers");
    assert_eq!(removed.outcome, Outcome::Locked);

    rig.double.lock(false);
    assert_eq!(
        text(&get(&rig, "item", &["password"]), "password").as_deref(),
        Some(SECRET),
        "what was there is there when the store opens"
    );
    let state = rig
        .system
        .state(Stating::default(), &NoHost)
        .expect("answers");
    assert_eq!(state.state, LockState::Unlocked);
}

#[test]
fn only_the_system_locks_its_store_so_lock_is_unsupported_and_unlock_asks_the_system() {
    let rig = Rig::new(true);
    let info = rig.system.describe().expect("describes");
    assert!(info.can_lock && !info.can_act && info.can_write && info.can_look && info.can_list);
    let lock = rig
        .system
        .lock(Default::default(), &NoHost)
        .expect_err("unsupported");
    assert!(guacara_api::error::is_unsupported(&lock));
    assert_eq!(unlock(&rig, false, None).outcome, Outcome::Done);
}

#[test]
fn an_entry_that_is_not_one_of_ours_is_skipped_by_a_listing_and_a_fault_when_read() {
    let rig = Rig::new(true);
    put(&rig, "good", vec![Field::new("password", SECRET)]);
    // A head another program left under this service: bytes that are no head.
    crate::vault::Vault::set(&*rig.double, "h/stranger", b"not a head").expect("kept");
    let listed = rig
        .system
        .list(Listing::default(), &NoHost)
        .expect("answers");
    assert_eq!(listed.outcome, Outcome::Done);
    let ids: Vec<_> = listed.items.iter().map(|item| item.id.as_str()).collect();
    assert_eq!(ids, ["good"]);
    let mut request = Reading::default();
    request.item = "stranger".to_owned();
    let error = rig.system.read(request, &NoHost).expect_err("a fault");
    assert!(!error.message().to_string().contains("not a head"));
}

#[test]
fn an_id_too_long_for_the_store_is_a_bad_value_and_reads_as_missing() {
    let rig = Rig::new(true);
    let long = "a".repeat(300);
    let mut request = Writing::default();
    request.item = Some(long.clone());
    request.fields = vec![Field::new("password", SECRET)];
    assert!(rig.system.write(request, &NoHost).is_err());
    assert_eq!(get(&rig, &long, &[]).outcome, Outcome::Missing);
}

#[test]
fn an_id_with_dots_and_slashes_comes_back_from_a_listing_as_it_was_written() {
    let rig = Rig::new(true);
    for id in ["a.b/c", "ünï/ç ode", "100%.x"] {
        put(&rig, id, vec![Field::new("password", SECRET)]);
    }
    let listed = rig
        .system
        .list(Listing::default(), &NoHost)
        .expect("answers");
    let mut ids: Vec<_> = listed.items.iter().map(|item| item.id.clone()).collect();
    ids.sort();
    assert_eq!(ids, ["100%.x", "a.b/c", "ünï/ç ode"]);
    for name in rig.double.names() {
        assert!(
            !name
                .rsplit('/')
                .next()
                .is_some_and(|last| last.contains('.')),
            "no part of an entry's name holds a dot: {name}"
        );
    }
}

#[test]
fn two_writers_take_turns_on_the_lock_of_a_service() {
    let rig = Rig::new(true);
    let lock = Arc::new(ServiceLock::new(&rig.dir, "guacara-test"));
    let inside = Arc::new(AtomicBool::new(false));
    let threads: Vec<_> = (0..2)
        .map(|_| {
            let (lock, inside) = (lock.clone(), inside.clone());
            std::thread::spawn(move || {
                for _ in 0..15 {
                    let held = lock.take().expect("the lock is taken");
                    assert!(
                        !inside.swap(true, Ordering::SeqCst),
                        "two writers hold the lock at once"
                    );
                    std::thread::sleep(Duration::from_millis(3));
                    inside.store(false, Ordering::SeqCst);
                    drop(held);
                }
            })
        })
        .collect();
    for thread in threads {
        thread.join().expect("a writer finished");
    }
    let file = std::fs::read_dir(&rig.dir)
        .expect("the lock directory")
        .next()
        .expect("a lock file")
        .expect("an entry");
    assert_eq!(
        file.metadata().expect("metadata").len(),
        0,
        "nothing is written to a lock file"
    );
    assert!(file.file_name().to_string_lossy().ends_with(".lock"));
}

#[test]
fn services_that_differ_have_locks_that_differ() {
    let rig = Rig::new(true);
    let a = ServiceLock::new(&rig.dir, "one");
    let b = ServiceLock::new(&rig.dir, "two");
    let held = a.take().expect("one is taken");
    let other = b.take().expect("another service's lock is free");
    drop((held, other));
}

#[test]
fn settings_default_to_the_service_guacara_and_refuse_what_is_unknown() {
    assert_eq!(SystemSettings::default().service, "guacara");
    let mut map = Map::new();
    map.set("service", "work");
    assert_eq!(
        SystemSettings::from_value(&Value::from(map))
            .expect("settings")
            .service,
        "work"
    );
    let mut misspelt = Map::new();
    misspelt.set("servise", "work");
    assert!(SystemSettings::from_value(&Value::from(misspelt)).is_err());
    let mut extra = Map::new();
    extra.set("program", "secret-tool");
    assert!(SystemSettings::from_value(&Value::from(extra)).is_err());
}

#[test]
fn a_service_that_cannot_name_a_namespace_is_refused() {
    for service in ["", "  ", "a\nb", &"s".repeat(100)] {
        let settings = SystemSettings {
            service: service.to_owned(),
            ..SystemSettings::default()
        };
        assert!(System::try_from(settings).is_err(), "{service:?}");
    }
}

#[test]
fn a_test_process_never_opens_the_real_store() {
    let system = System::try_from(SystemSettings::default()).expect("built");
    let state = system.state(Stating::default(), &NoHost).expect("answers");
    assert_eq!(state.state, LockState::Unavailable);
    assert!(state.why.as_deref().unwrap_or("").contains("test process"));
    let mut request = Reading::default();
    request.item = "anything".to_owned();
    let read = Read::from_answer(&system.read(request, &NoHost).expect("answers")).expect("Read");
    assert_eq!(read.outcome, Outcome::Unavailable);
    assert!(!read.needs_person);
    assert!(system.describe().is_ok());
}

#[test]
fn no_name_log_or_answer_holds_a_value_and_no_lock_file_either() {
    let rig = Rig::new(true);
    put(&rig, "item", vec![Field::new("password", SECRET)]);
    for name in rig.double.names() {
        assert!(!name.contains(SECRET), "an entry's name holds the value");
    }
    assert!(!format!("{:?}", rig.system).contains(SECRET));
    let read = get(&rig, "item", &["password"]);
    assert!(
        !format!("{read:?}").contains(SECRET),
        "a Read prints no value"
    );

    rig.double.lock(true);
    let locked = get(&rig, "item", &["password"]);
    assert!(!locked.why.unwrap_or_default().contains(SECRET));
    rig.double.lock(false);

    for entry in std::fs::read_dir(&rig.dir)
        .expect("lock directory")
        .flatten()
    {
        let held = std::fs::read(entry.path()).expect("the lock file");
        assert!(held.is_empty(), "a lock file holds nothing");
    }
}

#[test]
fn a_query_and_an_exact_host_pick_items_from_the_store() {
    let rig = Rig::new(true);
    for (id, host) in [("one", "git.example.com"), ("two", "example.com")] {
        let mut request = Writing::default();
        request.item = Some(id.to_owned());
        request.hosts = Some(vec![host.to_owned()]);
        request.fields = vec![Field::new("password", SECRET)];
        write(&rig, request);
    }
    let mut by_host = Listing::default();
    by_host.host = Some("EXAMPLE.com".to_owned());
    let listed = rig.system.list(by_host, &NoHost).expect("answers");
    let ids: Vec<_> = listed.items.iter().map(|item| item.id.as_str()).collect();
    assert_eq!(ids, ["two"]);
    let mut by_query = Listing::default();
    by_query.query = Some("git.".to_owned());
    let listed = rig.system.list(by_query, &NoHost).expect("answers");
    let ids: Vec<_> = listed.items.iter().map(|item| item.id.as_str()).collect();
    assert_eq!(ids, ["one"]);
}

#[test]
fn every_item_sits_at_the_top_and_a_place_beneath_it_holds_none() {
    let rig = Rig::new(true);
    let mut request = Writing::default();
    request.item = Some("one".to_owned());
    request.places = Some(vec![Place::parse("Work")]);
    request.fields = vec![Field::new("password", SECRET)];
    assert_eq!(
        write(&rig, request).outcome,
        Outcome::Done,
        "places are ignored"
    );
    assert!(look(&rig, "one").expect("there").places.is_empty());
    let ids = |under: Place, deep: bool| -> Vec<String> {
        let mut listing = Listing::default();
        listing.under = Some(under);
        listing.deep = deep;
        let listed = rig.system.list(listing, &NoHost).expect("answers");
        listed.items.into_iter().map(|item| item.id).collect()
    };
    assert!(ids(Place::parse("Work"), true).is_empty());
    assert_eq!(ids(Place::top(), false), ["one"]);
}

fn unlock(rig: &Rig, attended: bool, secret: Option<&str>) -> Unlocked {
    let mut request = Unlocking::default();
    request.caller.attended = attended;
    request.secret = secret.map(|secret| secret.to_owned().into());
    Unlocked::from_answer(&rig.system.unlock(request, &NoHost).expect("answers")).expect("Unlocked")
}

#[test]
fn what_other_programs_keep_is_told_only_where_asked_for_and_never_changed() {
    let mut rig = Rig::new(true);
    rig.double
        .another_keeps("git:https://example.org", Some("octo"), b"gho_other");
    put(&rig, "mine", vec![Field::new("password", SECRET)]);
    let theirs = "other:git:https://example.org";
    let list = |rig: &Rig| -> Vec<ItemInfo> {
        let mut listing = Listing::default();
        let mut found = Vec::new();
        listing.limit = Some(1);
        loop {
            let page = rig.system.list(listing.clone(), &NoHost).expect("listed");
            found.extend(page.items);
            match page.next {
                Some(next) => listing.after = Some(next),
                None => return found,
            }
        }
    };
    assert_eq!(list(&rig).len(), 1, "off unless asked for");
    assert!(look(&rig, theirs).is_none());
    assert_eq!(get(&rig, theirs, &[]).outcome, Outcome::Missing);

    rig.system.others = true;
    let listed = list(&rig);
    let ids: Vec<&str> = listed.iter().map(|item| item.id.as_str()).collect();
    assert_eq!(ids, ["mine", theirs]);
    assert!(listed[1].foreign && !listed[0].foreign);
    assert_eq!(listed[1].username.as_deref(), Some("octo"));
    assert_eq!((listed[1].kind.as_str(), &listed[1].revision), ("", &None));
    assert_eq!(look(&rig, theirs).as_ref(), Some(&listed[1]));
    let read = get(&rig, theirs, &[]);
    assert_eq!(text(&read, "password").as_deref(), Some("gho_other"));

    let changed = put(&rig, theirs, vec![Field::new("password", "x")]);
    assert_eq!(changed.outcome, Outcome::Refused);
    let mut removing = Removing::default();
    removing.item = theirs.to_owned();
    removing.expect = Some("1".to_owned());
    let remove = |removing: &Removing| {
        let removed = rig.system.remove(removing.clone(), &NoHost);
        removed.expect("answers").outcome
    };
    assert_eq!(remove(&removing), Outcome::Conflict);
    removing.expect = None;
    assert_eq!(remove(&removing), Outcome::Done);
    assert_eq!(remove(&removing), Outcome::Missing);
    assert_eq!(list(&rig).len(), 1);
}

#[test]
fn an_unattended_unlock_of_a_locked_store_asks_for_nothing() {
    let rig = Rig::new(true);
    rig.double.lock(true);
    let answer = unlock(&rig, false, None);
    assert_eq!(answer.outcome, Outcome::Locked);
    assert!(answer.needs_person);
    assert_eq!(rig.double.windows(), 0, "no window was asked for");
}

#[test]
fn an_attended_unlock_asks_the_system_once_and_answers_waiting() {
    let rig = Rig::new(true);
    rig.double.lock(true);
    let answer = unlock(&rig, true, None);
    assert_eq!(answer.outcome, Outcome::Waiting);
    assert!(!answer.needs_person);
    assert_eq!(rig.double.windows(), 1);
    let state = rig
        .system
        .state(Stating::default(), &NoHost)
        .expect("state");
    assert_eq!(
        state.state,
        LockState::Locked,
        "the person has not answered"
    );
    rig.double.lock(false);
    let state = rig
        .system
        .state(Stating::default(), &NoHost)
        .expect("state");
    assert_eq!(state.state, LockState::Unlocked);
    assert_eq!(unlock(&rig, true, None).outcome, Outcome::Done);
}

#[test]
fn a_window_closed_without_opening_the_store_is_refused() {
    let rig = Rig::new(true);
    rig.double.lock(true);
    rig.double.person_will(Person::Closes);
    assert_eq!(unlock(&rig, true, None).outcome, Outcome::Waiting);
    let started = std::time::Instant::now();
    let answer = loop {
        let answer = unlock(&rig, true, None).outcome;
        if answer != Outcome::Waiting || started.elapsed().as_secs() > 10 {
            break answer;
        }
    };
    assert_eq!(answer, Outcome::Refused);
    assert_eq!(rig.double.windows(), 1);
}

#[test]
fn waiting_is_answered_only_once_the_system_has_the_request() {
    let rig = Rig::new(true);
    rig.double.lock(true);
    rig.double
        .reached_after(Some(core::time::Duration::from_millis(300)));
    assert_eq!(unlock(&rig, true, None).outcome, Outcome::Waiting);
    assert_eq!(rig.double.windows(), 1, "a program that ends now has asked");
}

#[test]
fn a_request_the_system_never_got_is_not_a_window_that_waits() {
    let rig = Rig::new(true);
    rig.double.lock(true);
    rig.double.reached_after(None);
    assert_eq!(unlock(&rig, true, None).outcome, Outcome::Unreachable);
    rig.double.reached_after(Some(core::time::Duration::ZERO));
    assert_eq!(unlock(&rig, true, None).outcome, Outcome::Waiting);
}

#[test]
fn a_password_opens_a_store_that_takes_one() {
    let rig = Rig::new(true);
    rig.double.lock(true);
    rig.double.opened_by(SECRET);
    let state = rig
        .system
        .state(Stating::default(), &NoHost)
        .expect("state");
    assert!(state.takes_secret, "the host may ask for the password");
    let unlock = |password: &str| {
        let mut request = Unlocking::default();
        request.secret = Some(password.to_owned().into());
        Unlocked::from_answer(&rig.system.unlock(request, &NoHost).expect("answers"))
            .expect("an Unlocked")
    };
    let wrong = unlock("guess");
    assert_eq!(wrong.outcome, Outcome::Refused);
    assert!(!wrong.why.unwrap_or_default().contains("guess"));
    assert_eq!(unlock(SECRET).outcome, Outcome::Done);
    assert_eq!(unlock(SECRET).outcome, Outcome::Done);
    assert_eq!(rig.double.windows(), 0);
}

#[test]
fn a_secret_is_not_what_opens_the_system_store() {
    let rig = Rig::new(true);
    rig.double.lock(true);
    let answer = unlock(&rig, true, Some("guess"));
    assert_eq!(answer.outcome, Outcome::Refused);
    assert!(!answer.why.unwrap_or_default().contains("guess"));
    assert_eq!(rig.double.windows(), 0);
}

#[test]
fn a_store_that_cannot_be_asked_says_its_prompt_comes_when_it_is_used() {
    let rig = Rig::new(true);
    rig.double.stop_probing();
    let state = rig
        .system
        .state(Stating::default(), &NoHost)
        .expect("state");
    assert_eq!(
        state.state,
        LockState::Unlocked,
        "nothing says it is locked"
    );
    let answer = unlock(&rig, true, None);
    assert_eq!(answer.outcome, Outcome::Locked);
    assert!(answer.needs_person);
    assert!(answer.why.expect("a why").contains("next used"));
    assert_eq!(rig.double.windows(), 0);
}
