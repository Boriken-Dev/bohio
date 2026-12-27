//! How an item is described: its fields' names and kinds, never their values.

use guacara_api::guatiao::ToValue;
use guacara_api::{ItemInfo, Listing, PlaceInfo};

/// `item`, one of what `listing` found, for whoever is given no value unasked (an agent, a paired machine): without its
/// user name. None when only the user name answered the query, which would tell it piece by piece.
#[must_use]
pub fn without_username(listing: &Listing, mut item: ItemInfo) -> Option<ItemInfo> {
    let found = listing.admits(&item);
    let named = item.username.take().is_some();
    (!named || !found || listing.admits(&item)).then_some(item)
}

/// A field's description: its name and kind, never its value.
#[derive(ToValue, Debug)]
#[map(crate = ::guacara_api::guatiao)]
pub struct FieldOut {
    /// Its name.
    pub name: String,
    /// What it holds, as an open word.
    pub kind: Option<String>,
    /// Whether its value is no secret.
    pub public: bool,
    /// Whether a read that names no field reads it.
    pub main: bool,
}

/// An action open on an item.
#[derive(ToValue, Debug)]
#[map(crate = ::guacara_api::guatiao)]
pub struct ActionOut {
    /// What the action is asked for by.
    pub name: String,
    /// Its name for people.
    pub title: Option<String>,
    /// Whether somebody else must approve it first.
    pub needs_approval: bool,
}

/// An item as it stands.
#[derive(ToValue, Debug)]
#[map(crate = ::guacara_api::guatiao)]
pub struct ItemOut {
    /// What a reference names it by.
    pub id: String,
    /// Its name for people.
    pub title: Option<String>,
    /// The user name it signs in as, when a public field holds it: the one value here, taken out by [`without_username`].
    pub username: Option<String>,
    /// What it is, as an open word.
    pub kind: String,
    /// Its fields.
    pub fields: Vec<FieldOut>,
    /// The hosts it is for.
    pub hosts: Vec<String>,
    /// Where it sits, each as people write a place (`Work/Servers`); none is the top.
    pub places: Vec<String>,
    /// The provider's revision of it.
    pub revision: Option<String>,
    /// How it stands, in the provider's word.
    pub status: Option<String>,
    /// Seconds until that ends.
    pub status_ends_in: Option<u64>,
    /// What can be done to it now.
    pub actions: Vec<ActionOut>,
}

/// A place: as people write it, and its segments, so a name holding a slash is never ambiguous.
#[derive(ToValue, Debug)]
#[map(crate = ::guacara_api::guatiao)]
pub struct PlaceOut {
    /// As people write it.
    pub place: String,
    /// Its names from the top.
    pub segments: Vec<String>,
    /// Its name for people, when it is not its last segment.
    pub title: Option<String>,
    /// What it is, as an open word.
    pub kind: Option<String>,
    /// Whether an item may be put there.
    pub writable: bool,
    /// How many items sit in it, when that is known.
    pub items: Option<u64>,
}

impl From<&PlaceInfo> for PlaceOut {
    fn from(info: &PlaceInfo) -> Self {
        Self {
            place: info.place.to_string(),
            segments: info.place.segments.clone(),
            title: info.title.clone(),
            kind: info.kind.clone(),
            writable: info.writable,
            items: info.items,
        }
    }
}

impl From<&ItemInfo> for ItemOut {
    fn from(item: &ItemInfo) -> Self {
        Self {
            id: item.id.clone(),
            title: item.title.clone(),
            kind: item.kind.clone(),
            fields: item
                .fields
                .iter()
                .map(|f| FieldOut {
                    name: f.name.clone(),
                    kind: Some(f.kind.clone()),
                    public: f.public,
                    main: f.main,
                })
                .collect(),
            username: item.username.clone(),
            hosts: item.hosts.clone(),
            places: item.places.iter().map(ToString::to_string).collect(),
            revision: item.revision.clone(),
            status: item.status.clone(),
            status_ends_in: item.status_ends_in,
            actions: item
                .actions
                .iter()
                .map(|a| ActionOut {
                    name: a.name.clone(),
                    title: a.title.clone(),
                    needs_approval: a.needs_approval,
                })
                .collect(),
        }
    }
}
