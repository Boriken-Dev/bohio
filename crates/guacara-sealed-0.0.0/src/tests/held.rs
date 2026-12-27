//! A file that others have open: readers take no lock, and other programs know of none.

use core::sync::atomic::{AtomicBool, Ordering};
use core::time::Duration;
use std::fs;
use std::thread;

use super::Scratch;
use super::limits::link;
use crate::crypto::system_fill;
use crate::file::{Lock, read, replace, resolve};

#[test]
fn a_file_is_read_and_found_while_it_is_replaced() {
    let scratch = Scratch::new("replaced");
    let path = scratch.file("store.sealed");
    fs::write(&path, b"whole").expect("written");
    let found = resolve(&path).expect("found");
    let done = AtomicBool::new(false);
    thread::scope(|scope| {
        for _ in 0..3 {
            scope.spawn(|| {
                while !done.load(Ordering::Relaxed) {
                    assert_eq!(read(&path).expect("read"), b"whole");
                    assert_eq!(resolve(&path).expect("found"), found);
                }
            });
        }
        let write = || {
            let _lock = Lock::acquire(&path, Duration::from_secs(5))?;
            replace(&path, b"whole", system_fill)
        };
        let written: Vec<_> = (0..300).map(|_| write()).collect();
        done.store(true, Ordering::Relaxed);
        assert!(written.iter().all(Result::is_ok), "{written:?}");
    });
}

#[test]
fn writers_through_a_link_and_beside_it_share_one_lock() {
    let scratch = Scratch::new("shared");
    let path = scratch.file("store.sealed");
    let linked = scratch.file("linked.sealed");
    let again = scratch.file("again.sealed");
    if !link("store.sealed".as_ref(), &linked) || !link(&linked, &again) {
        // Making a link needs a privilege this account may not have (Windows without developer mode).
        return;
    }
    let found = resolve(&path).expect("found");
    assert_eq!(resolve(&again).expect("found"), found, "nothing is there");
    replace(&again, &0_u32.to_le_bytes(), system_fill).expect("made");
    let each = 60_u32;
    thread::scope(|scope| {
        for name in [&path, &linked, &again] {
            scope.spawn(move || {
                for _ in 0..each {
                    let _lock = Lock::acquire(name, Duration::from_secs(30)).expect("locked");
                    let count = read(name).expect("read").try_into().expect("four bytes");
                    let next = u32::from_le_bytes(count) + 1;
                    replace(name, &next.to_le_bytes(), system_fill).expect("replaced");
                }
            });
        }
        scope.spawn(|| {
            for _ in 0..500 {
                assert_eq!(
                    resolve(&again).expect("found"),
                    resolve(&path).expect("found")
                );
            }
        });
    });
    assert_eq!(read(&path).expect("read"), (3 * each).to_le_bytes());
    for name in [&linked, &again] {
        let kind = fs::symlink_metadata(name).expect("there").file_type();
        assert!(kind.is_symlink(), "a link stays");
    }
}

#[test]
fn links_that_lead_to_each_other_are_an_error() {
    let scratch = Scratch::new("round");
    let (one, two) = (scratch.file("one"), scratch.file("two"));
    if link(&two, &one) && link(&one, &two) {
        assert!(resolve(&one).is_err());
    }
}

#[cfg(windows)]
#[test]
fn what_another_program_holds_for_a_moment_is_waited_for() {
    use std::os::windows::fs::OpenOptionsExt;

    use crate::error::Error;

    /// Shares reading and writing, and not deletion.
    const NOT_DELETED: u32 = 3;

    let scratch = Scratch::new("held");
    let path = scratch.file("store.sealed");
    fs::write(&path, b"old").expect("written");
    let hold = |share: u32| {
        let mut options = fs::OpenOptions::new();
        options.read(true).share_mode(share);
        options.open(&path).expect("open")
    };
    for share in [NOT_DELETED, 0] {
        let holder = hold(share);
        thread::scope(|scope| {
            scope.spawn(move || {
                thread::sleep(Duration::from_millis(150));
                drop(holder);
            });
            replace(&path, b"new", system_fill).expect("replaced");
        });
        assert_eq!(read(&path).expect("read"), b"new");
    }
    let holder = hold(0);
    assert!(matches!(read(&path), Err(Error::Io(_))), "it stays held");
    drop(holder);
    let names = fs::read_dir(path.parent().expect("a folder")).expect("it lists");
    assert_eq!(names.count(), 1, "no temporary file is left");
}
