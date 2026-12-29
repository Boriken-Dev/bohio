//! Every guarantee of [`Storage`] as a test (feature `storage-rules`), for an application to run
//! against a storage of its own:
//!
//! ```
//! use coqui_peer::storage::{Memory, rules};
//!
//! rules::check(Memory::default);
//! ```
//!
//! What holds between processes is the application's to test: this runs in one.

use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::io;
use std::sync::Barrier;
use std::thread;

use super::{Access, Storage};

/// Threads in a race.
const THREADS: usize = 8;

/// Rounds of a race: one may show only now and then.
const ROUNDS: usize = 25;

/// About the longest record this crate writes: the PEM text of a key of
/// [`MAX_KEY_BYTES`](crate::MAX_KEY_BYTES).
const LONG: usize = 90_000;

/// Runs every guarantee of [`Storage`], races between threads included, against storages from
/// `make`, each of which is new and empty. Call it from a test.
///
/// # Panics
///
/// When a guarantee does not hold, naming it, or when the storage fails.
pub fn check<S: Storage>(make: impl Fn() -> S) {
    records(&make());
    names(&make());
    sections(&make());
    one_creates(&make());
    one_takes(&make());
    creates_and_takes_pair_up(&make());
    a_replacement_is_whole(&make());
    a_lock_holds_others_back(&make());
}

/// The value, or a panic that says what failed.
fn ok<T>(what: &str, result: io::Result<T>) -> T {
    result.unwrap_or_else(|error| panic!("{what} failed: {error}"))
}

fn read(storage: &impl Storage, name: &str) -> Option<Vec<u8>> {
    ok("read", storage.read(name)).map(|contents| contents.to_vec())
}

fn create(storage: &impl Storage, name: &str, contents: &[u8]) -> bool {
    ok("create", storage.create(name, contents, Access::Default))
}

fn replace(storage: &impl Storage, name: &str, contents: &[u8]) {
    ok("replace", storage.replace(name, contents, Access::Default));
}

fn take(storage: &impl Storage, name: &str) -> Option<Vec<u8>> {
    ok("take", storage.take(name)).map(|contents| contents.to_vec())
}

fn records(storage: &impl Storage) {
    let bytes: Vec<u8> = (0..=u8::MAX).cycle().take(LONG).collect();
    for name in ["alone", "section/name"] {
        assert_eq!(read(storage, name), None, "a new storage is empty");
        assert_eq!(take(storage, name), None, "there is nothing to take");
        for access in [Access::Default, Access::OwnerOnly] {
            assert!(
                ok("create", storage.create(name, &bytes, access)),
                "a record that is not there is created"
            );
            assert!(
                read(storage, name).as_ref() == Some(&bytes),
                "a record reads back as written"
            );
            assert!(
                !create(storage, name, b"second"),
                "a record that is there is not created"
            );
            assert!(
                read(storage, name).as_ref() == Some(&bytes),
                "a create that returns false changes nothing"
            );
            ok("replace", storage.replace(name, b"new", access));
            assert_eq!(
                read(storage, name).as_deref(),
                Some(&b"new"[..]),
                "replace writes over a record"
            );
            assert_eq!(
                take(storage, name).as_deref(),
                Some(&b"new"[..]),
                "take returns the record"
            );
            assert_eq!(read(storage, name), None, "take removes the record");
            assert_eq!(take(storage, name), None, "a record is taken once");
        }
        replace(storage, name, b"");
        assert_eq!(
            read(storage, name).as_deref(),
            Some(&b""[..]),
            "replace writes a new record, and an empty one is a record"
        );
        assert!(
            !create(storage, name, b"second"),
            "an empty record is there"
        );
        assert_eq!(
            take(storage, name).as_deref(),
            Some(&b""[..]),
            "an empty record is taken"
        );
    }
}

fn names(storage: &impl Storage) {
    for name in [
        "",
        ".",
        "..",
        "/",
        "/name",
        "section/",
        "section//name",
        "../name",
        "section/..",
        "section/.",
        "a/b/c",
        "back\\slash",
        "section/back\\slash",
        "drive:",
        "section/a:b",
        "line\nbreak",
        "section/nul\0",
    ] {
        let refused = [
            storage.read(name).is_err(),
            storage.create(name, b"x", Access::Default).is_err(),
            storage.replace(name, b"x", Access::Default).is_err(),
            storage.take(name).is_err(),
            storage.list(name).is_err(),
            storage.lock(name).is_err(),
        ];
        assert_eq!(refused, [true; 6], "{name:?} is not a name: see check_name");
    }
    for name in ["a.pem", ".hidden", "with space.x", "...x", "s/a.b.c", "s/ñ"] {
        assert!(create(storage, name, name.as_bytes()), "{name:?} is a name");
        assert_eq!(read(storage, name).as_deref(), Some(name.as_bytes()));
    }
}

fn sections(storage: &impl Storage) {
    let list = |section: &str| {
        let mut names = ok("list", storage.list(section));
        names.sort();
        names
    };
    assert!(list("one").is_empty(), "a section with no records is empty");
    for name in ["one/a", "one/b", "one-more/c", "on/d", "two/a", "bare"] {
        assert!(create(storage, name, b"x"), "{name:?} is created");
    }
    replace(storage, "one/e", b"x");
    assert_eq!(
        list("one"),
        ["a", "b", "e"],
        "every name of the section, once, without the section, and no other"
    );
    assert_eq!(list("two"), ["a"], "a name may be in two sections");
    assert!(take(storage, "one/a").is_some(), "a listed record is there");
    assert_eq!(list("one"), ["b", "e"], "a taken record is not listed");
}

/// What `run(thread)` returns on every thread, all started at once.
fn race<T: Send>(run: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let start = Barrier::new(THREADS);
    thread::scope(|scope| {
        let threads: Vec<_> = (0..THREADS)
            .map(|thread| {
                let (start, run) = (&start, &run);
                scope.spawn(move || {
                    start.wait();
                    run(thread)
                })
            })
            .collect();
        threads
            .into_iter()
            .map(|thread| {
                thread
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            })
            .collect()
    })
}

fn one_creates(storage: &impl Storage) {
    for round in 0..ROUNDS {
        let name = format!("race/{round}");
        let contents = |thread: usize| format!("thread {thread}").into_bytes();
        let created = race(|thread| {
            let created = create(storage, &name, &contents(thread));
            assert!(
                read(storage, &name).is_some(),
                "whoever does not create the record finds it"
            );
            created
        });
        let winners: Vec<usize> = (0..THREADS).filter(|thread| created[*thread]).collect();
        assert_eq!(winners.len(), 1, "of concurrent creators exactly one wins");
        assert_eq!(
            read(storage, &name),
            Some(contents(winners[0])),
            "the record is the winner's"
        );
    }
}

fn one_takes(storage: &impl Storage) {
    for round in 0..ROUNDS {
        let name = format!("race/{round}");
        assert!(create(storage, &name, b"taken once"), "a new record");
        let taken: Vec<Vec<u8>> = race(|_| take(storage, &name))
            .into_iter()
            .flatten()
            .collect();
        assert_eq!(
            taken,
            [b"taken once"],
            "of concurrent takers exactly one gets the record, whole"
        );
        assert_eq!(read(storage, &name), None, "take removes the record");
    }
}

fn creates_and_takes_pair_up(storage: &impl Storage) {
    let (created, taken) = (AtomicUsize::new(0), AtomicUsize::new(0));
    race(|thread| {
        for _ in 0..ROUNDS {
            if thread % 2 == 0 {
                if create(storage, "race/both", b"x") {
                    created.fetch_add(1, Ordering::SeqCst);
                }
            } else if take(storage, "race/both").is_some() {
                taken.fetch_add(1, Ordering::SeqCst);
            }
        }
    });
    let left = usize::from(take(storage, "race/both").is_some());
    assert_eq!(
        created.into_inner(),
        taken.into_inner() + left,
        "every record created is taken once"
    );
}

fn a_replacement_is_whole(storage: &impl Storage) {
    let name = "race/whole";
    let versions = [vec![b'a'; LONG], vec![b'b'; LONG / 2]];
    replace(storage, name, &versions[0]);
    let done = AtomicBool::new(false);
    race(|thread| {
        if thread == 0 {
            // Set on a panic too, or the readers would never end.
            let _done = SetOnDrop(&done);
            for round in 1..=ROUNDS {
                replace(storage, name, &versions[round % 2]);
            }
        } else {
            while !done.load(Ordering::SeqCst) {
                assert!(
                    read(storage, name).is_some_and(|seen| versions.contains(&seen)),
                    "a reader sees the old record or the new one, whole"
                );
            }
        }
    });
    assert!(
        read(storage, name).as_ref() == Some(&versions[ROUNDS % 2]),
        "the last replacement stays"
    );
}

struct SetOnDrop<'a>(&'a AtomicBool);

impl Drop for SetOnDrop<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

fn a_lock_holds_others_back(storage: &impl Storage) {
    const EACH: usize = 5;
    if ok("lock", storage.lock("counter.lock")).is_none() {
        return;
    }
    replace(storage, "counter", b"0");
    race(|_| {
        for _ in 0..EACH {
            let lock = ok("lock", storage.lock("counter.lock"));
            assert!(lock.is_some(), "a storage that locks always does");
            let text = read(storage, "counter").unwrap_or_default();
            let count: usize = String::from_utf8_lossy(&text).parse().unwrap_or_default();
            replace(storage, "counter", (count + 1).to_string().as_bytes());
        }
    });
    assert_eq!(
        read(storage, "counter"),
        Some((THREADS * EACH).to_string().into_bytes()),
        "a lock has one holder at a time"
    );
}
