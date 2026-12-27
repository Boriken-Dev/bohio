//! The contract suite every provider passes, run against the provider over an in-memory store.

use guacara_api::testing::{Setup, suite};

use super::Rig;
use super::double::Person;

#[test]
fn a_store_that_lists_passes_the_suite() {
    let rig = Rig::new(true);
    suite::run_all(&rig.system, &Setup::new().with_unlock_without_secret());
}

#[test]
fn a_store_that_cannot_list_passes_the_suite() {
    let rig = Rig::new(false);
    suite::run_all(&rig.system, &Setup::new().with_unlock_without_secret());
}

#[test]
fn the_suite_leaves_no_item_behind() {
    let rig = Rig::new(true);
    suite::run_all(&rig.system, &Setup::new().with_unlock_without_secret());
    let left: Vec<String> = rig
        .double
        .names()
        .into_iter()
        .filter(|name| name.starts_with("h/") || name.starts_with("c/"))
        .collect();
    assert!(left.is_empty(), "entries left behind: {left:?}");
}

#[test]
fn a_store_the_system_locks_passes_the_suite() {
    let rig = Rig::new(true);
    rig.double.lock(true);
    rig.double.person_will(Person::Opens);
    suite::run_all(&rig.system, &Setup::new().with_unlock_without_secret());
    assert_eq!(rig.double.windows(), 1, "the system was asked once");
}

#[test]
fn a_store_that_is_never_locked_passes_the_suite_the_same_way() {
    let rig = Rig::new(true);
    suite::run_all(&rig.system, &Setup::new().with_unlock_without_secret());
    assert_eq!(rig.double.windows(), 0);
}
