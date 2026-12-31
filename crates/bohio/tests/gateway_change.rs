//! The machines of a gateway changed over a link: who may, and what the node does about credentials for every application.

#![forbid(unsafe_code)]

mod support;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use bohio::config::NodeConfig;
use bohio::gateway::change::{Described, Done, Edit, Holder, Keeper, New, No, Settings, Tried};
use bohio::gateway::rights::{Entry, Person, Principal, Role, Roles, list};
use bohio::gateway::{Gateway, Machine, NoWay, Way};
use bohio::policy::{Grant, Permission};
use bohio_client::connect::Connection;
use bohio_client::gateway::change::{
    self, Add, Again, Change, ChangeError, Grant as Give, KEPT, Remove, Try,
};
use bohio_client::{Error, Open};
use bohio_proto::{Document, ErrorCode};
use coqui_peer::PeerId;
use guatiao::{FromValue, Schema, ToValue, Value};
use guatiao_serde::SerdeValue;
use support::embedded::{Deadline, Running, WAIT};

const PASSWORD: &str = "p4ss-kept";

/// How the machine of this test is reached.
#[derive(Debug, Clone, PartialEq, Schema, ToValue, FromValue)]
struct Reached {
    #[schema(destination, max_length = 64, pattern = "^[a-z.]+$")]
    host: String,
    port: u32,
    #[schema(sensitive)]
    password: Option<String>,
}

fn way(host: &str, port: u32, password: &str) -> Reached {
    Reached {
        host: host.to_owned(),
        port,
        password: Some(password.to_owned()),
    }
}

fn document(way: &Reached) -> Document {
    Document::of(&SerdeValue::new(way.to_value().expect("a value"))).expect("a document")
}

fn read(document: &Document) -> Reached {
    let value = document.read::<SerdeValue>().expect("a value");
    Reached::from_value(&value).expect("the settings")
}

/// One machine, `m1`, and the role the test's peer has on everything.
struct Table {
    role: Mutex<Option<Role>>,
    kept: Mutex<Option<(u64, Reached)>>,
    given: Mutex<Vec<(String, Option<Role>)>>,
}

impl Table {
    fn as_role(&self, role: Option<Role>) {
        *self.role.lock().unwrap() = role;
    }

    fn way(&self) -> Reached {
        self.kept.lock().unwrap().clone().expect("the machine").1
    }
}

impl Gateway for Table {
    fn machines(&self, _peer: &PeerId) -> Result<Vec<Machine>, String> {
        Ok(vec![Machine::new("m1", "one")])
    }

    fn offers(&self, _peer: &PeerId, id: &str) -> Result<(), NoWay> {
        (id == "m1").then_some(()).ok_or(NoWay::Unknown)
    }

    fn way(&self, _peer: &PeerId, _id: &str) -> Result<Way, NoWay> {
        Err(NoWay::Away("it sleeps".to_owned()))
    }

    fn keeper(&self) -> Option<&dyn Keeper> {
        Some(self)
    }
}

fn described() -> Described {
    Described {
        name: "ssh".to_owned(),
        schema: Reached::schema().expect("a schema"),
    }
}

impl Keeper for Table {
    fn may(&self, peer: &PeerId, machine: Option<&str>, act: &str) -> Result<bool, NoWay> {
        if let Some(id) = machine {
            self.offers(peer, id)?;
        }
        let mut acl = list();
        if let Some(role) = *self.role.lock().unwrap() {
            let who: Principal = "account:ada".parse().expect("a principal");
            acl.entries
                .push(Entry::allow(who, vec![role.name().to_owned()]));
        }
        let person = Person {
            id: "ada".to_owned(),
            name: "ada".to_owned(),
            ..Person::default()
        };
        Ok(Roles::default()
            .allowed(&acl, &person)
            .is_ok_and(|allowed| allowed.holds(act)))
    }

    fn kinds(&self) -> Result<Vec<Described>, No> {
        Ok(vec![described()])
    }

    fn kept(&self, _machine: &str) -> Result<Settings, No> {
        let (revision, way) = self
            .kept
            .lock()
            .unwrap()
            .clone()
            .ok_or(No::Way(NoWay::Gone))?;
        Ok(Settings {
            name: "one".to_owned(),
            group: Vec::new(),
            kind: described(),
            values: way.to_value().expect("a value"),
            revision: Some(revision.to_string()),
        })
    }

    fn change(&self, _peer: &PeerId, _machine: &str, change: Edit) -> Result<Option<String>, No> {
        let mut kept = self.kept.lock().unwrap();
        let (revision, way) = kept.as_mut().ok_or(No::Way(NoWay::Gone))?;
        if change.revision != Some(revision.to_string()) {
            return Err(No::Changed);
        }
        if change.group.is_some() {
            return Err(No::Denied("no right in that group".to_owned()));
        }
        if let Some(values) = change.values {
            *way = Reached::from_value(&values).expect("the node checked them");
        }
        *revision += 1;
        Ok(Some(revision.to_string()))
    }

    fn add(&self, _peer: &PeerId, new: New) -> Result<Done, No> {
        let machine = new.machine.unwrap_or_else(|| "made".to_owned());
        if machine == "m1" {
            return Err(No::Exists);
        }
        Reached::from_value(&new.values).expect("the node checked them");
        Ok(Done {
            machine,
            revision: None,
        })
    }

    fn remove(&self, _peer: &PeerId, _machine: &str, _revision: Option<&str>) -> Result<(), No> {
        *self.kept.lock().unwrap() = None;
        Ok(())
    }

    fn attempt(&self, _peer: &PeerId, kind: &str, values: Value) -> Result<Vec<Tried>, No> {
        let way = Reached::from_value(&values).expect("the node checked them");
        let known = way.password.as_deref() == Some(PASSWORD);
        Ok(vec![Tried {
            what: kind.to_owned(),
            why: (!known).then(|| "the password is wrong".to_owned()),
        }])
    }

    fn access(&self, _machine: &str) -> Result<Vec<Holder>, No> {
        let given = self.given.lock().unwrap();
        Ok(given
            .iter()
            .filter_map(|(who, role)| {
                Some(Holder {
                    who: who.clone(),
                    name: None,
                    role: (*role)?.name().to_owned(),
                })
            })
            .collect())
    }

    fn grant(
        &self,
        _peer: &PeerId,
        _machine: &str,
        who: &str,
        role: Option<Role>,
    ) -> Result<(), No> {
        self.given.lock().unwrap().push((who.to_owned(), role));
        Ok(())
    }
}

struct Test {
    _deadline: Deadline,
    _gateway: Running,
    table: Arc<Table>,
    link: Connection,
}

fn begun(role: Option<Role>) -> Test {
    let deadline = Deadline::start();
    let table = Arc::new(Table {
        role: Mutex::new(role),
        kept: Mutex::new(Some((1, way("db.invalid", 22, PASSWORD)))),
        given: Mutex::default(),
    });
    let gateway = Running::with_built(NodeConfig::default(), |node| {
        node.with_gateway(Arc::clone(&table) as Arc<dyn Gateway>)
    });
    let identity = gateway.peer(Grant::allowing([Permission::Machines]));
    let link = gateway.link_as(&identity, gateway.address);
    Test {
        _deadline: deadline,
        _gateway: gateway,
        table,
        link,
    }
}

const SOON: Option<Duration> = Some(WAIT);

fn values(way: &Reached) -> Change {
    Change {
        machine: "m1".to_owned(),
        values: Some(document(way)),
        ..Change::default()
    }
}

fn code<T: core::fmt::Debug>(answer: Result<T, ChangeError>) -> Option<ErrorCode> {
    match answer {
        Ok(_) => None,
        Err(ChangeError::Failed(Error::Remote(body))) => Some(body.code),
        Err(other) => panic!("{other:?}"),
    }
}

/// Every act, by its least role. The machine is removed last.
fn acts(link: &dyn Open) -> Vec<(&'static str, Role, Option<ErrorCode>)> {
    let m1 = || "m1".to_owned();
    let new = way("new.invalid", 22, "new");
    let one = document(&new);
    vec![
        ("read", Role::Admin, code(change::read(link, "m1", SOON))),
        (
            "change",
            Role::Admin,
            code(change::change(link, values(&new), SOON)),
        ),
        (
            "try",
            Role::Admin,
            code(change::attempt(
                link,
                Try {
                    machine: Some(m1()),
                    kind: None,
                    values: one.clone(),
                },
                SOON,
            )),
        ),
        ("kinds", Role::Owner, code(change::kinds(link, SOON))),
        (
            "try new",
            Role::Owner,
            code(change::attempt(
                link,
                Try {
                    machine: None,
                    kind: Some("ssh".to_owned()),
                    values: one.clone(),
                },
                SOON,
            )),
        ),
        (
            "add",
            Role::Owner,
            code(change::add(
                link,
                Add {
                    machine: None,
                    name: "two".to_owned(),
                    group: Vec::new(),
                    kind: "ssh".to_owned(),
                    values: one,
                },
                SOON,
            )),
        ),
        (
            "access",
            Role::Owner,
            code(change::access(link, "m1", SOON)),
        ),
        (
            "grant",
            Role::Owner,
            code(change::grant(
                link,
                Give {
                    machine: m1(),
                    who: "bo".to_owned(),
                    role: Some("viewer".to_owned()),
                },
                SOON,
            )),
        ),
        (
            "remove",
            Role::Owner,
            code(change::remove(
                link,
                Remove {
                    machine: m1(),
                    revision: None,
                },
                SOON,
            )),
        ),
    ]
}

#[test]
fn each_act_is_refused_to_every_role_below_its_own() {
    for role in [
        None,
        Some(Role::Viewer),
        Some(Role::Operator),
        Some(Role::Admin),
        Some(Role::Owner),
    ] {
        let test = begun(role);
        for (act, least, answer) in acts(&test.link) {
            let refused = role < Some(least);
            assert_eq!(
                answer,
                refused.then_some(ErrorCode::Denied),
                "{act} as {role:?}"
            );
        }
        let way = test.table.kept.lock().unwrap().clone();
        match role {
            Some(Role::Owner) => assert_eq!(way, None),
            Some(Role::Admin) => assert_eq!(way.expect("the machine").1.host, "new.invalid"),
            _ => assert_eq!(way, Some((1, self::way("db.invalid", 22, PASSWORD)))),
        }
    }
}

#[test]
fn a_credential_is_replaced_and_never_told() {
    let test = begun(Some(Role::Owner));
    let link = &test.link;
    let kept = change::read(link, "m1", SOON).expect("how it is reached");
    assert_eq!(
        (kept.name.as_str(), kept.kind.name.as_str()),
        ("one", "ssh")
    );
    let mut shown = read(&kept.values);
    assert_eq!(shown, way("db.invalid", 22, KEPT));

    // Left alone, it stays.
    shown.port = 2222;
    let done = change::change(link, values(&shown), SOON).expect("a change");
    assert_eq!(done.revision.as_deref(), Some("2"));
    assert_eq!(test.table.way(), way("db.invalid", 2222, PASSWORD));
    let trial = |way: &Reached| {
        change::attempt(
            link,
            Try {
                machine: Some("m1".to_owned()),
                kind: None,
                values: document(way),
            },
            SOON,
        )
    };
    assert_eq!(trial(&shown).expect("a trial")[0].why, None);

    // It goes to no other address.
    shown.host = "elsewhere.invalid".to_owned();
    let again = Again {
        at: "password".to_owned(),
        by: Some("host".to_owned()),
    };
    for refused in [
        trial(&shown).map(drop),
        change::change(link, values(&shown), SOON).map(drop),
    ] {
        assert!(
            matches!(&refused, Err(ChangeError::Again(all)) if *all == [again.clone()]),
            "{refused:?}"
        );
    }
    assert_eq!(test.table.way().host, "db.invalid");
    shown.password = Some("another".to_owned());
    change::change(link, values(&shown), SOON).expect("a change");
    assert_eq!(test.table.way(), shown);

    // Nor to a machine that has none.
    let added = change::add(
        link,
        Add {
            machine: None,
            name: "two".to_owned(),
            group: Vec::new(),
            kind: "ssh".to_owned(),
            values: document(&way("elsewhere.invalid", 22, KEPT)),
        },
        SOON,
    );
    assert!(
        matches!(&added, Err(ChangeError::Again(all)) if all[0].by.is_none()),
        "{added:?}"
    );
}

#[test]
fn what_cannot_be_done_is_said() {
    let test = begun(Some(Role::Owner));
    let link = &test.link;
    for host in [&"h".repeat(65), "-option"] {
        let wrong = change::change(link, values(&way(host, 22, "new")), SOON);
        assert!(
            matches!(&wrong, Err(ChangeError::Invalid(one)) if one.at == "host"),
            "{wrong:?}"
        );
    }
    let moved = Change {
        machine: "m1".to_owned(),
        group: Some(vec!["theirs".to_owned()]),
        ..Change::default()
    };
    assert_eq!(
        code(change::change(link, moved, SOON)),
        Some(ErrorCode::Denied)
    );
    let stale = Change {
        revision: Some("0".to_owned()),
        ..values(&way("db.invalid", 23, KEPT))
    };
    assert_eq!(
        code(change::change(link, stale, SOON)),
        Some(ErrorCode::Changed)
    );
    assert_eq!(
        code(change::read(link, "m2", SOON)),
        Some(ErrorCode::NotFound)
    );
    let role = |role: &str| {
        change::grant(
            link,
            Give {
                machine: "m1".to_owned(),
                who: "bo".to_owned(),
                role: Some(role.to_owned()),
            },
            SOON,
        )
    };
    assert_eq!(code(role("king")), Some(ErrorCode::BadRequest));
    role("operator").expect("a grant");
    let holders = change::access(link, "m1", SOON).expect("who has what");
    assert_eq!(
        (holders[0].who.as_str(), holders[0].role.as_str()),
        ("bo", "operator")
    );
    test.table.as_role(None);
    assert_eq!(
        code(change::access(link, "m1", SOON)),
        Some(ErrorCode::Denied)
    );
}
