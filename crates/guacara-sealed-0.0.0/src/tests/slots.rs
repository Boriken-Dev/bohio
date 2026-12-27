//! Slots: each opens the file, and adding, changing or removing one rewrites the header only.

use std::fs;

use super::{KEY, PASSWORD, Scratch, fast, open_cheap, payload_bytes, two_slots};
use crate::error::Error;
use crate::sealed::{NewSlot, SlotKind, create_with};

#[test]
fn a_payload_written_reads_back_through_every_slot() {
    let scratch = Scratch::new("round");
    let path = scratch.file("store.sealed");
    let mut sealed = two_slots(&path, b"the payload");
    let third = sealed
        .add_password("second", b"another password")
        .expect("added");
    assert_eq!(sealed.read().expect("read").as_slice(), b"the payload");

    let locked = open_cheap(&path).expect("opened");
    let slots = locked.slots();
    assert_eq!(
        slots
            .iter()
            .map(|slot| (slot.id, slot.label.as_str(), slot.kind))
            .collect::<Vec<_>>(),
        [
            (1, "passphrase", SlotKind::Password),
            (2, "recovery", SlotKind::Key),
            (third, "second", SlotKind::Password)
        ]
    );
    for mut opened in [
        locked
            .unlock_password(PASSWORD)
            .expect("the first password"),
        locked
            .unlock_password(b"another password")
            .expect("the second password"),
        locked.unlock_key(&KEY).expect("the key"),
    ] {
        assert_eq!(opened.read().expect("read").as_slice(), b"the payload");
    }
}

#[test]
fn a_wrong_secret_is_refused_by_every_kind() {
    let scratch = Scratch::new("wrong");
    let path = scratch.file("store.sealed");
    drop(two_slots(&path, b"payload"));
    let locked = open_cheap(&path).expect("opened");
    assert!(matches!(
        locked.unlock_password(b"not it"),
        Err(Error::Refused)
    ));
    assert!(matches!(locked.unlock_password(&KEY), Err(Error::Refused)));
    assert!(matches!(locked.unlock_key(&[0; 32]), Err(Error::Refused)));
    assert!(
        locked.unlock_password(PASSWORD).is_ok(),
        "a refusal leaves it open to the right secret"
    );
}

#[test]
fn adding_changing_and_removing_slots_leaves_the_payload_bytes_as_they_were() {
    let scratch = Scratch::new("header-only");
    let path = scratch.file("store.sealed");
    let mut sealed = two_slots(&path, b"payload that must not move");
    let before = payload_bytes(&path);

    let added = sealed
        .add_password("extra", b"extra password")
        .expect("added");
    assert_eq!(payload_bytes(&path), before);
    sealed
        .change_password(1, b"a new password")
        .expect("changed");
    assert_eq!(payload_bytes(&path), before);
    sealed.remove_slot(added).expect("removed");
    assert_eq!(payload_bytes(&path), before);
    sealed.add_key("second key", &[9; 32]).expect("added");
    assert_eq!(payload_bytes(&path), before);

    let locked = open_cheap(&path).expect("opened");
    assert!(matches!(
        locked.unlock_password(PASSWORD),
        Err(Error::Refused)
    ));
    assert!(matches!(
        locked.unlock_password(b"extra password"),
        Err(Error::Refused)
    ));
    let mut opened = locked
        .unlock_password(b"a new password")
        .expect("the new password");
    assert_eq!(
        opened.read().expect("read").as_slice(),
        b"payload that must not move"
    );
    assert_eq!(
        opened.slots()[0].label,
        "passphrase",
        "a changed password keeps its label"
    );
    assert_eq!(opened.counter(), 6);
}

#[test]
fn the_last_slot_cannot_be_removed_and_an_unknown_one_is_no_slot() {
    let scratch = Scratch::new("last");
    let path = scratch.file("store.sealed");
    let mut sealed = create_with(&path, NewSlot::password("only", PASSWORD), fast()).expect("made");
    assert!(matches!(sealed.remove_slot(1), Err(Error::LastSlot)));
    assert!(matches!(sealed.remove_slot(7), Err(Error::NoSlot)));
    assert!(matches!(
        sealed.change_password(7, b"x"),
        Err(Error::NoSlot)
    ));
    sealed.add_key("key", &KEY).expect("added");
    assert!(
        matches!(sealed.change_password(2, b"x"), Err(Error::NoSlot)),
        "a key slot has no password"
    );
    sealed
        .remove_slot(1)
        .expect("removed while another is left");
    assert!(matches!(sealed.remove_slot(2), Err(Error::LastSlot)));
    assert!(open_cheap(&path).expect("opened").unlock_key(&KEY).is_ok());
}

#[test]
fn arguments_a_slot_does_not_take_are_refused() {
    let scratch = Scratch::new("arguments");
    let path = scratch.file("store.sealed");
    assert!(matches!(
        create_with(&path, NewSlot::password("empty", b""), fast()),
        Err(Error::Argument { .. })
    ));
    let long = "l".repeat(crate::MAX_LABEL + 1);
    assert!(matches!(
        create_with(&path, NewSlot::key(&long, &KEY), fast()),
        Err(Error::Argument { .. })
    ));
    assert!(!path.exists(), "nothing is made for a refused slot");
    let mut sealed =
        create_with(&path, NewSlot::key(&long[1..], &KEY), fast()).expect("a label at the limit");
    assert!(matches!(
        create_with(&path, NewSlot::key("k", &KEY), fast()),
        Err(Error::Exists)
    ));
    for at in 1..crate::MAX_SLOTS {
        sealed
            .add_key(&format!("k{at}"), &KEY)
            .expect("room for it");
    }
    assert!(matches!(
        sealed.add_key("one too many", &KEY),
        Err(Error::TooManySlots)
    ));
    let big = vec![0u8; crate::MAX_PAYLOAD + 1];
    assert!(matches!(sealed.write(&big), Err(Error::TooLarge)));
    assert!(
        sealed.write(&big[1..]).is_ok(),
        "a payload at the limit fits"
    );
}

#[test]
fn a_missing_directory_is_an_io_error() {
    let scratch = Scratch::new("missing");
    let path = scratch.file("no-such-directory").join("store.sealed");
    assert!(matches!(
        create_with(&path, NewSlot::key("k", &KEY), fast()),
        Err(Error::Io(_))
    ));
    assert!(matches!(open_cheap(&path), Err(Error::Io(_))));
}

#[test]
fn rekey_ends_the_old_secrets_for_the_new_file_but_not_for_an_old_copy() {
    let scratch = Scratch::new("rekey");
    let path = scratch.file("store.sealed");
    let copy = scratch.file("copy.sealed");
    let mut sealed = two_slots(&path, b"kept across the re-key");
    fs::copy(&path, &copy).expect("an old copy");
    let mut other = open_cheap(&path)
        .expect("opened")
        .unlock_key(&KEY)
        .expect("a second holder");

    let new_key = [0x77; 32];
    sealed
        .rekey(&[
            NewSlot::password("fresh", b"fresh password"),
            NewSlot::key("fresh key", &new_key),
        ])
        .expect("re-keyed");
    assert_eq!(
        sealed.read().expect("read").as_slice(),
        b"kept across the re-key"
    );
    assert_eq!(
        sealed
            .slots()
            .iter()
            .map(|slot| slot.id)
            .collect::<Vec<_>>(),
        [1, 2]
    );

    let locked = open_cheap(&path).expect("opened");
    assert!(matches!(
        locked.unlock_password(PASSWORD),
        Err(Error::Refused)
    ));
    assert!(matches!(locked.unlock_key(&KEY), Err(Error::Refused)));
    assert!(locked.unlock_password(b"fresh password").is_ok());
    assert!(locked.unlock_key(&new_key).is_ok());

    assert!(
        matches!(other.read(), Err(Error::Replaced)),
        "a holder of the old master key is told"
    );
    assert!(matches!(other.write(b"lost"), Err(Error::Replaced)));
    let mut old = open_cheap(&copy)
        .expect("opened")
        .unlock_password(PASSWORD)
        .expect("the old copy still opens");
    assert_eq!(
        old.read().expect("read").as_slice(),
        b"kept across the re-key"
    );

    assert!(matches!(sealed.rekey(&[]), Err(Error::Argument { .. })));
}

#[test]
fn nothing_secret_is_in_debug_or_display() {
    let scratch = Scratch::new("debug");
    let path = scratch.file("store.sealed");
    let mut sealed = two_slots(&path, b"payload-marker");
    let shown = format!(
        "{sealed:?} {:?} {:?} {:?}",
        open_cheap(&path).expect("opened"),
        NewSlot::password("label", PASSWORD),
        sealed.read().expect("read")
    );
    assert!(shown.contains("Plaintext"));
    assert!(!shown.contains("correct horse"));
    assert!(!shown.contains("payload-marker"));
    assert!(!shown.contains("66, 66"), "the key's bytes");
    assert!(!shown.contains("112, 97, 121"), "the payload's bytes");
    for error in [
        Error::Refused,
        Error::Damaged,
        Error::Malformed { what: "x" },
        Error::Argument { what: "x" },
    ] {
        assert!(!error.to_string().is_empty());
    }
}

#[test]
fn opened_by_names_the_slot_a_secret_opened() {
    let scratch = Scratch::new("opened-by");
    let path = scratch.file("store.sealed");
    let mut sealed = two_slots(&path, b"payload");
    assert_eq!(sealed.opened_by(), Some(1));
    let third = sealed
        .add_password("second", b"another password")
        .expect("added");
    let locked = open_cheap(&path).expect("opened");
    assert_eq!(locked.unlock_key(&KEY).expect("key").opened_by(), Some(2));
    let mut by_second = locked
        .unlock_password(b"another password")
        .expect("the second password");
    assert_eq!(by_second.opened_by(), Some(third));
    by_second.remove_slot(third).expect("removed");
    assert_eq!(
        by_second.opened_by(),
        None,
        "the slot that opened it is gone"
    );
}
