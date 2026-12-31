//! What a peer may do with a vault or an item, decided by lists that allow and deny: one for every vault, one for the vault, one
//! for the places the item sits in, one for the item, the nearer over the farther, and a deny over an allow beside it.

use alloc::string::String;
use alloc::vec::Vec;

use batey::acts::{
    Acl, AclError, Acts, Allowed, Child, Effect, Entry, Inherit, Person, Principal, inherited, list,
};
use guacara_api::{ItemInfo, Place, VaultInfo};

use crate::agents::names_whole;
use crate::settings::{Access, PeerSettings, Rule};

/// The acts a [`Rule`] names, beside the roles `read`, `modify` and `full`.
pub(crate) const SEE: &str = "item.see";
pub(crate) const READ: &str = "item.read";
pub(crate) const ADD: &str = "item.add";
pub(crate) const CHANGE: &str = "item.change";
pub(crate) const REMOVE: &str = "item.remove";
pub(crate) const KEY_READ: &str = "key.read";
pub(crate) const KEY_USE: &str = "key.use";
pub(crate) const SESSION_USE: &str = "session.use";
pub(crate) const PLACE: &str = "item.place";
pub(crate) const OPTIONS: &str = "item.options";
pub(crate) const LEASE: &str = "item.lease";

const ACTS: [&str; 11] = [
    SEE,
    READ,
    ADD,
    CHANGE,
    REMOVE,
    KEY_READ,
    KEY_USE,
    SESSION_USE,
    PLACE,
    OPTIONS,
    LEASE,
];

/// The acts, and the roles by the names of [`Access`].
pub(crate) fn acts() -> Result<Acts, AclError> {
    let mut acts = Acts::builder();
    for act in ACTS {
        acts = acts.act(act);
    }
    acts.role("read", [SEE, READ])
        .role("modify", ["read", ADD, CHANGE])
        .role("full", ["modify", REMOVE, KEY_READ, KEY_USE])
        .build()
}

const fn role(access: Access) -> Option<&'static str> {
    match access {
        Access::None => None,
        Access::Read => Some("read"),
        Access::Modify => Some("modify"),
        Access::Full => Some("full"),
    }
}

/// What a grant by name of a secret, or of a place to write, holds.
const OF_SECRETS: [&str; 3] = [SEE, READ, KEY_READ];
const OF_WRITE: [&str; 3] = [SEE, ADD, CHANGE];

/// An entry about the one the list is for, which what is inside inherits.
fn allow<'a>(acts: impl IntoIterator<Item = &'a str>) -> Entry {
    inside(Entry::allow(Principal::Everyone, acts))
}

fn inside(mut entry: Entry) -> Entry {
    entry.inherit = Inherit::new(true, true);
    entry
}

/// An item by its id, and where it sits: nowhere, as far as rules about places go, while that is not known.
#[derive(Clone, Copy)]
pub(crate) struct Spot<'i> {
    id: &'i str,
    places: &'i [Place],
}

impl<'i> Spot<'i> {
    pub(crate) const fn new(id: &'i str, places: &'i [Place]) -> Self {
        Self { id, places }
    }
}

impl<'i> From<&'i str> for Spot<'i> {
    fn from(id: &'i str) -> Self {
        Self::new(id, &[])
    }
}

impl<'i> From<&'i ItemInfo> for Spot<'i> {
    fn from(item: &'i ItemInfo) -> Self {
        Self::new(&item.id, &item.places)
    }
}

/// What one peer may do, by its settings.
pub(crate) struct May<'a> {
    acts: Option<&'a Acts>,
    pub(crate) settings: &'a PeerSettings,
    /// The rules about a place, the farthest from the top last.
    placed: Vec<(&'a Rule, Place)>,
}

impl<'a> May<'a> {
    /// A rule that cannot be read may have been meant to keep something from the peer, so with one it may do nothing.
    pub(crate) fn new(acts: Option<&'a Acts>, settings: &'a PeerSettings) -> Self {
        let wrong = acts.and_then(|acts| {
            let mut rules = settings.rules.iter();
            rules.find_map(|rule| unreadable(acts, rule).map(|why| (rule, why)))
        });
        if let Some((rule, why)) = &wrong {
            tracing::warn!(
                on = rule.on,
                "a rule cannot be read, and its peer may do nothing: {why}"
            );
        }
        let rules = settings.rules.iter();
        let mut placed: Vec<_> = rules
            .filter_map(|rule| Some((rule, Place::parse(rule.place.as_deref()?))))
            .collect();
        placed.sort_by_key(|(_, place)| place.segments.len());
        Self {
            acts: acts.filter(|_| wrong.is_none()),
            settings,
            placed,
        }
    }

    fn allowed(&self, list: &Acl) -> Allowed {
        self.acts
            .and_then(|acts| acts.allowed(list, &Person::default()).ok())
            .unwrap_or_default()
    }

    /// The entries of the rules about exactly `on`, whatever the place.
    fn rules(&self, on: &str) -> impl Iterator<Item = Entry> {
        let rules = self.settings.rules.iter();
        let about = rules.filter(move |rule| rule.on == on && rule.place.is_none());
        about.flat_map(said)
    }

    /// Whether `acts`, as a rule names them, hold `act`.
    fn names(&self, acts: &[String], act: &str) -> bool {
        let mut one = list();
        one.entries.push(allow(acts.iter().map(String::as_str)));
        self.allowed(&one).holds(act)
    }

    /// What the rules about places of `vault` say of what sits in `places`. It is decided place by place, so that a deeper rule about one
    /// says nothing of another.
    fn within(&self, vault: &str, places: &[Place]) -> Vec<Entry> {
        let about: Vec<_> = self
            .placed
            .iter()
            .filter(|(rule, _)| rule.on == vault)
            .collect();
        if about.is_empty() {
            return Vec::new();
        }
        let from = |place: &Place, mut begin: Acl| {
            let holding: Vec<_> = about.iter().filter(|(_, on)| on.holds(place)).collect();
            for level in holding.chunk_by(|(_, one), (_, other)| one == other) {
                begin = nearer(
                    begin,
                    level.iter().flat_map(|(rule, _)| said(rule)).collect(),
                );
            }
            self.allowed(&begin)
        };
        let mut everything = list();
        everything.entries.push(allow(ACTS));
        let mut entries = Vec::new();
        for place in places {
            let (given, left) = (from(place, list()), from(place, everything.clone()));
            let given: Vec<&str> = given.iter().collect();
            if !given.is_empty() {
                entries.push(allow(given));
            }
            let kept: Vec<&str> = ACTS.into_iter().filter(|act| !left.holds(act)).collect();
            if !kept.is_empty() {
                entries.push(inside(Entry::deny(Principal::Everyone, kept)));
            }
        }
        entries
    }

    /// Whether a rule about a place that holds `place`, or about any where none is named, allows `act` on what `instance` keeps there as
    /// `item`. It is for what is not known to be somewhere yet: what holds is said by where the item sits.
    pub(crate) fn by_place(
        &self,
        instance: &str,
        item: &str,
        place: Option<&Place>,
        act: &str,
    ) -> bool {
        let holds = |on: &str| match on.strip_prefix(instance) {
            Some("") => true,
            Some(within) => within.strip_prefix('/').is_some_and(|within| {
                item.strip_prefix(within)
                    .is_some_and(|rest| rest.starts_with('/'))
            }),
            None => false,
        };
        self.placed.iter().any(|(rule, on)| {
            holds(&rule.on)
                && place.is_none_or(|place| on.holds(place))
                && self.names(&rule.allow, act)
        })
    }

    /// The list of `instance`; with `key`, signing with its keys was granted by the instance's name.
    fn list_of(&self, instance: &str, key: bool) -> Acl {
        let mut outer = list();
        outer
            .entries
            .extend(role(self.settings.access).map(|role| allow([role])));
        let mut own = list();
        own.entries.extend(self.rules(instance));
        if names_whole(&self.settings.secrets, instance) {
            own.entries.push(allow(OF_SECRETS));
        }
        if names_whole(&self.settings.write, instance) {
            own.entries.push(allow(OF_WRITE));
        }
        if key {
            own.entries.push(allow([KEY_USE]));
        }
        inherited(&outer, Child::Container, &own, None)
    }

    /// The list around what is at `path` in `instance` and sits in `places`, whose own is `vault`: what is denied of a path is denied of
    /// all beneath it, so that a vault of another machine (`desk/personal`) is kept back by its name. An allow is about its path alone,
    /// unless it ends with `/` (`desk/personal/`), which is about all beneath it. What is denied of a place stays denied on every path.
    /// `key` is the entry that granted signing.
    fn around(
        &self,
        vault: Acl,
        instance: &str,
        (path, places): (&str, &[Place]),
        key: Option<&str>,
    ) -> Acl {
        let placed = self.within(instance, places);
        let mut kept: Vec<Entry> = placed.iter().filter(denies).cloned().collect();
        let vault = nearer(vault, placed);
        path.match_indices('/').fold(vault, |outer, (at, _)| {
            let on = format!("{instance}/{}", &path[..at]);
            let beneath = format!("{on}/");
            let is_named = |entries: &[String]| entries.contains(&beneath);
            let mut own = list();
            own.entries.extend(self.rules(&beneath));
            if is_named(&self.settings.secrets) {
                own.entries.push(allow(OF_SECRETS));
            }
            if is_named(&self.settings.write) {
                own.entries.push(allow(OF_WRITE));
            }
            if key == Some(beneath.as_str()) {
                own.entries.push(allow([KEY_USE]));
            }
            let about = self.settings.rules.iter().filter(|rule| rule.on == on);
            own.entries.extend(
                about
                    .filter(|rule| rule.place.is_none() && !rule.deny.is_empty())
                    .map(|rule| Entry::deny(Principal::Everyone, rule.deny.iter().cloned()))
                    .map(inside),
            );
            let mut placed = self.within(&on, places);
            placed.append(&mut kept);
            kept = placed.iter().filter(denies).cloned().collect();
            nearer(nearer(outer, own.entries), placed)
        })
    }

    /// The list of `item`; `key` is the entry that granted signing, where it is not the instance's name.
    fn list_of_item(&self, vault: Acl, instance: &str, item: Spot<'_>, key: Option<&str>) -> Acl {
        let around = self.around(vault, instance, (item.id, item.places), key);
        let on = format!("{instance}/{}", item.id);
        let mut own = list();
        own.entries.extend(self.rules(&on));
        let named = |entries: &[String]| !names_whole(entries, instance) && entries.contains(&on);
        if named(&self.settings.secrets) {
            own.entries.push(allow(OF_SECRETS));
        }
        // A new item goes to a vault, never to an item.
        if named(&self.settings.write) {
            own.entries.push(allow([SEE, CHANGE]));
        }
        if key.is_some_and(|entry| !entry.ends_with('/')) {
            own.entries.push(allow([KEY_USE]));
        }
        inherited(&around, Child::Item, &own, None)
    }

    /// What it may do with the whole of `instance`, or of the vault `within` it that another machine keeps; in one of its places, where
    /// `places` holds one.
    fn vault(&self, instance: &str, within: &str, places: &[Place]) -> Allowed {
        let path = match within {
            "" => String::new(),
            within => format!("{within}/"),
        };
        let vault = self.list_of(instance, false);
        self.allowed(&self.around(vault, instance, (&path, places), None))
    }

    fn item(&self, instance: &str, item: Spot<'_>) -> Allowed {
        self.allowed(&self.list_of_item(self.list_of(instance, false), instance, item, None))
    }

    /// Whether it may do `act` with `item`, as far as it is known where that sits.
    pub(crate) fn lets<'i>(&self, instance: &str, item: impl Into<Spot<'i>>, act: &str) -> bool {
        self.item(instance, item.into()).holds(act)
    }

    /// Whether it may do `act` with `item` in each of `places` by itself, or at the top where there is none.
    pub(crate) fn everywhere(
        &self,
        instance: &str,
        item: &str,
        places: &[Place],
        act: &str,
    ) -> bool {
        match places {
            [] => self.lets(instance, item, act),
            places => places
                .chunks(1)
                .all(|place| self.lets(instance, Spot::new(item, place), act)),
        }
    }

    /// Whether it may add `item`, or one that is named there where it is empty or ends with `/`, in every one of `places`.
    pub(crate) fn add(&self, instance: &str, item: &str, places: &[Place]) -> bool {
        let within = item.rsplit_once('/').map_or("", |(within, _)| within);
        match places {
            [] => self.vault(instance, within, &[]).holds(ADD),
            places => places
                .chunks(1)
                .all(|place| self.vault(instance, within, place).holds(ADD)),
        }
    }

    /// Whether anything is granted that needs a request for secrets, or one for signatures.
    pub(crate) fn secrets(&self) -> bool {
        self.acts.is_some()
            && (self.settings.access >= Access::Read || self.named().next().is_some())
    }

    pub(crate) fn signatures(&self) -> bool {
        self.acts.is_some()
            && (self.settings.access == Access::Full || !self.keys(core::iter::empty()).is_empty())
    }

    /// Whether it may sign with the key `item` of `instance`, which `entry` of its grants found: a grant may name a key by its
    /// title, and a rule names it by its id. An entry for all beneath a path signs only with what is there, and one a rule about a place
    /// brought only with what sits in it.
    pub(crate) fn sign<'i>(&self, entry: &str, instance: &str, item: impl Into<Spot<'i>>) -> bool {
        let looks = self.placed.iter().any(|(rule, _)| looked_in(rule) == entry);
        let granted = !looks || self.settings.keys.iter().any(|key| key == entry);
        let whole = !entry.contains('/');
        let vault = self.list_of(instance, granted && whole);
        let key = (granted && !whole).then_some(entry);
        self.allowed(&self.list_of_item(vault, instance, item.into(), key))
            .holds(KEY_USE)
    }

    /// The grants of keys to sign with, by the instance or by the item.
    pub(crate) fn keys(&self, vaults: impl Iterator<Item = String>) -> Vec<String> {
        let mut keys = self.settings.keys.clone();
        if self.settings.access == Access::Full {
            keys.extend(vaults);
        }
        let signs = |rule: &&Rule| rule.allow.iter().any(|act| act == KEY_USE || act == "full");
        let rules = self.settings.rules.iter();
        keys.extend(rules.filter(signs).map(looked_in));
        keys
    }

    /// What is granted by its name: instances, and items as `<instance>/<item>`.
    pub(crate) fn named(&self) -> impl Iterator<Item = &'a str> {
        let settings = self.settings;
        let rules = settings.rules.iter().filter(|rule| !rule.allow.is_empty());
        let granted = settings.secrets.iter().chain(&settings.write);
        granted
            .map(String::as_str)
            .chain(rules.map(|rule| rule.on.as_str()))
    }

    /// Whether it may know that the vault is there: it may do something with the whole of it or with an item in it.
    pub(crate) fn know(&self, instance: &str, within: &str) -> bool {
        let seen = |entry: &str| {
            let item = entry.strip_prefix(instance)?.strip_prefix('/')?;
            let inside = within.is_empty()
                || item
                    .strip_prefix(within)
                    .is_some_and(|rest| rest.starts_with('/'));
            Some(inside && self.lets(instance, item, SEE))
        };
        let vault = self.vault(instance, within, &[]);
        [SEE, READ, ADD, CHANGE, REMOVE]
            .iter()
            .any(|act| vault.holds(act))
            || self.named().any(|entry| seen(entry) == Some(true))
            || self
                .placed
                .iter()
                .any(|(rule, _)| !rule.allow.is_empty() && touches(&rule.on, instance, within))
    }

    /// Leaves of `vault`, which is `instance` or the vault it names within it, what this peer may do with every item of it,
    /// and which vault and content it is only when it may read them all.
    pub(crate) fn limit(&self, instance: &str, vault: &mut VaultInfo) {
        let within = match vault.name.as_str() {
            "" => String::new(),
            within => format!("{within}/"),
        };
        let may = self.vault(instance, &vault.name, &[]);
        let kept_from = |act: &str| {
            let rules = self.settings.rules.iter();
            let mut items = rules
                .filter(|rule| rule.place.is_none())
                .filter_map(|rule| rule.on.strip_prefix(instance)?.strip_prefix('/'));
            items.any(|item| item.starts_with(&within) && !self.lets(instance, item, act))
                || self.placed.iter().any(|(rule, _)| {
                    touches(&rule.on, instance, &vault.name) && self.names(&rule.deny, act)
                })
        };
        let every = |act: &str| may.holds(act) && !kept_from(act);
        vault.may.retain(|act| match act.as_str() {
            VaultInfo::READ => every(READ),
            VaultInfo::USE => every(KEY_USE),
            VaultInfo::ADD => may.holds(ADD),
            VaultInfo::CHANGE => every(CHANGE),
            VaultInfo::REMOVE => every(REMOVE),
            _ => false,
        });
        if !every(READ) {
            vault.id = None;
            vault.revision = None;
            vault.changed_at = None;
        }
    }
}

fn denies(entry: &&Entry) -> bool {
    entry.effect == Effect::Deny
}

/// `outer` with `entries`, which are nearer.
fn nearer(outer: Acl, entries: Vec<Entry>) -> Acl {
    if entries.is_empty() {
        return outer;
    }
    let mut own = list();
    own.entries = entries;
    inherited(&outer, Child::Container, &own, None)
}

/// The entries a rule stands for.
fn said(rule: &Rule) -> impl Iterator<Item = Entry> {
    let allow = (!rule.allow.is_empty())
        .then(|| Entry::allow(Principal::Everyone, rule.allow.iter().cloned()));
    let deny = (!rule.deny.is_empty())
        .then(|| Entry::deny(Principal::Everyone, rule.deny.iter().cloned()));
    allow.into_iter().chain(deny).map(inside)
}

/// Where the keys a rule allows to sign with are looked for: what it is on, or all of the vault whose place it is about.
fn looked_in(rule: &Rule) -> String {
    match rule.place {
        Some(_) if rule.on.contains('/') => format!("{}/", rule.on),
        _ => rule.on.clone(),
    }
}

/// Whether the vault `on` is the one `within` `instance`, holds it or is held by it.
fn touches(on: &str, instance: &str, within: &str) -> bool {
    let vault = match within {
        "" => instance.to_owned(),
        within => format!("{instance}/{within}"),
    };
    let holds = |outer: &str, inner: &str| {
        inner
            .strip_prefix(outer)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    };
    holds(on, &vault) || holds(&vault, on)
}

/// Why a rule cannot be read.
fn unreadable(acts: &Acts, rule: &Rule) -> Option<String> {
    let (instance, item) = rule
        .on
        .split_once('/')
        .map_or((rule.on.as_str(), None), |(instance, item)| {
            (instance, Some(item))
        });
    if instance.is_empty() || item == Some("") {
        return Some("`on` is a vault, or an item as `<vault>/<item>`".to_owned());
    }
    if let Some(place) = &rule.place
        && (Place::parse(place).is_top() || rule.on.ends_with('/'))
    {
        return Some("`place` is a folder or a collection of the vault `on`".to_owned());
    }
    if rule.allow.is_empty() && rule.deny.is_empty() {
        return Some("it allows and denies nothing".to_owned());
    }
    let known = |act: &&String| {
        let mut one = list();
        one.entries.push(allow([act.as_str()]));
        acts.allowed(&one, &Person::default()).is_ok()
    };
    let named = rule.allow.iter().chain(&rule.deny);
    named
        .into_iter()
        .find(|act| !known(act))
        .map(|act| format!("{act:?} is no act"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::names;

    fn words(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| (*word).to_owned()).collect()
    }

    fn rule(on: &str, allow: &[&str], deny: &[&str]) -> Rule {
        Rule {
            on: on.to_owned(),
            place: None,
            allow: words(allow),
            deny: words(deny),
        }
    }

    /// Without a rule, the level and the lists give what they say and nothing else.
    #[test]
    fn a_level_and_the_lists_mean_what_they_say() {
        let acts = acts().unwrap();
        let lists: [&[&str]; 5] = [
            &[],
            &["work"],
            &["work/a"],
            &["home/a", "wor"],
            &["work/a", "home"],
        ];
        for access in [Access::None, Access::Read, Access::Modify, Access::Full] {
            for secrets in lists {
                for write in lists {
                    let settings = PeerSettings {
                        access,
                        secrets: words(secrets),
                        write: words(write),
                        ..PeerSettings::default()
                    };
                    let may = May::new(Some(&acts), &settings);
                    for (vault, item) in [("work", "a"), ("work", "b"), ("home", "a"), ("wor", "a")]
                    {
                        let is = |entries| names(entries, vault, item);
                        let what = format!("{settings:?} {vault}/{item}");
                        let read = access >= Access::Read || is(&settings.secrets);
                        let change = access >= Access::Modify || is(&settings.write);
                        assert_eq!(may.lets(vault, item, READ), read, "{what}");
                        assert_eq!(may.lets(vault, item, CHANGE), change, "{what}");
                        assert_eq!(may.lets(vault, item, SEE), read || change, "{what}");
                        let keys = access == Access::Full || is(&settings.secrets);
                        assert_eq!(may.lets(vault, item, KEY_READ), keys, "{what}");
                        assert_eq!(
                            may.lets(vault, item, REMOVE),
                            access == Access::Full,
                            "{what}"
                        );
                        let add = access >= Access::Modify || names_whole(&settings.write, vault);
                        assert_eq!(may.add(vault, "", &[]), add, "{what}");
                        let within = |entry: &String| {
                            entry == vault || entry.starts_with(&format!("{vault}/"))
                        };
                        let know = access >= Access::Read
                            || settings.secrets.iter().chain(&settings.write).any(within);
                        assert_eq!(may.know(vault, ""), know, "{what}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_rule_keeps_back_what_is_granted_more_widely_and_the_nearest_wins() {
        let acts = acts().unwrap();
        let settings = PeerSettings {
            access: Access::Full,
            rules: vec![
                rule("work", &[], &["full"]),
                rule("work/shared", &["read"], &[]),
                rule("home/bank", &[], &["read", "key.read"]),
                rule("home/both", &["read"], &["read"]),
            ],
            ..PeerSettings::default()
        };
        let may = May::new(Some(&acts), &settings);
        assert!(
            !may.lets("work", "x", SEE)
                && !may.lets("work", "x", READ)
                && !may.add("work", "", &[])
        );
        assert!(may.lets("work", "shared", READ) && !may.lets("work", "shared", CHANGE));
        assert!(may.know("work", ""), "for the one item");
        assert!(may.lets("home", "x", READ) && may.lets("home", "x", REMOVE));
        assert!(
            !may.lets("home", "bank", SEE)
                && !may.lets("home", "bank", READ)
                && !may.lets("home", "bank", KEY_READ)
        );
        assert!(
            !may.lets("home", "both", READ),
            "a deny wins beside an allow"
        );
        assert!(may.sign("home", "home", "key") && !may.sign("work", "work", "key"));

        let every = || {
            let all = ["read", "use", "add", "change", "remove"];
            let mut vault = VaultInfo::new("", guacara_api::LockState::Unlocked);
            vault.may = words(&all);
            vault.id = Some("id".to_owned());
            vault
        };
        let (mut home, mut other) = (every(), every());
        may.limit("home", &mut home);
        assert_eq!(home.may, words(&["use", "add", "change", "remove"]));
        assert_eq!(home.id, None, "not all of it can be read");
        may.limit("other", &mut other);
        assert_eq!(other, every());
    }

    #[test]
    fn a_rule_about_a_place_is_about_all_that_sits_in_it() {
        let acts = acts().unwrap();
        let placed = |on: &str, place: &str, allow: &[&str], deny: &[&str]| Rule {
            place: Some(place.to_owned()),
            ..rule(on, allow, deny)
        };
        let settings = PeerSettings {
            rules: vec![
                placed("work", "Ops", &["modify", "key.use"], &[]),
                placed("work", "Ops/Bank", &[], &["full"]),
                placed("work", "Ops/Bank/Open", &["read"], &[]),
                placed("desk/lab", "Ops", &["read", "key.use"], &[]),
                rule("work/named", &["read"], &[]),
            ],
            ..PeerSettings::default()
        };
        let may = May::new(Some(&acts), &settings);
        let lets = |vault: &str, item: &str, places: &[&str], act: &str| {
            let places: Vec<Place> = places.iter().map(|place| Place::parse(place)).collect();
            may.lets(vault, Spot::new(item, &places), act)
        };
        for (places, reads, changes) in [
            (&["Ops"][..], true, true),
            (&["Ops/Mail"], true, true),
            (&["Ops/Bank"], false, false),
            (&["Ops/Bank/Open"], true, false),
            (&["Operations"], false, false),
            (&["ops"], false, false),
            (&["Other/Ops"], false, false),
            (&[], false, false),
            // Allowed by one of its places, whatever another says nothing about; denied by one, denied.
            (&["Other", "Ops"], true, true),
            (&["Ops/Mail", "Ops/Bank"], false, false),
            (&["Ops/Bank/Open", "Ops/Bank"], false, false),
        ] {
            assert_eq!(lets("work", "x", places, READ), reads, "{places:?}");
            assert_eq!(lets("work", "x", places, CHANGE), changes, "{places:?}");
        }
        assert!(
            lets("work", "named", &["Ops/Bank"], READ),
            "its own rule is nearer"
        );
        assert!(lets("desk", "lab/x", &["Ops"], READ) && !lets("desk", "x", &["Ops"], READ));
        assert!(!lets("desk", "labs/x", &["Ops"], READ) && !lets("home", "x", &["Ops"], READ));
        let ops = [Place::parse("Ops/New")];
        assert!(may.add("work", "", &ops) && may.add("work", "x", &ops));
        assert!(!may.add("work", "", &[]) && !may.add("work", "x", &[Place::parse("Ops/Bank")]));
        assert!(!may.add("work", "", &[ops[0].clone(), Place::parse("Else")]));

        assert!(may.secrets() && may.signatures());
        assert!(may.know("work", "") && may.know("desk", "") && may.know("desk", "lab"));
        assert!(!may.know("desk", "other") && !may.know("home", ""));
        assert_eq!(may.keys(core::iter::empty()), ["work", "desk/lab/"]);
        let ops = [Place::parse("Ops")];
        for (entry, vault, item, places, signs) in [
            ("work", "work", "key", &ops[..], true),
            ("work", "work", "key", &[], false),
            ("desk/lab/", "desk", "lab/key", &ops, true),
            ("desk/lab/", "desk", "lab/key", &[], false),
        ] {
            let held = Spot::new(item, places);
            assert_eq!(may.sign(entry, vault, held), signs, "{vault} {places:?}");
        }
    }

    #[test]
    fn a_place_kept_back_is_kept_from_whoever_has_the_vault() {
        let acts = acts().unwrap();
        let mut settings = PeerSettings {
            access: Access::Full,
            keys: words(&["work"]),
            rules: vec![Rule {
                place: Some("Bank".to_owned()),
                ..rule("work", &[], &["full"])
            }],
            ..PeerSettings::default()
        };
        let bank = [Place::parse("Bank/Cards")];
        let may = May::new(Some(&acts), &settings);
        let kept = Spot::new("x", &bank);
        assert!(!may.lets("work", kept, SEE) && !may.sign("work", "work", kept));
        assert!(may.lets("work", "x", REMOVE) && may.sign("work", "work", "x"));
        assert!(!may.add("work", "", &bank) && may.add("work", "", &[]));
        let mut told = VaultInfo::new("", guacara_api::LockState::Unlocked)
            .allowing([VaultInfo::READ, VaultInfo::ADD]);
        told.revision = Some("7".to_owned());
        may.limit("work", &mut told);
        assert_eq!((told.may, told.revision), (words(&["add"]), None));
        // A grant of one vault of another machine's opens nothing of a place that is kept back there.
        let there = PeerSettings {
            secrets: words(&["desk/lab/"]),
            rules: vec![Rule {
                place: Some("Bank".to_owned()),
                ..rule("desk", &[], &["full"])
            }],
            ..PeerSettings::default()
        };
        let may = May::new(Some(&acts), &there);
        assert!(
            !may.lets("desk", Spot::new("lab/x", &bank), READ) && may.lets("desk", "lab/x", READ)
        );
        for (on, place) in [("work", ""), ("work", "/"), ("work/", "Bank")] {
            settings.rules[0].on = on.to_owned();
            settings.rules[0].place = Some(place.to_owned());
            let may = May::new(Some(&acts), &settings);
            assert!(!may.lets("home", "x", READ), "{on} {place:?}");
        }
    }

    #[test]
    fn a_rule_gives_a_single_act() {
        let acts = acts().unwrap();
        let settings = PeerSettings {
            rules: vec![
                rule("work/key", &["key.use"], &[]),
                rule("work", &["item.see"], &[]),
            ],
            ..PeerSettings::default()
        };
        let may = May::new(Some(&acts), &settings);
        assert_eq!(may.keys(core::iter::empty()), ["work/key"]);
        assert!(may.sign("work/key", "work", "key") && may.signatures() && may.secrets());
        assert!(
            may.lets("work", "x", SEE)
                && !may.lets("work", "x", READ)
                && !may.lets("work", "key", KEY_READ)
        );
        // Granted by its title, and kept back by its id.
        let settings = PeerSettings {
            keys: words(&["work/My key"]),
            rules: vec![rule("work/key", &[], &["key.use"])],
            ..PeerSettings::default()
        };
        let may = May::new(Some(&acts), &settings);
        assert!(
            !may.sign("work/My key", "work", "key") && may.sign("work/My key", "work", "other")
        );
    }

    #[test]
    fn a_rule_that_cannot_be_read_leaves_nothing() {
        let acts = acts().unwrap();
        for wrong in [
            rule("", &[], &["full"]),
            rule("/x", &[], &["full"]),
            rule("work/", &[], &["full"]),
            rule("work", &[], &[]),
            rule("work", &[], &["item.reed"]),
            rule("work", &["everything"], &[]),
        ] {
            let settings = PeerSettings {
                access: Access::Full,
                keys: words(&["work"]),
                rules: vec![wrong.clone()],
                ..PeerSettings::default()
            };
            let may = May::new(Some(&acts), &settings);
            assert!(
                !may.lets("home", "x", READ) && !may.know("home", ""),
                "{wrong:?}"
            );
            assert!(!may.sign("work", "work", "x") && !may.secrets() && !may.signatures());
        }
        let full = PeerSettings {
            access: Access::Full,
            ..PeerSettings::default()
        };
        assert!(!May::new(None, &full).lets("home", "x", READ));
    }

    /// `desk/lab/` is one vault of another machine, in every list, and no other of them.
    #[test]
    fn a_vault_within_another_machines_is_granted_alone() {
        let acts = acts().unwrap();
        let settings = PeerSettings {
            secrets: words(&["desk/lab/"]),
            write: words(&["desk/lab/"]),
            keys: words(&["desk/lab/"]),
            rules: vec![
                rule("desk/lab/bank", &[], &["full"]),
                rule("desk/lab/deep", &[], &["full"]),
                rule("desk/safe/", &["read"], &[]),
            ],
            ..PeerSettings::default()
        };
        let may = May::new(Some(&acts), &settings);
        assert!(may.lets("desk", "lab/mail", READ) && may.lets("desk", "lab/a/b", READ));
        assert!(may.lets("desk", "lab/mail", CHANGE) && !may.lets("desk", "lab/mail", REMOVE));
        assert!(
            may.add("desk", "lab/", &[])
                && !may.add("desk", "", &[])
                && !may.add("desk", "safe/", &[])
        );
        assert!(may.lets("desk", "safe/mail", READ) && !may.lets("desk", "safe/mail", CHANGE));
        for kept in [
            "lab",
            "lab/bank",
            "lab/deep/x",
            "laboratory/mail",
            "other/mail",
        ] {
            assert!(
                !may.lets("desk", kept, SEE) && !may.lets("desk", kept, READ),
                "{kept}"
            );
            assert!(!may.sign("desk/lab/", "desk", kept), "{kept}");
        }
        assert!(
            may.sign("desk/lab/", "desk", "lab/key") && !may.sign("desk/lab/", "home", "lab/key")
        );
        assert!(may.know("desk", "") && may.know("desk", "lab") && may.know("desk", "safe"));
        assert!(!may.know("desk", "other") && !may.know("home", ""));
        // Kept back by its name, whatever is granted beside it.
        let settings = PeerSettings {
            secrets: words(&["desk/lab/"]),
            rules: vec![rule("desk/lab", &[], &["full"])],
            ..PeerSettings::default()
        };
        assert!(!May::new(Some(&acts), &settings).lets("desk", "lab/mail", READ));
    }

    #[test]
    fn what_is_denied_of_a_path_is_denied_of_all_beneath_it() {
        let acts = acts().unwrap();
        let settings = PeerSettings {
            access: Access::Modify,
            rules: vec![
                rule("desk/personal", &[], &["full"]),
                rule("desk/personal/wifi", &["read"], &[]),
                rule("desk/open", &["key.read"], &[]),
            ],
            ..PeerSettings::default()
        };
        let may = May::new(Some(&acts), &settings);
        assert!(!may.lets("desk", "personal/mail", SEE) && !may.lets("desk", "personal/a/b", SEE));
        assert!(!may.add("desk", "personal/", &[]) && !may.add("desk", "personal/new", &[]));
        assert!(
            may.lets("desk", "personal/wifi", READ),
            "its own rule is nearer"
        );
        for (item, reads) in [("personally/mail", true), ("work/mail", true)] {
            assert_eq!(may.lets("desk", item, READ), reads, "{item}");
        }
        assert!(may.add("desk", "work/", &[]) && may.add("desk", "", &[]));
        assert!(
            !may.lets("desk", "open/key", KEY_READ),
            "an allow is about its path"
        );
        assert!(may.know("desk", "work") && may.know("desk", "personal"));
        let mut told = VaultInfo::new("personal", guacara_api::LockState::Unlocked)
            .allowing([VaultInfo::READ, VaultInfo::ADD]);
        may.limit("desk", &mut told);
        assert!(told.may.is_empty());
        let mut told = VaultInfo::new("work", guacara_api::LockState::Unlocked).allowing([
            VaultInfo::READ,
            VaultInfo::ADD,
            VaultInfo::REMOVE,
        ]);
        may.limit("desk", &mut told);
        assert_eq!(told.may, [VaultInfo::READ, VaultInfo::ADD]);
    }
}
