//! What a peer may do with a vault or an item, decided by lists that allow and deny: one for every vault, one for the vault, one
//! for the item, the nearer over the farther, and a deny over an allow beside it.

use alloc::string::String;

use batey::acts::{
    Acl, AclError, Acts, Allowed, Child, Entry, Inherit, Person, Principal, inherited, list,
};
use guacara_api::VaultInfo;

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

/// The acts, and the roles by the names of [`Access`].
pub(crate) fn acts() -> Result<Acts, AclError> {
    let mut acts = Acts::builder();
    for act in [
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
    ] {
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

/// What one peer may do, by its settings.
pub(crate) struct May<'a> {
    acts: Option<&'a Acts>,
    pub(crate) settings: &'a PeerSettings,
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
        Self {
            acts: acts.filter(|_| wrong.is_none()),
            settings,
        }
    }

    fn allowed(&self, list: &Acl) -> Allowed {
        self.acts
            .and_then(|acts| acts.allowed(list, &Person::default()).ok())
            .unwrap_or_default()
    }

    /// The entries of the rules about exactly `on`.
    fn rules(&self, on: &str) -> impl Iterator<Item = Entry> {
        let about = self.settings.rules.iter().filter(move |rule| rule.on == on);
        about.flat_map(|rule| {
            let allow = (!rule.allow.is_empty())
                .then(|| Entry::allow(Principal::Everyone, rule.allow.iter().cloned()));
            let deny = (!rule.deny.is_empty())
                .then(|| Entry::deny(Principal::Everyone, rule.deny.iter().cloned()));
            allow.into_iter().chain(deny).map(inside)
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

    /// The list around what is at `path` in `instance`, whose own is `vault`: what is denied of a path is denied of all beneath
    /// it, so that a vault of another machine (`desk/personal`) is kept back by its name. An allow is about its path alone, unless
    /// it ends with `/` (`desk/personal/`), which is about all beneath it. `key` is the entry that granted signing.
    fn around(&self, vault: Acl, instance: &str, path: &str, key: Option<&str>) -> Acl {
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
                    .filter(|rule| !rule.deny.is_empty())
                    .map(|rule| Entry::deny(Principal::Everyone, rule.deny.iter().cloned()))
                    .map(inside),
            );
            if own.entries.is_empty() {
                return outer;
            }
            inherited(&outer, Child::Container, &own, None)
        })
    }

    /// The list of `item`; `key` is the entry that granted signing, where it is not the instance's name.
    fn list_of_item(&self, vault: Acl, instance: &str, item: &str, key: Option<&str>) -> Acl {
        let around = self.around(vault, instance, item, key);
        let on = format!("{instance}/{item}");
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

    /// What it may do with the whole of `instance`, or of the vault `within` it that another machine keeps.
    fn vault(&self, instance: &str, within: &str) -> Allowed {
        let vault = self.list_of(instance, false);
        self.allowed(&match within {
            "" => vault,
            within => self.around(vault, instance, &format!("{within}/"), None),
        })
    }

    fn item(&self, instance: &str, item: &str) -> Allowed {
        self.allowed(&self.list_of_item(self.list_of(instance, false), instance, item, None))
    }

    pub(crate) fn read(&self, instance: &str, item: &str) -> bool {
        self.item(instance, item).holds(READ)
    }

    /// Whether an item of kind `session`, or whose kind is not said, is one for it: only a rule gives that, no level does.
    pub(crate) fn sessions(&self, instance: &str, item: &str) -> bool {
        self.item(instance, item).holds(SESSION_USE)
    }

    /// Whether a rule gives `act`, one of those no level has. A new item goes by its vault.
    pub(crate) fn beyond(&self, instance: &str, item: &str, act: &str) -> bool {
        self.item(instance, item).holds(act)
    }

    /// Whether it may read a private key: by full access, or where it is granted the item by name.
    pub(crate) fn read_keys(&self, instance: &str, item: &str) -> bool {
        self.item(instance, item).holds(KEY_READ)
    }

    pub(crate) fn change(&self, instance: &str, item: &str) -> bool {
        self.item(instance, item).holds(CHANGE)
    }

    pub(crate) fn remove(&self, instance: &str, item: &str) -> bool {
        self.item(instance, item).holds(REMOVE)
    }

    /// Whether it may add `item`, or one that is named there where it is empty or ends with `/`.
    pub(crate) fn add(&self, instance: &str, item: &str) -> bool {
        let within = item.rsplit_once('/').map_or("", |(within, _)| within);
        self.vault(instance, within).holds(ADD)
    }

    /// Whether it may know that the item is there.
    pub(crate) fn see(&self, instance: &str, item: &str) -> bool {
        self.item(instance, item).holds(SEE)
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
    /// title, and a rule names it by its id. An entry for all beneath a path signs only with what is there.
    pub(crate) fn sign(&self, entry: &str, instance: &str, item: &str) -> bool {
        let whole = !entry.contains('/');
        let vault = self.list_of(instance, whole);
        self.allowed(&self.list_of_item(vault, instance, item, (!whole).then_some(entry)))
            .holds(KEY_USE)
    }

    /// The grants of keys to sign with, by the instance or by the item.
    pub(crate) fn keys(&self, vaults: impl Iterator<Item = String>) -> Vec<String> {
        let mut keys = self.settings.keys.clone();
        if self.settings.access == Access::Full {
            keys.extend(vaults);
        }
        keys.extend(self.allowing(&[KEY_USE, "full"]).map(ToOwned::to_owned));
        keys
    }

    /// What the rules name that allow one of `acts`.
    fn allowing(&self, acts: &[&str]) -> impl Iterator<Item = &'a str> {
        let rules = self.settings.rules.iter();
        rules
            .filter(|rule| rule.allow.iter().any(|act| acts.contains(&act.as_str())))
            .map(|rule| rule.on.as_str())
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
            Some(inside && self.see(instance, item))
        };
        let vault = self.vault(instance, within);
        [SEE, READ, ADD, CHANGE, REMOVE]
            .iter()
            .any(|act| vault.holds(act))
            || self.named().any(|entry| seen(entry) == Some(true))
    }

    /// Leaves of `vault`, which is `instance` or the vault it names within it, what this peer may do with every item of it,
    /// and which vault and content it is only when it may read them all.
    pub(crate) fn limit(&self, instance: &str, vault: &mut VaultInfo) {
        let within = match vault.name.as_str() {
            "" => String::new(),
            within => format!("{within}/"),
        };
        let may = self.vault(instance, &vault.name);
        let kept_from = |act: &str| {
            let rules = self.settings.rules.iter();
            let mut items =
                rules.filter_map(|rule| rule.on.strip_prefix(instance)?.strip_prefix('/'));
            items.any(|item| item.starts_with(&within) && !self.item(instance, item).holds(act))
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
                        assert_eq!(may.read(vault, item), read, "{what}");
                        assert_eq!(may.change(vault, item), change, "{what}");
                        assert_eq!(may.see(vault, item), read || change, "{what}");
                        let keys = access == Access::Full || is(&settings.secrets);
                        assert_eq!(may.read_keys(vault, item), keys, "{what}");
                        assert_eq!(may.remove(vault, item), access == Access::Full, "{what}");
                        let add = access >= Access::Modify || names_whole(&settings.write, vault);
                        assert_eq!(may.add(vault, ""), add, "{what}");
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
        assert!(!may.see("work", "x") && !may.read("work", "x") && !may.add("work", ""));
        assert!(may.read("work", "shared") && !may.change("work", "shared"));
        assert!(may.know("work", ""), "for the one item");
        assert!(may.read("home", "x") && may.remove("home", "x"));
        assert!(
            !may.see("home", "bank") && !may.read("home", "bank") && !may.read_keys("home", "bank")
        );
        assert!(!may.read("home", "both"), "a deny wins beside an allow");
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
        assert!(may.see("work", "x") && !may.read("work", "x") && !may.read_keys("work", "key"));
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
            assert!(!may.read("home", "x") && !may.know("home", ""), "{wrong:?}");
            assert!(!may.sign("work", "work", "x") && !may.secrets() && !may.signatures());
        }
        let full = PeerSettings {
            access: Access::Full,
            ..PeerSettings::default()
        };
        assert!(!May::new(None, &full).read("home", "x"));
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
        assert!(may.read("desk", "lab/mail") && may.read("desk", "lab/a/b"));
        assert!(may.change("desk", "lab/mail") && !may.remove("desk", "lab/mail"));
        assert!(may.add("desk", "lab/") && !may.add("desk", "") && !may.add("desk", "safe/"));
        assert!(may.read("desk", "safe/mail") && !may.change("desk", "safe/mail"));
        for kept in [
            "lab",
            "lab/bank",
            "lab/deep/x",
            "laboratory/mail",
            "other/mail",
        ] {
            assert!(!may.see("desk", kept) && !may.read("desk", kept), "{kept}");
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
        assert!(!May::new(Some(&acts), &settings).read("desk", "lab/mail"));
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
        assert!(!may.see("desk", "personal/mail") && !may.see("desk", "personal/a/b"));
        assert!(!may.add("desk", "personal/") && !may.add("desk", "personal/new"));
        assert!(may.read("desk", "personal/wifi"), "its own rule is nearer");
        for (item, reads) in [("personally/mail", true), ("work/mail", true)] {
            assert_eq!(may.read("desk", item), reads, "{item}");
        }
        assert!(may.add("desk", "work/") && may.add("desk", ""));
        assert!(
            !may.read_keys("desk", "open/key"),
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
