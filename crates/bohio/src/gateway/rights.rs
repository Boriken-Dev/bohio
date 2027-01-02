//! What a person may do on a machine a gateway leads to: grant roles, and single acts beside them.
//!
//! A machine has an access list ([`Acl`], read in Windows' order): entries that allow or deny rights to a person or a group. A
//! right is one act: each [`Permission`] a machine's node knows, and the acts of the gateway itself ([`SEE`],
//! [`CHANGE_MACHINE`], [`CHANGE_MACHINES`], [`CHANGE_ACCESS`]). A [`Role`] is a name for several rights and nothing above
//! them, so `operator` with one more act, or one less, is one more entry. An application ties its own roles to these four, and
//! says with [`Roles::least`] where its roles allow more or less than by default.

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};

pub use coqui_access::Person;
pub use coqui_access::Subject;
pub use coqui_access_acl::{Acl, AclError, Child, Effect, Entry, Inherit, Mode, Principal};
use coqui_access_acl::{Context, Rights, RightsSchema};

use crate::policy::{Grant, Permission};

/// To have the machine in the list.
pub const SEE: &str = "machine.see";
/// To change how the machine is reached: its address, its credentials, its options. A credential is replaced, never read.
pub const CHANGE_MACHINE: &str = "machine.change";
/// To add machines and remove them.
pub const CHANGE_MACHINES: &str = "machines.change";
/// To say who may do what.
pub const CHANGE_ACCESS: &str = "access.change";

/// A grant role. Each holds what the one before it does; the acts named here are the default ([`Roles::default`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum Role {
    /// Sees the machine, watches and hears its screen. Starts nothing, types nothing and reads no file.
    Viewer,
    /// Does everything on the machine.
    Operator,
    /// Changes how the machine is reached too.
    Admin,
    /// Adds and removes machines and says who may do what too.
    Owner,
}

impl Role {
    /// Every role, the least first.
    pub const ALL: [Self; 4] = [Self::Viewer, Self::Operator, Self::Admin, Self::Owner];

    /// The word an entry's rights use for it.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Viewer => "viewer",
            Self::Operator => "operator",
            Self::Admin => "admin",
            Self::Owner => "owner",
        }
    }

    /// The role named `name`.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|role| role.name() == name)
    }

    /// The gateway's own acts it adds to those of the role before it.
    const fn adds(self) -> &'static [&'static str] {
        match self {
            Self::Viewer => &[SEE],
            Self::Operator => &[],
            Self::Admin => &[CHANGE_MACHINE],
            Self::Owner => &[CHANGE_MACHINES, CHANGE_ACCESS],
        }
    }
}

/// The least role that holds `act` by default. `admin` is about the machine's own node, so no role holds it.
const fn least(act: Permission) -> Option<Role> {
    match act {
        Permission::Info | Permission::GuiView | Permission::GuiSound => Some(Role::Viewer),
        Permission::Admin => None,
        Permission::FsRead
        | Permission::FsWrite
        | Permission::Exec
        | Permission::Shell
        | Permission::ForwardConnect
        | Permission::ForwardListen
        | Permission::GuiInput
        | Permission::GuiClipboard
        | Permission::Session
        | Permission::Power
        | Permission::Media
        | Permission::Vscode
        | Permission::Git
        | Permission::Machines => Some(Role::Operator),
    }
}

/// The right of `act`. The permission `admin` of a node is `node.admin`, since `admin` is a role.
fn right_of(act: Permission) -> String {
    match act {
        Permission::Admin => "node.admin".to_owned(),
        act => act.name().to_owned(),
    }
}

/// What each role holds, and what an access list then allows a person. The default is what [`Role`] says; reading a file takes
/// [`Role::Operator`] there.
#[derive(Debug, Clone)]
pub struct Roles {
    least: BTreeMap<Permission, Option<Role>>,
    schema: RightsSchema,
}

impl Default for Roles {
    fn default() -> Self {
        Self::of(
            Permission::ALL
                .into_iter()
                .map(|act| (act, least(act)))
                .collect(),
        )
    }
}

impl Roles {
    fn of(least: BTreeMap<Permission, Option<Role>>) -> Self {
        // The rights stand in the same order whatever the roles hold, so what was allowed reads the same everywhere.
        let mut schema = RightsSchema::builder()
            .right(SEE)
            .right(CHANGE_MACHINE)
            .right(CHANGE_MACHINES)
            .right(CHANGE_ACCESS)
            .rights(Permission::ALL.map(right_of));
        let mut held: Vec<String> = Vec::new();
        for role in Role::ALL {
            held.extend(role.adds().iter().map(|right| (*right).to_owned()));
            held.extend(
                least
                    .iter()
                    .filter(|(_, from)| **from == Some(role))
                    .map(|(act, _)| right_of(*act)),
            );
            schema = schema.alias(role.name(), held.clone());
        }
        Self {
            least,
            schema: schema.build().expect("the rights are distinct names"),
        }
    }

    /// Lets `role` and those above it do `act`, and none below; `None` leaves it to entries that name the act.
    ///
    /// What a role allows is then the application's word: a peer sees it in the [`acts`](super::Machine::acts) of a row.
    #[must_use]
    pub fn least(mut self, act: Permission, role: Option<Role>) -> Self {
        self.least.insert(act, role);
        Self::of(self.least)
    }

    /// The rights an entry may name, with the roles as names for several: to check a list or show a form for one.
    pub const fn rights(&self) -> &RightsSchema {
        &self.schema
    }

    /// What `acl`, a machine's list, allows `person`. What no entry names is not allowed.
    ///
    /// # Errors
    ///
    /// [`AclError`] for a list that cannot be read: allow nothing then.
    pub fn allowed(&self, acl: &Acl, person: &Person) -> Result<Allowed, AclError> {
        let mut acl = acl.clone();
        if acl.mode == Mode::Ordered {
            acl.canonicalize();
        }
        let decision = acl.check(
            &Context::new(&self.schema).person(person),
            &Rights::default(),
        )?;
        Ok(Allowed(
            self.schema
                .names(&decision.granted)
                .into_iter()
                .map(ToString::to_string)
                .collect(),
        ))
    }
}

/// An access list in Windows' order, with nobody on it.
pub fn list() -> Acl {
    Acl::new(Mode::Ordered)
}

/// The list of a machine or a group inside another group: its `own` entries and what it has from `outer`, the list of the group
/// around it. A deny there wins over an allow there wherever each stands, which [`Acl::inherited_by`] alone does not see to.
pub fn inherited(outer: &Acl, child: Child, own: &Acl, creator: Option<&Subject>) -> Acl {
    let mut outer = outer.clone();
    // The order counts in the list that is made, whatever mode this one is read in.
    if own.mode == Mode::Ordered {
        outer.canonicalize();
    }
    outer.inherited_by(child, own, creator)
}

/// What one person may do on one machine. The default is nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Allowed(BTreeSet<String>);

impl Allowed {
    /// Whether the right named `right` is held: one of this module's, or a permission.
    pub fn holds(&self, right: &str) -> bool {
        self.0.contains(right)
    }

    /// Whether `act` is allowed.
    pub fn allows(&self, act: Permission) -> bool {
        self.holds(&right_of(act))
    }

    /// The permissions allowed, as a row's [`acts`](super::Machine::acts) names them.
    pub fn acts(&self) -> Vec<String> {
        Permission::ALL
            .into_iter()
            .filter(|act| self.allows(*act))
            .map(|act| act.name().to_owned())
            .collect()
    }

    /// What a node made for the machine grants the person: `limits`, which is all the machine gives anyone (permissions, roots,
    /// programs, sources, places a forward may go), with only those of its permissions that are allowed here. As in any grant,
    /// `exec` without a list of programs is any program.
    #[must_use]
    pub fn grant(&self, limits: &Grant) -> Grant {
        limits
            .clone()
            .with_permissions(limits.permissions().filter(|act| self.allows(*act)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn person(name: &str, groups: &[&str]) -> Person {
        Person {
            id: name.to_owned(),
            name: name.to_owned(),
            groups: groups.iter().map(|group| (*group).to_owned()).collect(),
            ..Person::default()
        }
    }

    fn entry(effect: fn(Principal, Vec<String>) -> Entry, who: &str, rights: &[&str]) -> Entry {
        effect(
            who.parse().expect("a principal"),
            rights.iter().map(|right| (*right).to_owned()).collect(),
        )
    }

    fn allow(who: &str, rights: &[&str]) -> Entry {
        entry(Entry::allow, who, rights)
    }

    fn deny(who: &str, rights: &[&str]) -> Entry {
        entry(Entry::deny, who, rights)
    }

    #[test]
    fn each_role_allows_its_acts_and_no_more() {
        let viewer = ["info", "gui.view", "gui.sound"];
        for role in Role::ALL {
            let acl = list().entry(allow("account:ann", &[role.name()]));
            let allowed = Roles::default()
                .allowed(&acl, &person("ann", &[]))
                .expect("it reads");
            for act in Permission::ALL {
                let expected = act != Permission::Admin
                    && (role >= Role::Operator || viewer.contains(&act.name()));
                assert_eq!(allowed.allows(act), expected, "{role:?} {act:?}");
            }
            for (right, from) in [
                (SEE, Role::Viewer),
                (CHANGE_MACHINE, Role::Admin),
                (CHANGE_MACHINES, Role::Owner),
                (CHANGE_ACCESS, Role::Owner),
            ] {
                assert_eq!(allowed.holds(right), role >= from, "{role:?} {right}");
            }
            assert_eq!(Role::from_name(role.name()), Some(role));
        }
    }

    #[test]
    fn an_application_says_what_its_roles_allow() {
        let roles = Roles::default()
            .least(Permission::FsRead, Some(Role::Viewer))
            .least(Permission::Power, Some(Role::Admin))
            .least(Permission::Exec, None);
        let may = |role: Role, act| {
            let acl = list().entry(allow("account:ann", &[role.name()]));
            let allowed = roles.allowed(&acl, &person("ann", &[]));
            allowed.expect("it reads").allows(act)
        };
        assert!(may(Role::Viewer, Permission::FsRead) && may(Role::Owner, Permission::FsRead));
        assert!(!may(Role::Operator, Permission::Power) && may(Role::Admin, Permission::Power));
        assert!(
            !may(Role::Owner, Permission::Exec),
            "only an entry gives it"
        );
        assert!(
            may(Role::Operator, Permission::Shell),
            "the rest is as before"
        );
    }

    #[test]
    fn a_single_act_is_added_or_denied_beside_a_role() {
        let acl = list()
            .entry(allow("group:staff", &["operator"]))
            .entry(allow("account:guest", &["viewer", "gui.clipboard"]))
            .entry(deny("account:bob", &["power", "media"]));
        let bob = Roles::default()
            .allowed(&acl, &person("bob", &["staff"]))
            .expect("it reads");
        assert!(bob.allows(Permission::Exec));
        assert!(
            !bob.allows(Permission::Power),
            "a deny wins wherever it stands"
        );
        let ann = Roles::default()
            .allowed(&acl, &person("ann", &["staff"]))
            .expect("it reads");
        assert!(ann.allows(Permission::Power));
        let guest = Roles::default()
            .allowed(&acl, &person("guest", &[]))
            .expect("it reads");
        assert_eq!(
            guest.acts(),
            ["info", "gui.view", "gui.clipboard", "gui.sound"]
        );
        let stranger = Roles::default()
            .allowed(&acl, &person("eve", &[]))
            .expect("it reads");
        assert_eq!(stranger, Allowed::default());
        assert!(!stranger.holds(SEE));
    }

    #[test]
    fn a_list_that_names_no_right_of_ours_allows_nothing() {
        let acl = list().entry(allow("account:ann", &["operator", "fly"]));
        assert!(Roles::default().allowed(&acl, &person("ann", &[])).is_err());
    }

    #[test]
    fn a_deny_of_the_group_around_a_machine_holds_in_it() {
        let everywhere = Inherit::new(true, true);
        let bob = person("bob", &["staff"]);
        let mut inner = list();
        for mode in [Mode::DenyOverrides, Mode::Ordered] {
            let outer = Acl::new(mode)
                .entry(allow("group:staff", &["operator"]).inherit(everywhere))
                .entry(deny("account:bob", &["power"]).inherit(everywhere));
            inner = inherited(&outer, Child::Container, &list(), None);
            let machine = inherited(&inner, Child::Item, &list(), None);
            for acl in [&outer, &inner, &machine] {
                let allowed = Roles::default().allowed(acl, &bob).expect("it reads");
                assert!(allowed.allows(Permission::Exec) && !allowed.allows(Permission::Power));
            }
        }
        // The machine's own entry is nearer than what it inherits.
        let own = list().entry(allow("account:bob", &["power"]));
        let machine = inherited(&inner, Child::Item, &own, None);
        let allowed = Roles::default().allowed(&machine, &bob).expect("it reads");
        assert!(allowed.allows(Permission::Power));
    }

    #[test]
    fn the_grant_is_what_the_limits_and_the_list_both_allow() {
        let limits = Grant::allowing([Permission::Exec, Permission::Admin, Permission::Shell])
            .with_programs(["ls"])
            .with_connect(["10.0.0.1:22"]);
        let acl = list().entry(allow("account:ann", &["viewer", "exec", "power"]));
        let grant = Roles::default()
            .allowed(&acl, &person("ann", &[]))
            .expect("it reads")
            .grant(&limits);
        assert!(grant.allows(Permission::Exec) && grant.permits_program("ls"));
        assert!(!grant.permits_program("rm"));
        assert!(!grant.allows(Permission::Admin) && !grant.allows(Permission::Shell));
        assert!(
            !grant.allows(Permission::Power),
            "the limits do not hold it"
        );
        assert_eq!(grant.forward().connect(), ["10.0.0.1:22"]);
    }
}
