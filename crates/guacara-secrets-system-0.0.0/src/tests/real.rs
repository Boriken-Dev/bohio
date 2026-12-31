//! The system's real store, only when asked for: `GUACARA_TEST_REAL_STORE=1` and `--ignored`. It uses a service name
//! of its own, made at random, and takes every entry it made away, also when it fails.

use alloc::sync::Arc;
use core::hash::BuildHasher;
use std::collections::hash_map::RandomState;

use guacara_api::testing::NoHost;
use guacara_api::{
    Answer, Field, Listing, LockState, Looking, Outcome, Read, Reading, Removing, SecretProvider,
    Stating, Writing, Written,
};

use crate::System;
use crate::keep::{Keep, SAFE};
use crate::real::Real;
use crate::vault::Vault;

/// Takes what the test made out of the store when it drops.
struct Cleanup {
    keep: Keep,
    ids: Vec<String>,
    dir: std::path::PathBuf,
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        for id in &self.ids {
            if let Ok(Some(head)) = self.keep.head(id) {
                let _ = self.keep.erase(id, head);
            }
        }
        let _ = self.keep.forget_counter();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// On a bus and in a home of its own, where there is no keyring yet: `dbus-run-session` with `HOME` and `XDG_RUNTIME_DIR` set
/// to empty folders.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "makes a keyring where it runs: set GUACARA_TEST_NEW_KEYRING=1, with a bus and a home of its own"]
fn a_password_makes_a_keyring_and_opens_it_again() {
    assert_eq!(
        std::env::var("GUACARA_TEST_NEW_KEYRING").as_deref(),
        Ok("1")
    );
    let dir = std::env::temp_dir().join(format!("guacara-real-lock-{}", std::process::id()));
    let system = System {
        keep: Keep::new(Arc::new(Real::new("guacara-test")), &dir, "guacara-test"),
        others: true,
    };
    let state = || system.state(Stating::default(), &NoHost).expect("a state");
    let unlock = |password: &str| {
        let mut request = guacara_api::Unlocking::default();
        request.secret = Some(password.to_owned().into());
        let answer = system.unlock(request, &NoHost).expect("answers");
        guacara_api::Unlocked::from_answer(&answer).expect("an Unlocked")
    };
    let before = state();
    assert_eq!(
        (before.state, before.takes_secret),
        (LockState::Locked, true)
    );
    let opened = unlock("first-password");
    assert_eq!(opened.outcome, Outcome::Done, "{:?}", opened.why);
    assert_eq!(state().state, LockState::Unlocked);
    lock_the_default_collection();
    system.keep.is_still_locked().expect("looked at anew");
    assert_eq!(state().state, LockState::Locked);
    assert_eq!(unlock("another").outcome, Outcome::Refused);
    assert_eq!(unlock("first-password").outcome, Outcome::Done);

    let another = Real::new("another-program");
    another.set("ana", b"theirs").expect("kept");
    let listed = system.list(Listing::default(), &NoHost).expect("a list");
    let ids: Vec<&str> = listed.items.iter().map(|item| item.id.as_str()).collect();
    assert_eq!(ids, ["other:another-program/ana"], "{:?}", listed.why);
    assert!(listed.items[0].foreign);
    let mut ask = Reading::default();
    ask.item = ids[0].to_owned();
    let read = Read::from_answer(&system.read(ask, &NoHost).expect("read")).expect("Read");
    assert_eq!(read.fields[0].value.expose(), "theirs");
    let mut remove = Removing::default();
    remove.item = ids[0].to_owned();
    let removed = system.remove(remove, &NoHost).expect("remove");
    assert_eq!(removed.outcome, Outcome::Done);
    assert!(another.get("ana").expect("looked for").is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(target_os = "linux")]
fn lock_the_default_collection() {
    use secret_service::{EncryptionType, blocking::SecretService};
    let service = SecretService::connect(EncryptionType::Plain).expect("a service");
    let collection = service.get_default_collection().expect("a collection");
    collection.lock().expect("locked");
}

#[test]
#[ignore = "uses the system's real credential store: set GUACARA_TEST_REAL_STORE=1 and pass --ignored"]
fn the_real_store_writes_reads_lists_and_removes_an_item_across_chunks() {
    assert_eq!(
        std::env::var("GUACARA_TEST_REAL_STORE").as_deref(),
        Ok("1"),
        "GUACARA_TEST_REAL_STORE=1 says this may use the system's real store"
    );
    let service = format!(
        "guacara-test-{:016x}",
        RandomState::new().hash_one(std::process::id())
    );
    let escaped = percent_encoding::utf8_percent_encode(&service, SAFE).to_string();
    let dir = std::env::temp_dir().join(format!("guacara-real-test-{escaped}"));
    let real = Arc::new(Real::new(&escaped));
    let keep = Keep::new(real.clone(), &dir, &service);
    let id = "real/one";
    let _cleanup = Cleanup {
        keep: keep.clone(),
        ids: vec![id.to_owned()],
        dir: dir.clone(),
    };
    let system = System {
        keep,
        others: false,
    };

    let state = system.state(Stating::default(), &NoHost).expect("state");
    assert_eq!(state.state, LockState::Unlocked, "the store answers");

    // More than Credential Manager holds in one entry, so the item is in several.
    let blob = "z".repeat(7000);
    let mut request = Writing::default();
    request.item = Some(id.to_owned());
    request.title = Some("Real store test".to_owned());
    request.fields = vec![
        Field::new("password", "real-store-secret"),
        Field::new("blob", blob.as_str()),
    ];
    let written =
        Written::from_answer(&system.write(request, &NoHost).expect("write")).expect("Written");
    assert_eq!(written.outcome, Outcome::Done);
    let revision = written.revision.expect("a revision");

    let mut ask = Reading::default();
    ask.item = id.to_owned();
    ask.fields = vec!["password".to_owned(), "blob".to_owned()];
    let read = Read::from_answer(&system.read(ask, &NoHost).expect("read")).expect("Read");
    assert_eq!(read.outcome, Outcome::Done);
    assert_eq!(read.fields[0].value.expose(), "real-store-secret");
    assert_eq!(read.fields[1].value.expose(), blob.as_str());
    assert_eq!(read.revision.as_deref(), Some(revision.as_str()));

    let mut looking = Looking::default();
    looking.item = id.to_owned();
    let looked = system.look(looking, &NoHost).expect("look");
    assert_eq!(
        looked.item.expect("the item").title.as_deref(),
        Some("Real store test")
    );

    if system.describe().expect("describes").can_list {
        assert!(!real.users().expect("the store lists").is_empty());
        let listed = system.list(Listing::default(), &NoHost).expect("list");
        let ids: Vec<_> = listed.items.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(
            ids,
            [id],
            "only the entry this test made is under its service"
        );
    }

    let mut again = Writing::default();
    again.item = Some(id.to_owned());
    again.expect = Some(revision.clone());
    again.fields = vec![Field::new("password", "changed")];
    let rewritten =
        Written::from_answer(&system.write(again, &NoHost).expect("write")).expect("Written");
    assert_eq!(rewritten.outcome, Outcome::Done);

    let mut stale = Removing::default();
    stale.item = id.to_owned();
    stale.expect = Some(revision);
    assert_eq!(
        system.remove(stale, &NoHost).expect("remove").outcome,
        Outcome::Conflict
    );

    let mut remove = Removing::default();
    remove.item = id.to_owned();
    assert_eq!(
        system.remove(remove, &NoHost).expect("remove").outcome,
        Outcome::Done
    );
    let mut ask = Reading::default();
    ask.item = id.to_owned();
    let gone = Read::from_answer(&system.read(ask, &NoHost).expect("read")).expect("Read");
    assert_eq!(gone.outcome, Outcome::Missing);

    // The last item is gone, so nothing is left under the service, the revision counter included.
    if real.can_list() {
        let left = real.users().expect("the store lists");
        assert!(left.is_empty(), "entries left under the service: {left:?}");
    }
    let counter = real.get("n/revision").expect("the store answers");
    assert!(counter.is_none(), "the revision counter is left behind");
}

/// The Secret Service on a real session bus, which a person or a harness sets up: `GUACARA_TEST_SECRET_SERVICE`
/// names the state this test expects (`unlocked`, `locked`, `none` for a bus with no keyring yet, `unavailable` for
/// a bus with no service or no bus at all). A bus with no desktop: `dbus-run-session -- sh -c '<start
/// gnome-keyring-daemon, then run this test>'`. Nothing is written to the store.
#[cfg(all(
    unix,
    not(any(target_os = "macos", target_os = "ios", target_os = "android"))
))]
#[test]
#[ignore = "needs a session bus: set GUACARA_TEST_SECRET_SERVICE to unlocked, locked, none or unavailable"]
fn the_secret_service_is_seen_as_the_environment_says_and_never_slowly() {
    use core::time::Duration;
    use std::time::Instant;

    use guacara_api::{Unlocked, Unlocking};

    let expected = std::env::var("GUACARA_TEST_SECRET_SERVICE").expect("the state to expect");
    let real = Real::new("guacara-test-bus");
    let system = System {
        keep: Keep::new(
            Arc::new(real),
            &std::env::temp_dir().join("guacara-bus-test"),
            "guacara-test-bus",
        ),
        others: false,
    };
    for _ in 0..3 {
        let started = Instant::now();
        let state = system.state(Stating::default(), &NoHost).expect("state");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "state answers at once"
        );
        let want = match expected.as_str() {
            "unlocked" => LockState::Unlocked,
            "locked" | "none" => LockState::Locked,
            "unavailable" => LockState::Unavailable,
            other => panic!("GUACARA_TEST_SECRET_SERVICE names no state: {other}"),
        };
        assert_eq!(state.state, want);
    }
    if expected == "locked" || expected == "none" {
        let started = Instant::now();
        let mut request = Unlocking::default();
        let answer =
            Unlocked::from_answer(&system.unlock(request.clone(), &NoHost).expect("unlock"))
                .expect("Unlocked");
        assert_eq!(answer.outcome, Outcome::Locked);
        assert!(answer.needs_person);
        request.caller.attended = true;
        let answer = Unlocked::from_answer(&system.unlock(request, &NoHost).expect("unlock"))
            .expect("Unlocked");
        assert!(answer.outcome == Outcome::Waiting || answer.outcome == Outcome::Locked);
        assert!(started.elapsed() < Duration::from_secs(10));
    }
}
