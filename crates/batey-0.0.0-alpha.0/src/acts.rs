//! What somebody may do with one row of a store: roles, and single acts beside them.
//!
//! The application names its acts and its roles once ([`Acts`]). A row, or a group of rows, has a list ([`Acl`]) whose entries
//! allow or deny them to somebody. A role is a name for several acts and nothing above them, so a role with one act more, or one
//! less, is one more entry.
//!
//! What no entry names is not allowed, and a list that cannot be read allows nothing.

use std::collections::BTreeSet;

pub use coqui_access::{Person, Subject};
pub use coqui_access_acl::{Acl, AclError, Child, Effect, Entry, Inherit, Mode, Principal};
use coqui_access_acl::{Context, Rights, RightsSchema, RightsSchemaBuilder};

/// The acts and the roles of an application. They share one space of names.
#[derive(Debug, Clone)]
pub struct Acts {
    schema: RightsSchema,
}

/// Names the acts, and then the roles over them.
#[derive(Debug)]
#[must_use]
pub struct ActsBuilder(RightsSchemaBuilder);

impl ActsBuilder {
    /// One act. The order they are named in is the order they are listed in.
    pub fn act(self, name: &str) -> Self {
        Self(self.0.right(name))
    }

    /// The role `name`, which holds `members`: acts, and roles that were named before it.
    pub fn role<'a>(self, name: &str, members: impl IntoIterator<Item = &'a str>) -> Self {
        Self(self.0.alias(name, members))
    }

    /// The acts.
    ///
    /// # Errors
    ///
    /// [`AclError`] for a name that is empty or used twice, and for a role over a name that is no act and no earlier role.
    pub fn build(self) -> Result<Acts, AclError> {
        self.0.build().map(|schema| Acts { schema })
    }
}

impl Acts {
    /// Nothing named yet.
    pub fn builder() -> ActsBuilder {
        ActsBuilder(RightsSchema::builder())
    }

    /// What an entry may name: to check a list, or to show a form for one.
    #[must_use]
    pub const fn names(&self) -> &RightsSchema {
        &self.schema
    }

    /// What `list` allows `person`.
    ///
    /// # Errors
    ///
    /// [`AclError`] for a list that cannot be read, such as one that names an act of a later version: allow nothing then.
    pub fn allowed(&self, list: &Acl, person: &Person) -> Result<Allowed, AclError> {
        let mut list = list.clone();
        if list.mode == Mode::Ordered {
            list.canonicalize();
        }
        let context = Context::new(&self.schema).person(person);
        let granted = list.check(&context, &Rights::default())?.granted;
        Ok(Allowed::these(self.schema.names(&granted)))
    }
}

/// A list with nobody on it, in which a deny wins over an allow beside it wherever each stands.
#[must_use]
pub fn list() -> Acl {
    Acl::new(Mode::Ordered)
}

/// The list of a row or a group inside another group: its `own` entries and what it has from `outer`, the list of the group around
/// it. A deny there wins over an allow there, and an own entry is nearer than both.
#[must_use]
pub fn inherited(outer: &Acl, child: Child, own: &Acl, creator: Option<&Subject>) -> Acl {
    let mut outer = outer.clone();
    // The order counts in the list that is made, whatever mode this one is read in.
    if own.mode == Mode::Ordered {
        outer.canonicalize();
    }
    outer.inherited_by(child, own, creator)
}

/// What somebody may do with one row. The default is nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Allowed(BTreeSet<String>);

impl Allowed {
    /// These, such as the ones the other side told. One this program does not know is kept, to be shown, and holds nothing it asks
    /// for.
    pub fn these(acts: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self(acts.into_iter().map(Into::into).collect())
    }

    /// Whether `act` is one of them.
    #[must_use]
    pub fn holds(&self, act: &str) -> bool {
        self.0.contains(act)
    }

    /// Whether there is nothing.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Each, by name.
    pub fn iter(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(String::as_str)
    }

    /// Those that `other` holds too: what is left when a store passes on another's row.
    #[must_use]
    pub fn and(&self, other: &Self) -> Self {
        Self(self.0.intersection(&other.0).cloned().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A library that lends books.
    fn acts() -> Acts {
        Acts::builder()
            .act("see")
            .act("borrow")
            .act("mend")
            .role("reader", ["see", "borrow"])
            .role("keeper", ["reader", "mend"])
            .build()
            .unwrap()
    }

    fn person(id: &str, groups: &[&str]) -> Person {
        Person {
            id: id.to_owned(),
            name: id.to_owned(),
            groups: groups.iter().map(|group| (*group).to_owned()).collect(),
            ..Person::default()
        }
    }

    fn allow(who: &str, acts: &[&str]) -> Entry {
        let who: Principal = who.parse().unwrap();
        Entry::allow(who, acts.iter().map(|act| (*act).to_owned()))
    }

    fn deny(who: &str, acts: &[&str]) -> Entry {
        let who: Principal = who.parse().unwrap();
        Entry::deny(who, acts.iter().map(|act| (*act).to_owned()))
    }

    #[test]
    fn a_role_is_its_acts_and_an_entry_beside_it_adds_one_or_takes_one() {
        let list = list()
            .entry(allow("group:town", &["reader"]))
            .entry(allow("person:ann", &["mend"]))
            .entry(deny("person:bob", &["borrow"]));
        let may = |id: &str, groups: &[&str]| {
            let allowed = acts().allowed(&list, &person(id, groups)).unwrap();
            allowed.iter().map(str::to_owned).collect::<Vec<_>>()
        };
        assert_eq!(may("ann", &["town"]), ["borrow", "mend", "see"]);
        assert_eq!(may("bob", &["town"]), ["see"]);
        assert!(may("eve", &[]).is_empty());
    }

    #[test]
    fn somebody_is_known_by_the_key_that_was_proved() {
        let key = "sha256:9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";
        let list = list().entry(allow(&format!("person:{key}"), &["keeper"]));
        let acts = acts();
        assert!(
            acts.allowed(&list, &person(key, &[]))
                .unwrap()
                .holds("mend")
        );
        // A name is what somebody says of themselves.
        let mut named = person("sha256:00", &[]);
        named.name = key.to_owned();
        assert!(acts.allowed(&list, &named).unwrap().is_empty());
    }

    #[test]
    fn a_list_with_an_act_nobody_named_allows_nothing() {
        let list = list().entry(allow("person:ann", &["see", "fly"]));
        assert!(acts().allowed(&list, &person("ann", &[])).is_err());
        assert!(
            Acts::builder()
                .act("see")
                .role("see", ["see"])
                .build()
                .is_err()
        );
        assert!(
            Acts::builder()
                .act("see")
                .role("keeper", ["reader"])
                .role("reader", ["see"])
                .build()
                .is_err()
        );
    }

    #[test]
    fn a_deny_of_the_group_around_holds_within_until_something_nearer_allows() {
        let everywhere = Inherit::new(true, true);
        let shelf = list()
            .entry(allow("group:town", &["keeper"]).inherit(everywhere))
            .entry(deny("person:bob", &["mend"]).inherit(everywhere));
        let bob = person("bob", &["town"]);
        let holds = |acl: &Acl| acts().allowed(acl, &bob).unwrap().holds("mend");
        let book = inherited(&shelf, Child::Item, &list(), None);
        assert!(!holds(&shelf) && !holds(&book));
        let own = list().entry(allow("person:bob", &["mend"]));
        assert!(holds(&inherited(&shelf, Child::Item, &own, None)));
    }

    #[test]
    fn what_is_passed_on_is_what_both_allow() {
        let told = Allowed::these(["see", "borrow", "fly"]);
        let own = Allowed::these(["see", "mend"]);
        assert_eq!(told.and(&own), Allowed::these(["see"]));
        assert!(told.iter().any(|act| act == "fly"));
    }
}
