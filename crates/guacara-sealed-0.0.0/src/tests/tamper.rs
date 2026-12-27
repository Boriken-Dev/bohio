//! A file changed by someone without its master key: every change is refused, and bounds are checked before use.

use std::fs;
use std::path::Path;

use super::{CHEAP, KEY, PASSWORD, Scratch, fast, open_cheap, two_slots};
use crate::error::Error;
use crate::format::{self, Body, Header, MAX_FILE, Payload};
use crate::sealed::{Env, NewSlot, Sealed, create_with, open_with};

/// Opens `path` with the key and reads it, or the first error.
fn open_by_key(path: &Path) -> Result<(), Error> {
    open_cheap(path)?.unlock_key(&KEY)?.read().map(drop)
}

fn open_by_password(path: &Path) -> Result<(), Error> {
    open_cheap(path)?
        .unlock_password(PASSWORD)?
        .read()
        .map(drop)
}

fn parsed(path: &Path) -> (Header, Payload) {
    format::parse(
        &fs::read(path).expect("read"),
        CHEAP,
        crate::sealed::CEILING,
    )
    .expect("parsed")
}

fn put(path: &Path, header: &Header, payload: &Payload) {
    fs::write(path, format::encode(header, payload).expect("encoded")).expect("written");
}

#[test]
fn every_single_byte_change_of_the_file_is_refused() {
    let scratch = Scratch::new("bytes");
    let path = scratch.file("store.sealed");
    drop(two_slots(&path, b"a small payload"));
    let good = fs::read(&path).expect("read");
    assert!(open_by_key(&path).is_ok() && open_by_password(&path).is_ok());
    for at in 0..good.len() {
        for mask in [0x01u8, 0x80, 0xFF] {
            let mut bad = good.clone();
            bad[at] ^= mask;
            fs::write(&path, &bad).expect("written");
            assert!(
                open_by_key(&path).is_err(),
                "a change at {at} opened by key"
            );
            assert!(
                open_by_password(&path).is_err(),
                "a change at {at} opened by password"
            );
        }
    }
}

#[test]
fn every_truncation_and_an_extra_byte_are_refused() {
    let scratch = Scratch::new("truncated");
    let path = scratch.file("store.sealed");
    drop(two_slots(&path, b"a small payload"));
    let good = fs::read(&path).expect("read");
    for len in 0..good.len() {
        fs::write(&path, &good[..len]).expect("written");
        assert!(open_cheap(&path).is_err(), "a file of {len} bytes opened");
    }
    let mut longer = good.clone();
    longer.push(0);
    fs::write(&path, &longer).expect("written");
    assert!(matches!(open_cheap(&path), Err(Error::Malformed { .. })));
}

#[test]
fn a_cost_under_the_floor_is_refused_on_open() {
    let scratch = Scratch::new("floor");
    let path = scratch.file("store.sealed");
    drop(two_slots(&path, b"payload"));
    assert!(matches!(open_with(&path, Env::SYSTEM), Err(Error::Cost)));
    assert!(matches!(crate::open(&path), Err(Error::Cost)));
}

#[test]
fn a_cost_over_the_ceiling_is_refused_before_anything_is_derived() {
    let scratch = Scratch::new("ceiling");
    let path = scratch.file("store.sealed");
    drop(two_slots(&path, b"payload"));
    let (good_header, payload) = parsed(&path);
    for (memory_kib, iterations, lanes) in [
        (u32::MAX, 1, 1),
        (1 << 21, 1, 1),
        (32, 33, 1),
        (4096, 1, 17),
        (32, 1, 8),
    ] {
        let mut header = good_header.clone();
        let Body::Password { cost, .. } = &mut header.slots[0].body else {
            panic!("the first slot is the password's");
        };
        cost.memory_kib = memory_kib;
        cost.iterations = iterations;
        cost.lanes = lanes;
        put(&path, &header, &payload);
        assert!(
            matches!(open_cheap(&path), Err(Error::Cost)),
            "{memory_kib} KiB, {iterations}, {lanes} opened"
        );
    }
}

#[test]
fn counts_and_lengths_are_checked_before_memory_is_taken_for_them() {
    let scratch = Scratch::new("bounds");
    let path = scratch.file("store.sealed");
    drop(two_slots(&path, b"payload"));
    let good = fs::read(&path).expect("read");
    let header_len =
        usize::try_from(u32::from_le_bytes(good[28..32].try_into().expect("four"))).expect("fits");
    let patch = |at: usize, with: &[u8]| {
        let mut bad = good.clone();
        bad[at..at + with.len()].copy_from_slice(with);
        fs::write(&path, &bad).expect("written");
        open_cheap(&path)
    };
    assert!(matches!(
        patch(28, &u32::MAX.to_le_bytes()),
        Err(Error::Malformed {
            what: "header length"
        })
    ));
    assert!(matches!(
        patch(40, &u16::MAX.to_le_bytes()),
        Err(Error::Malformed { what: "slot count" })
    ));
    assert!(matches!(
        patch(40, &0u16.to_le_bytes()),
        Err(Error::Malformed { what: "slot count" })
    ));
    assert!(matches!(
        patch(42, &u16::MAX.to_le_bytes()),
        Err(Error::Malformed {
            what: "slot length"
        })
    ));
    assert!(matches!(
        patch(header_len + 56, &u32::MAX.to_le_bytes()),
        Err(Error::Malformed {
            what: "payload length"
        })
    ));

    fs::write(&path, &good).expect("written");
    let file = fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .expect("opened");
    file.set_len(u64::try_from(MAX_FILE).expect("fits") + 1)
        .expect("grown");
    drop(file);
    assert!(matches!(
        open_cheap(&path),
        Err(Error::Malformed {
            what: "file length"
        })
    ));
}

#[test]
fn a_slot_spliced_in_from_another_file_is_refused() {
    let scratch = Scratch::new("spliced");
    let (a, b) = (scratch.file("a.sealed"), scratch.file("b.sealed"));
    drop(two_slots(&a, b"payload of a"));
    let other_key = [0x24; 32];
    let mut other = create_with(&b, NewSlot::key("recovery", &other_key), fast()).expect("made");
    other.write(b"payload of b").expect("written");
    let (mut header, payload) = parsed(&a);
    let (from_b, _) = parsed(&b);

    // B's slot in place of A's key slot, with A's id.
    let mut stolen = from_b.slots[0].clone();
    stolen.id = header.slots[1].id;
    let original = header.clone();
    header.slots[1] = stolen.clone();
    put(&a, &header, &payload);
    assert!(matches!(
        open_cheap(&a).expect("opened").unlock_key(&other_key),
        Err(Error::Refused)
    ));
    assert!(matches!(
        open_cheap(&a).expect("opened").unlock_password(PASSWORD),
        Err(Error::Damaged)
    ));

    // B's slot added beside A's.
    let mut header = original;
    stolen.id = 9;
    header.slots.push(stolen);
    put(&a, &header, &payload);
    assert!(matches!(
        open_cheap(&a).expect("opened").unlock_key(&other_key),
        Err(Error::Refused)
    ));
    assert!(matches!(
        open_cheap(&a).expect("opened").unlock_key(&KEY),
        Err(Error::Damaged)
    ));
}

#[test]
fn a_slot_removed_or_moved_without_the_master_key_is_found() {
    let scratch = Scratch::new("removed");
    let path = scratch.file("store.sealed");
    drop(two_slots(&path, b"payload"));
    let (header, payload) = parsed(&path);

    let mut fewer = header.clone();
    fewer.slots.remove(1);
    put(&path, &fewer, &payload);
    assert!(matches!(
        open_cheap(&path).expect("opened").unlock_password(PASSWORD),
        Err(Error::Damaged)
    ));

    let mut swapped = header;
    swapped.slots.swap(0, 1);
    put(&path, &swapped, &payload);
    assert!(matches!(
        open_cheap(&path).expect("opened").unlock_key(&KEY),
        Err(Error::Damaged)
    ));
}

#[test]
fn an_older_payload_under_a_newer_header_is_found() {
    let scratch = Scratch::new("older");
    let path = scratch.file("store.sealed");
    let mut sealed: Sealed = two_slots(&path, b"first");
    let (_, older) = parsed(&path);
    sealed.write(b"second").expect("written");
    let (header, _) = parsed(&path);
    put(&path, &header, &older);
    assert!(matches!(
        open_cheap(&path).expect("opened").unlock_key(&KEY),
        Err(Error::Damaged)
    ));
    assert!(matches!(sealed.read(), Err(Error::Damaged)));
}

#[test]
fn a_damaged_slot_and_a_wrong_password_are_the_same_refusal() {
    let scratch = Scratch::new("refusal");
    let path = scratch.file("store.sealed");
    drop(two_slots(&path, b"payload"));
    let (mut header, payload) = parsed(&path);
    assert!(matches!(
        open_cheap(&path).expect("opened").unlock_password(b"wrong"),
        Err(Error::Refused)
    ));
    if let Body::Password { wrapped, .. } = &mut header.slots[0].body {
        wrapped[0] ^= 1;
    }
    put(&path, &header, &payload);
    assert!(matches!(
        open_cheap(&path).expect("opened").unlock_password(PASSWORD),
        Err(Error::Refused)
    ));
}

#[test]
fn a_file_that_is_not_sealed_or_of_another_version_is_told_apart() {
    let scratch = Scratch::new("foreign");
    let path = scratch.file("store.sealed");
    fs::write(&path, b"plain text, not a sealed file at all").expect("written");
    assert!(matches!(open_cheap(&path), Err(Error::NotSealed)));
    drop(fs::remove_file(&path));
    drop(two_slots(&path, b"payload"));
    let mut bytes = fs::read(&path).expect("read");
    bytes[8] = 2;
    fs::write(&path, &bytes).expect("written");
    assert!(matches!(open_cheap(&path), Err(Error::Unsupported)));
}
