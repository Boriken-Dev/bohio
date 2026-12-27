//! Where the items of a vault sit: the account's own folders, and its organisations with the collections it can see.
//!
//! A folder's or a collection's name nests with `/` (Bitwarden's own convention: `Work/Servers` sits in `Work`, which
//! need not exist as a folder of its own), so each is split into segments. An organisation's item sits in each of its
//! collections, under the organisation's name, or in the organisation itself when it is in no collection the account
//! can see; an item filed in one of the account's own folders sits there too.

use alloc::collections::BTreeMap;

use guacara_api::{Place, PlaceInfo, Placed, Placing};

use crate::api::{Cipher, Vault};
use crate::crypto::EncString;
use crate::{Fail, Keys, Login, item_fault};

/// The word of a folder of the account's own.
const FOLDER: &str = "folder";
/// The word of an organisation.
const ORGANISATION: &str = "organisation";
/// The word of a collection of an organisation.
const COLLECTION: &str = "collection";

/// Every place of a vault, by what names it.
pub(crate) struct Directory {
    /// Folder ids, lower-cased, and their places.
    folders: BTreeMap<String, Place>,
    /// Collection ids, lower-cased, and their places beneath their organisation's.
    collections: BTreeMap<String, Place>,
    /// Organisation ids, lower-cased, and their places: one segment, the organisation's name.
    organizations: BTreeMap<String, Place>,
    /// Every place, parents included, and what it is.
    kinds: BTreeMap<Place, &'static str>,
}

/// The segments a name that nests with `/` makes.
fn nested(name: &str) -> Place {
    Place::new(name.split('/').map(str::trim))
}

impl Directory {
    /// The places `vault` holds, decrypting folder names with the account's key and collection names with each
    /// organisation's. A collection of an organisation whose key the account does not hold is left out.
    pub(crate) fn of(vault: &Vault, keys: &mut Keys, login: Option<&Login>) -> Result<Self, Fail> {
        let mut directory = Self {
            folders: BTreeMap::new(),
            collections: BTreeMap::new(),
            organizations: BTreeMap::new(),
            kinds: BTreeMap::new(),
        };
        let organizations = vault
            .profile
            .as_ref()
            .and_then(|profile| profile.organizations.as_ref())
            .into_iter()
            .flatten();
        for organization in organizations {
            let name = organization
                .name
                .as_deref()
                .filter(|name| !name.is_empty())
                .unwrap_or(organization.id.as_str());
            let place = Place::new([name]);
            directory.note(&place, ORGANISATION);
            directory
                .organizations
                .insert(organization.id.to_lowercase(), place);
        }
        for folder in vault.folders.iter().flatten() {
            let Some(name) = folder.name.as_deref() else {
                continue;
            };
            let name = EncString::parse(name)
                .and_then(|name| name.decrypt_text(&keys.user))
                .map_err(item_fault)?;
            let place = nested(&name);
            if place.is_top() {
                continue;
            }
            directory.note(&place, FOLDER);
            directory.folders.insert(folder.id.to_lowercase(), place);
        }
        for collection in vault.collections.iter().flatten() {
            let (Some(organization), Some(name)) = (
                collection.organization_id.as_deref(),
                collection.name.as_deref(),
            ) else {
                continue;
            };
            let Some(above) = directory
                .organizations
                .get(&organization.to_lowercase())
                .cloned()
            else {
                continue;
            };
            let Some(key) = keys.organization(vault, login, organization)? else {
                continue;
            };
            let name = EncString::parse(name)
                .and_then(|name| name.decrypt_text(&key))
                .map_err(item_fault)?;
            let inner = nested(&name);
            if inner.is_top() {
                continue;
            }
            let place = Place::new(above.segments.iter().chain(&inner.segments).cloned());
            directory.note(&place, COLLECTION);
            directory
                .collections
                .insert(collection.id.to_lowercase(), place);
        }
        Ok(directory)
    }

    /// Records `place` and every place above it that is not recorded yet as `kind`.
    fn note(&mut self, place: &Place, kind: &'static str) {
        let mut at = Some(place.clone());
        while let Some(here) = at.filter(|here| !here.is_top()) {
            at = here.parent();
            self.kinds.entry(here).or_insert(kind);
        }
    }

    /// Where `cipher` sits: each collection it is in (or its organisation when it is in none the account can see),
    /// then the account's folder it is filed in.
    pub(crate) fn places_of(&self, cipher: &Cipher) -> Vec<Place> {
        let mut places: Vec<Place> = Vec::new();
        if let Some(organization) = cipher.organization_id.as_deref() {
            places.extend(
                cipher
                    .collection_ids
                    .iter()
                    .flatten()
                    .filter_map(|id| self.collections.get(&id.to_lowercase()))
                    .cloned(),
            );
            if places.is_empty()
                && let Some(place) = self.organizations.get(&organization.to_lowercase())
            {
                places.push(place.clone());
            }
        }
        if let Some(folder) = cipher
            .folder_id
            .as_deref()
            .and_then(|id| self.folders.get(&id.to_lowercase()))
        {
            places.push(folder.clone());
        }
        Place::tidy(places)
    }

    /// The places `request` asks for, each with its kind and `counts`' items directly in it; none is writable.
    pub(crate) fn placed(&self, request: &Placing, counts: &BTreeMap<Place, u64>) -> Placed {
        Placed::of(
            self.kinds
                .iter()
                .filter(|(place, _)| request.admits(place))
                .map(|(place, kind)| {
                    let mut info = PlaceInfo::new(place.clone());
                    info.kind = Some((*kind).to_owned());
                    info.items = Some(counts.get(place).copied().unwrap_or(0));
                    info
                })
                .collect(),
        )
    }
}
