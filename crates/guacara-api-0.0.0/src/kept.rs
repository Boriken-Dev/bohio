//! One item as a provider that keeps items of its own holds it, and the rules every such provider follows: which field is
//! the main one, what a listing says, what a write leaves and when it conflicts.
//!
//! Where the items are kept, their ids and the counter their revisions come from stay the provider's.

use alloc::borrow::ToOwned;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use guatiao::library::ProviderError;
use guatiao::{FromValue, Secret, ToValue};

use crate::error::bad_value;
use crate::model::{
    EXPIRES_AT, Field, FieldInfo, ItemInfo, Outcome, Place, Read, Reading, Removing, USERNAME,
    USES_AT_ONCE, Writing, Written,
};

/// One field of a [`KeptItem`]. Stores hold it by the names of its fields here.
#[derive(ToValue, FromValue, Debug, Clone)]
#[non_exhaustive]
pub struct KeptField {
    /// Its name, unique in the item.
    pub name: String,
    /// What it holds.
    pub value: Secret<String>,
    /// What it is, in the words of [`FieldInfo::kind`].
    pub kind: String,
    /// Whether its value may be shown.
    pub public: bool,
    /// How the value is written when it is not text.
    pub encoding: Option<String>,
}

impl From<&Field> for KeptField {
    /// The field as it is kept; one that names no kind has the kind its name says.
    fn from(field: &Field) -> Self {
        Self {
            name: field.name.clone(),
            value: field.value.clone(),
            kind: field
                .kind
                .clone()
                .unwrap_or_else(|| kind_by_name(&field.name).to_owned()),
            public: field.public,
            encoding: field.encoding.clone(),
        }
    }
}

impl From<&KeptField> for Field {
    fn from(kept: &KeptField) -> Self {
        let mut field = Field::new(kept.name.as_str(), kept.value.expose().as_str());
        field.kind = Some(kept.kind.clone());
        field.public = kept.public;
        field.encoding.clone_from(&kept.encoding);
        field
    }
}

impl KeptField {
    /// Whether a read that names no field may answer it: never a seed or a private key.
    fn may_be_main(&self) -> bool {
        self.kind != "totp_seed" && self.kind != "key"
    }
}

/// One item, without its id. Stores hold it by the names of its fields here.
#[derive(ToValue, FromValue, Debug, Clone)]
#[non_exhaustive]
pub struct KeptItem {
    /// What a person calls it.
    pub title: Option<String>,
    /// What it is, in the words of [`ItemInfo::kind`].
    pub kind: String,
    /// The hosts it is for.
    pub hosts: Vec<String>,
    /// Its fields, in the order they were first written.
    pub fields: Vec<KeptField>,
    /// The revision it is at.
    pub revision: u64,
    /// Where it sits, tidied; none is the top.
    #[map(default)]
    pub places: Vec<Place>,
}

impl KeptItem {
    /// A login with no field, at `revision`.
    #[must_use]
    pub fn new(revision: u64) -> Self {
        Self {
            title: None,
            kind: "login".to_owned(),
            hosts: Vec::new(),
            fields: Vec::new(),
            revision,
            places: Vec::new(),
        }
    }

    /// The field a read that names none reads: the password, else the first secret field that is no seed or key.
    #[must_use]
    pub fn main(&self) -> Option<&KeptField> {
        let mut may = self.fields.iter().filter(|field| field.may_be_main());
        may.clone()
            .find(|field| field.name == "password")
            .or_else(|| may.find(|field| !field.public))
    }

    /// The value of the public field `name`.
    fn public(&self, name: &str) -> Option<&String> {
        self.fields
            .iter()
            .find(|field| field.public && field.name == name)
            .map(|field| field.value.expose())
    }

    /// How many may use it at once, when its public field [`USES_AT_ONCE`] says so.
    #[must_use]
    pub fn uses_at_once(&self) -> Option<u64> {
        self.public(USES_AT_ONCE)?.trim().parse().ok()
    }

    /// What `request` asks of it, under no lease: the fields named that are there, or the main one when none is named.
    #[must_use]
    pub fn read(&self, request: &Reading) -> Read {
        let revision = self.revision.to_string();
        if request.unless_revision.as_deref() == Some(revision.as_str()) {
            return Read::unchanged(revision);
        }
        let fields = if request.fields.is_empty() {
            self.main().map(Field::from).into_iter().collect()
        } else {
            request
                .fields
                .iter()
                .filter_map(|name| self.fields.iter().find(|field| field.name == *name))
                .map(Field::from)
                .collect()
        };
        Read::of(fields).with_revision(revision, None, None)
    }

    /// What a listing says of it as item `id`: names, kinds, places and its revision, and no value but a public user name
    /// and end.
    #[must_use]
    pub fn info(&self, id: &str) -> ItemInfo {
        let main = self.main().map(|field| field.name.as_str());
        let fields = self
            .fields
            .iter()
            .map(|field| {
                let mut info = FieldInfo::new(field.name.as_str(), field.kind.as_str());
                info.public = field.public;
                info.main = main == Some(field.name.as_str());
                info.encoding.clone_from(&field.encoding);
                info
            })
            .collect();
        ItemInfo::new(id, self.kind.as_str())
            .with_title(self.title.clone())
            .with_username(self.public(USERNAME).cloned())
            .with_expires_at(self.public(EXPIRES_AT).cloned())
            .with_fields(fields, self.hosts.clone())
            .with_revision(self.revision.to_string())
            .with_places(self.places.clone())
    }

    /// Takes over what `request` says and is at `revision` from now on. What the request leaves out stays, and a field is
    /// dropped before one of its name is written.
    pub fn apply(&mut self, request: &Writing, revision: u64) {
        self.revision = revision;
        if request.title.is_some() {
            self.title.clone_from(&request.title);
        }
        if let Some(kind) = &request.kind {
            self.kind.clone_from(kind);
        }
        if let Some(hosts) = &request.hosts {
            self.hosts.clone_from(hosts);
        }
        if let Some(places) = &request.places {
            self.places = Place::tidy(places.clone());
        }
        self.fields
            .retain(|field| !request.drop.contains(&field.name));
        for field in &request.fields {
            let new = KeptField::from(field);
            match self.fields.iter_mut().find(|kept| kept.name == new.name) {
                Some(kept) => *kept = new,
                None => self.fields.push(new),
            }
        }
    }
}

/// Whether `request` can be kept at all, by a provider that takes no options.
///
/// # Errors
///
/// A bad value for an empty item id, a field with no name, or options.
pub fn check_write(request: &Writing) -> Result<(), ProviderError> {
    if request.item.as_deref() == Some("") {
        return Err(bad_value("an item needs an id"));
    }
    if request.fields.iter().any(|field| field.name.is_empty()) {
        return Err(bad_value("a field needs a name"));
    }
    if request.options.is_some() {
        return Err(bad_value("this provider takes no options"));
    }
    Ok(())
}

/// The conflict that keeps `request` from being written over an item at revision `current`, or over none.
#[must_use]
pub fn write_conflict(request: &Writing, current: Option<u64>) -> Option<Written> {
    if request.create_only && current.is_some() {
        return Some(conflict("the item is already there", current));
    }
    expected(request.expect.as_deref(), current)
}

/// The conflict that keeps `request` from removing an item at revision `current`.
#[must_use]
pub fn remove_conflict(request: &Removing, current: u64) -> Option<Written> {
    expected(request.expect.as_deref(), Some(current))
}

fn expected(expect: Option<&str>, current: Option<u64>) -> Option<Written> {
    let expect = expect?;
    (current.map(|revision| revision.to_string()).as_deref() != Some(expect))
        .then(|| conflict("the item is not at the revision named", current))
}

fn conflict(why: &str, current: Option<u64>) -> Written {
    Written::not(
        Outcome::Conflict,
        why,
        current.map(|revision| revision.to_string()),
    )
}

/// The kind of a field whose writer named none.
fn kind_by_name(name: &str) -> &'static str {
    match name {
        "password" => "password",
        "url" => "url",
        "totp" => "totp",
        "totp_seed" => "totp_seed",
        "private_key" => "key",
        _ => "text",
    }
}

#[cfg(test)]
mod tests {
    use guatiao::{Map, Value};

    use super::*;

    fn keys(value: &Value) -> Vec<String> {
        let map = Map::from_value(value).unwrap_or_default();
        let mut keys: Vec<String> = map.iter().map(|entry| entry.key().to_owned()).collect();
        keys.sort();
        keys
    }

    fn item() -> KeptItem {
        let mut field = Field::new("password", "marker");
        field.encoding = Some("base64".to_owned());
        let write = Writing {
            title: Some("One".to_owned()),
            fields: Vec::from([field]),
            ..Writing::default()
        };
        let mut item = KeptItem::new(1);
        item.apply(&write, 2);
        item
    }

    /// Stores already written hold these names.
    #[test]
    fn an_item_is_kept_by_the_names_stores_hold() {
        let item = item();
        let value = item.to_value().expect("an item is a value");
        assert_eq!(
            keys(&value),
            ["fields", "hosts", "kind", "places", "revision", "title"]
        );
        let field = item.fields[0].to_value().expect("a field is a value");
        assert_eq!(
            keys(&field),
            ["encoding", "kind", "name", "public", "value"]
        );
    }

    #[test]
    fn the_main_field_is_the_password_wherever_it_stands_and_never_a_seed_or_a_key() {
        let mut item = KeptItem::new(1);
        for (name, public) in [("private_key", false), ("totp_seed", false), ("url", true)] {
            let mut field = Field::new(name, "x");
            field.public = public;
            item.fields.push(KeptField::from(&field));
        }
        assert!(item.main().is_none());
        for name in ["pin", "password"] {
            item.fields.push(KeptField::from(&Field::new(name, "x")));
            assert_eq!(item.main().map(|field| field.name.as_str()), Some(name));
        }
    }

    #[test]
    fn a_write_over_another_revision_or_over_what_is_there_conflicts() {
        let mut write = Writing::default();
        assert!(write_conflict(&write, Some(3)).is_none());
        write.expect = Some("3".to_owned());
        assert!(write_conflict(&write, Some(3)).is_none());
        for current in [None, Some(4)] {
            let conflict = write_conflict(&write, current).expect("a conflict");
            assert_eq!(conflict.outcome, Outcome::Conflict);
            assert_eq!(conflict.revision, current.map(|at| at.to_string()));
        }
        write.expect = None;
        write.create_only = true;
        assert!(write_conflict(&write, None).is_none());
        assert!(write_conflict(&write, Some(1)).is_some());
    }

    #[test]
    fn nothing_printed_of_an_item_holds_a_value() {
        assert!(!alloc::format!("{:?}", item()).contains("marker"));
    }
}
