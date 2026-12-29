//! Passwords kept in a vault: given to the machine they are for in place of the person, and kept from what they type.
//! The vault is an encrypted file in the test's own folder.

mod common;

use std::path::Path;

use bohio_app::Error;
use bohio_app::model::{Ending, Open, Question, Reply};
use bohio_app_collection::{Connection, Profile, Record};
use guacara::guacara_api::{Acting, Caller, Field, Writing};
use guacara::{Guacara, InstanceSettings, Settings as Vaults};
use guatiao::{Map, Value};

use common::ssh::{FakeSsh, PASSWORD, USER};
use common::*;

const MASTER: &str = "the-vault's-own";
const VAULT: &str = "home";

fn library(sealed: &Path) -> Guacara {
    let mut instance = InstanceSettings {
        provider: "file".to_owned(),
        ..InstanceSettings::default()
    };
    let path = sealed.to_str().expect("a path");
    instance.settings.set("path", Value::from(path));
    instance.settings.set("create", Value::from(true));
    let mut settings = Vaults::default();
    settings.instances.insert(VAULT.to_owned(), instance);
    Guacara::builder()
        .libraries(guacara_providers::all())
        .settings(settings)
        .build()
        .expect("the library")
}

/// An app whose vault holds `password` as the item `box`.
fn app_with(password: &str) -> (App, tempfile::TempDir) {
    let folder = tempfile::tempdir().expect("a folder");
    let sealed = folder.path().join("home.sealed");
    let file = folder.path().join("bohio-app.cfg");
    let text = format!(
        "[vault.{VAULT}]\nprovider = \"file\"\npath = '{}'\n",
        sealed.display()
    );
    std::fs::write(&file, text).expect("written");
    let vaults = library(&sealed);
    let caller = Caller::new("test");
    let mut master = Map::new();
    master.set("password", Value::from(MASTER));
    let mut set_up = Acting::default();
    set_up.action = "set_up".to_owned();
    set_up.input = Some(master.into());
    let made = vaults.act(VAULT, set_up, &caller).expect("answers");
    assert!(made.outcome.is_done(), "{:?}", made.why);
    let mut item = Writing::default();
    item.item = Some("box".to_owned());
    item.fields = vec![Field::new("password", password)];
    let written = vaults.write(VAULT, item).expect("answers");
    assert!(written.outcome.is_done(), "{:?}", written.why);
    let app = App::with(|_, mut settings| {
        settings.config = Some(file);
        settings.vaults()
    });
    (app, folder)
}

/// Keeps the connection to `server`, with a reference to its password when there is one.
fn keep(app: &App, server: &FakeSsh, reference: Option<&str>) -> String {
    let nothing = |name: &str| {
        let path = app.settings.key_file.with_file_name(name);
        Value::from(path.to_str().expect("a path"))
    };
    let mut open = Open::new(
        format!("ssh://{USER}@{}", server.address),
        shell(None, None),
    );
    // Nothing of whoever runs the test: no agent, no key and no known hosts of theirs.
    for (name, value) in [
        ("agent", Value::from(false)),
        ("known_hosts", nothing("known_hosts")),
        ("identity", nothing("no_key")),
    ] {
        open.settings.insert(name.to_owned(), value);
    }
    let mut connection = app.core.connection_of(&open).expect("it reads");
    connection.name = "The box".to_owned();
    if let Some(reference) = reference {
        let secrets = &mut connection.secrets;
        secrets.insert("password".to_owned(), reference.to_owned());
    }
    let id = connection.id.clone();
    let collection = app.core.collection().expect("a collection");
    collection
        .save(&Record::Connection(connection), None)
        .expect("it is kept");
    id
}

fn kept(app: &App, id: &str) -> Connection {
    let collection = app.core.collection().expect("a collection");
    let records = collection.contents().expect("it reads").records;
    let mut rows = records.into_iter().filter_map(|kept| match kept.record {
        Record::Connection(row) if row.id == id => Some(row),
        _ => None,
    });
    rows.next().expect("the connection")
}

fn open<'a>(app: &'a App, id: &str) -> Opened<'a> {
    let session = app.core.open_saved(id).expect("it begins");
    Opened {
        app,
        id: session,
        session: app.core.session(session).expect("the session"),
        heard: Heard::default(),
    }
}

/// The question number `count`, which is not about who the machine is.
fn asked(opened: &mut Opened<'_>, count: usize) -> (u64, Question) {
    opened.until("a question", |heard| {
        heard.ended.is_some() || heard.asked.len() == count
    });
    assert_eq!(opened.heard.ended, None);
    let last = opened.heard.asked.last().expect("asked").clone();
    assert_eq!(last.1.kind, "password");
    last
}

fn trust(opened: &mut Opened<'_>) {
    opened.until("who it is", |heard| heard.asked.len() == 1);
    opened.trust(true);
}

/// Ends it and hears its last word: the app's one reader hears every session.
fn closed(mut opened: Opened<'_>) {
    opened.session.end();
    opened.ended();
}

fn typed(name: &str, text: &str) -> Reply {
    Reply::filled([(name.to_owned(), Value::from(text))])
}

fn answer(opened: &Opened<'_>, number: u64, reply: Reply) {
    opened.session.answer(number, reply).expect("it waits");
}

fn tried(server: &FakeSsh) -> Vec<String> {
    server.tried.lock().expect("whole").clone()
}

#[test]
fn a_kept_password_signs_in_and_its_vault_is_opened_once() {
    let server = FakeSsh::start();
    let (app, _folder) = app_with(PASSWORD);
    let id = keep(&app, &server, Some("secret:home/box#password"));
    let mut opened = open(&app, &id);
    trust(&mut opened);
    let (number, question) = asked(&mut opened, 2);
    // It is the vault that asks, and nothing says it is the machine.
    assert_eq!(question.machine, None);
    let detail = question.detail.unwrap_or_default();
    assert!(detail.contains(VAULT), "{detail}");
    answer(&opened, number, typed("secret", MASTER));
    opened.until("it opens", |heard| heard.opened);
    assert_eq!(tried(&server), [PASSWORD]);
    closed(opened);

    let mut again = open(&app, &id);
    again.until("it opens", |heard| heard.opened);
    assert!(again.heard.asked.is_empty(), "{:?}", again.heard);
}

#[test]
fn a_machine_that_is_not_trusted_is_given_nothing() {
    let server = FakeSsh::start();
    let (app, _folder) = app_with(PASSWORD);
    let id = keep(&app, &server, Some("secret:home/box#password"));
    let mut opened = open(&app, &id);
    opened.until("who it is", |heard| heard.asked.len() == 1);
    answer(&opened, opened.heard.asked[0].0, Reply::declined());
    assert_eq!(opened.ended().0, Ending::NotTrusted);
    assert_eq!(opened.heard.asked.len(), 1, "the vault is not opened");
    assert!(tried(&server).is_empty());
}

#[test]
fn a_vault_that_stays_locked_or_holds_nothing_leaves_it_to_the_person() {
    let server = FakeSsh::start();
    let (app, _folder) = app_with(PASSWORD);
    let id = keep(&app, &server, Some("secret:home/box#password"));
    let mut opened = open(&app, &id);
    trust(&mut opened);
    let (number, _) = asked(&mut opened, 2);
    answer(&opened, number, Reply::declined());
    let (number, question) = asked(&mut opened, 3);
    assert_eq!(question.account.as_deref(), Some(USER));
    assert_eq!(opened.heard.notices.len(), 1, "{:?}", opened.heard);
    answer(&opened, number, typed("password", PASSWORD));
    opened.until("it opens", |heard| heard.opened);
    closed(opened);

    // A password somebody wrote in place of a reference is neither used nor said.
    let id = keep(&app, &server, Some("hunter2"));
    let mut opened = open(&app, &id);
    asked(&mut opened, 1);
    let said = opened.heard.notices.join(" ");
    assert!(!said.is_empty() && !said.contains("hunter2"), "{said}");
    assert_eq!(tried(&server), [PASSWORD]);
}

#[test]
fn a_vault_that_the_settings_do_not_name_is_said_and_the_person_is_asked() {
    let server = FakeSsh::start();
    let (app, _folder) = app_with(PASSWORD);
    let id = keep(&app, &server, Some("secret:work/box#password"));
    let mut opened = open(&app, &id);
    trust(&mut opened);
    let (_, question) = asked(&mut opened, 2);
    assert_eq!(question.account.as_deref(), Some(USER));
    let said = opened.heard.notices.join(" ");
    assert!(
        said.contains("bohio-app.cfg names no vault \"work\""),
        "{said}"
    );
}

#[test]
fn a_kept_password_that_is_wrong_is_tried_once() {
    let server = FakeSsh::start();
    let (app, _folder) = app_with("an-old-one");
    let id = keep(&app, &server, Some("secret:home/box#password"));
    let mut opened = open(&app, &id);
    trust(&mut opened);
    let (number, _) = asked(&mut opened, 2);
    answer(&opened, number, typed("secret", MASTER));
    let (number, question) = asked(&mut opened, 3);
    assert!(question.again);
    assert_eq!(opened.heard.vaults, [VAULT]);
    // The item the connection names is changed, not another made.
    answer(&opened, number, typed("password", PASSWORD).kept_in(VAULT));
    opened.until("it opens", |heard| heard.opened);
    assert_eq!(tried(&server), ["an-old-one", PASSWORD]);
    closed(opened);

    let until = std::time::Instant::now() + WAIT;
    loop {
        let mut next = open(&app, &id);
        next.until("it opens or asks", |heard| {
            heard.opened || !heard.asked.is_empty()
        });
        if next.heard.opened {
            break;
        }
        // It is kept after the session opens.
        assert!(std::time::Instant::now() < until, "{:?}", next.heard);
        closed(next);
    }
    let reference = kept(&app, &id).secrets["password"].clone();
    assert_eq!(reference, "secret:home/box#password");
}

#[test]
fn a_password_that_was_typed_is_kept_once_it_is_right() {
    let server = FakeSsh::start();
    let (app, folder) = app_with("something else");
    let id = keep(&app, &server, None);
    let mut opened = open(&app, &id);
    trust(&mut opened);
    let (number, _) = asked(&mut opened, 2);
    assert_eq!(opened.heard.vaults, [VAULT]);
    answer(&opened, number, typed("password", "a slip").kept_in(VAULT));
    let (number, _) = asked(&mut opened, 3);
    answer(&opened, number, typed("password", PASSWORD).kept_in(VAULT));
    opened.until("the vault asks", |heard| heard.asked.len() == 4);
    let (number, _) = asked(&mut opened, 4);
    assert!(opened.heard.opened, "it does not wait for the vault");
    answer(&opened, number, typed("secret", MASTER));
    opened.until("it is kept", |_| !kept(&app, &id).secrets.is_empty());

    let reference = kept(&app, &id).secrets["password"].clone();
    assert!(reference.starts_with("secret:home/"), "{reference}");
    assert_ne!(reference, "secret:home/box#password");
    for name in ["collection.sqlite3", "collection.sqlite3-wal"] {
        let file = app.settings.key_file.parent().and_then(Path::parent);
        let file = file.expect("the folder").join(name);
        let bytes = std::fs::read(file).unwrap_or_default();
        let held = |secret: &str| {
            bytes
                .windows(secret.len())
                .any(|at| at == secret.as_bytes())
        };
        assert!(!held(PASSWORD) && !held("a slip"), "{name}");
    }
    closed(opened);
    let mut next = open(&app, &id);
    next.until("it opens", |heard| heard.opened);
    assert!(next.heard.asked.is_empty(), "{:?}", next.heard);
    drop(folder);
}

#[test]
fn a_connection_that_is_not_kept_offers_no_vault() {
    let server = FakeSsh::start();
    let (app, _folder) = app_with(PASSWORD);
    let id = keep(&app, &server, Some("secret:home/box#password"));
    let mut row = kept(&app, &id);
    row.secrets.clear();
    let shelf = app.core.collection().expect("a collection");
    let shelf = shelf.contents().expect("it reads").records;
    assert_eq!(shelf.len(), 1);
    let mut request = Open::new(
        format!("ssh://{USER}@{}", server.address),
        shell(None, None),
    );
    request.settings = row.options.into_iter().collect();
    let mut opened = app.begin(request);
    trust(&mut opened);
    let (number, question) = asked(&mut opened, 2);
    assert_eq!(question.account.as_deref(), Some(USER));
    assert!(opened.heard.vaults.is_empty());
    answer(&opened, number, typed("password", PASSWORD));
    opened.until("it opens", |heard| heard.opened);
}

#[test]
fn the_password_of_a_connection_is_given_out_in_its_address_once_and_an_inherited_one_is_not() {
    let server = FakeSsh::start();
    let (app, _folder) = app_with("p@ss");
    let id = keep(&app, &server, Some("secret:home/box#password"));
    let aside = |number: u64| Opened {
        app: &app,
        id: number,
        session: app.core.session(number).expect("it goes on"),
        heard: Heard::default(),
    };
    let number = app.core.address_with_password(&id).expect("it begins");
    let mut reads = aside(number);
    let (question, _) = asked(&mut reads, 1);
    assert!(app.core.take_address(number).is_err());
    answer(&reads, question, typed("secret", MASTER));
    assert_eq!(reads.ended().0, Ending::Exited);
    let address = app.core.take_address(number).expect("it is there");
    assert_eq!(
        *address.expose(),
        format!("ssh://{USER}:p%40ss@{}", server.address)
    );
    assert!(app.core.take_address(number).is_err());

    let mut connection = kept(&app, &id);
    let secrets = std::mem::take(&mut connection.secrets);
    let mut profile = Profile::default();
    profile.id = "p".to_owned();
    profile.name = "All ssh".to_owned();
    profile.matches.scheme = Some("ssh".to_owned());
    profile.secrets = secrets;
    let collection = app.core.collection().expect("a collection");
    let records = collection.contents().expect("it reads").records;
    let row = records
        .iter()
        .find(|kept| matches!(&kept.record, Record::Connection(row) if row.id == id))
        .expect("the connection");
    collection
        .save(&Record::Connection(connection), Some(row.revision))
        .expect("it is changed");
    collection
        .save(&Record::Profile(profile), None)
        .expect("it is kept");
    let Err(Error::BadRequest(why)) = app.core.address_with_password(&id) else {
        panic!("a password of a profile is not given out");
    };
    assert!(why.contains("inherited"), "{why}");
    assert!(tried(&server).is_empty());
}
