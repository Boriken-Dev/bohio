//! Passwords kept in a vault: given to the machine they are for in place of the person, and kept from what they type.
//! And the vaults as an app lists, opens and changes them. The vaults are encrypted files in the test's own folder.

mod common;

use std::path::{Path, PathBuf};

use bohio_app::kinds::Core;
use bohio_app::model::{
    Ending, Open, Question, Reply, VaultActing, VaultKeeping, VaultOutcome, VaultSaving,
    VaultState, VaultUnlocking,
};
use bohio_app::{CoreProvider, Error, VaultError, Vaults as Managed};
use bohio_app_collection::{Connection, Profile, Record, Source};
use guacara::guacara_api::{Acting, Caller, Field, Writing};
use guacara::{Guacara, InstanceSettings, Settings as Vaults};
use guatiao::library::Registry;
use guatiao::{Map, Secret, ToValue, TryAsRef, Value};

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

/// What opens a shell of `server`.
fn at(app: &App, server: &FakeSsh) -> Open {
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
    open
}

/// Keeps the connection to `server`, with a reference to its password when there is one.
fn keep(app: &App, server: &FakeSsh, reference: Option<&str>) -> String {
    let open = at(app, server);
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
    // What was typed would answer again.
    app.core
        .vaults()
        .expect("used")
        .lock(VAULT)
        .expect("it locks");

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
fn a_login_that_is_chosen_answers_and_is_the_connections_from_then_on() {
    let server = FakeSsh::start();
    let (app, _folder) = app_with(PASSWORD);
    let id = keep(&app, &server, None);
    let mut opened = open(&app, &id);
    trust(&mut opened);
    let (number, _) = asked(&mut opened, 2);
    assert!(opened.heard.from_vault);
    answer(&opened, number, Reply::from_vault("secret:home/nothing"));
    let (number, _) = asked(&mut opened, 3);
    answer(&opened, number, typed("secret", MASTER));
    // What is not there is said, and the person is asked again.
    let (number, _) = asked(&mut opened, 4);
    assert!(kept(&app, &id).secrets.is_empty());
    let chosen = "secret:home/box#password";
    answer(&opened, number, Reply::from_vault(chosen));
    opened.until("it opens", |heard| heard.opened);
    opened.until("it is kept", |_| !kept(&app, &id).secrets.is_empty());
    assert_eq!(kept(&app, &id).secrets["password"], chosen);
    assert_eq!(tried(&server), [PASSWORD]);
}

#[test]
fn a_login_can_be_chosen_for_an_address_that_is_not_kept() {
    let server = FakeSsh::start();
    let (app, _folder) = app_with(PASSWORD);
    let id = keep(&app, &server, None);
    let mut connection = kept(&app, &id);
    connection.id = "another".to_owned();
    let session = app.core.open_once(&connection).expect("it begins");
    let mut opened = Opened {
        app: &app,
        id: session,
        session: app.core.session(session).expect("the session"),
        heard: Heard::default(),
    };
    trust(&mut opened);
    let (number, _) = asked(&mut opened, 2);
    assert!(opened.heard.from_vault && opened.heard.vaults.is_empty());
    answer(
        &opened,
        number,
        Reply::from_vault("secret:home/box#password"),
    );
    let (number, _) = asked(&mut opened, 3);
    answer(&opened, number, typed("secret", MASTER));
    opened.until("it opens", |heard| heard.opened);
    assert!(kept(&app, &id).secrets.is_empty());
}

#[test]
fn a_machine_that_a_source_found_on_its_server_opens_with_the_sources_login() {
    // At its own server the person is asked only for what opens the vault, and at another for the password.
    for (away, field, text) in [(0, "secret", MASTER), (1, "password", PASSWORD)] {
        let server = FakeSsh::start();
        let (app, _folder) = app_with(PASSWORD);
        let place: std::net::SocketAddr = server.address.to_string().parse().expect("an address");
        let mut source = Source::default();
        source.id = "rack".to_owned();
        source.name = "The rack".to_owned();
        source.provider = "proxmox".to_owned();
        source.username = Some(USER.to_owned());
        let password = "secret:home/box#password".to_owned();
        source.secrets.insert("password".to_owned(), password);
        let options = [
            ("host", Value::from(place.ip().to_string().as_str())),
            ("port", Value::from(i64::from(place.port()) - away)),
        ];
        for (name, value) in options {
            source.options.insert(name.to_owned(), value);
        }
        let collection = app.core.collection().expect("a collection");
        collection
            .save(&Record::Source(source), None)
            .expect("it is kept");

        let mut request = at(&app, &server);
        request.source = Some("rack".to_owned());
        let session = app.core.open(request).expect("it begins");
        let mut opened = Opened {
            app: &app,
            id: session,
            session: app.core.session(session).expect("the session"),
            heard: Heard::default(),
        };
        trust(&mut opened);
        let (number, question) = asked(&mut opened, 2);
        // What opens a vault is asked of no machine.
        assert_eq!(question.machine.is_none(), away == 0, "{question:?}");
        answer(&opened, number, typed(field, text));
        opened.until("it opens", |heard| heard.opened);
        assert_eq!(tried(&server), [PASSWORD]);
    }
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
fn a_password_that_was_typed_is_not_asked_for_again_until_a_vault_is_locked() {
    let server = FakeSsh::start();
    let (app, _folder) = app_with("something else");
    let id = keep(&app, &server, None);
    let mut opened = open(&app, &id);
    trust(&mut opened);
    let (number, _) = asked(&mut opened, 2);
    answer(&opened, number, typed("password", PASSWORD));
    opened.until("it opens", |heard| heard.opened);
    closed(opened);

    let mut next = open(&app, &id);
    next.until("it opens", |heard| heard.opened);
    assert!(next.heard.asked.is_empty(), "{:?}", next.heard);
    assert!(kept(&app, &id).secrets.is_empty(), "it is written nowhere");
    closed(next);

    let vaults = app.core.vaults().expect("they are used");
    vaults.lock(VAULT).expect("it locks");
    let mut last = open(&app, &id);
    asked(&mut last, 1);
}

#[test]
fn a_vault_that_is_not_made_yet_is_made_when_a_password_is_to_be_kept() {
    let server = FakeSsh::start();
    let (app, folder, file) = managing("");
    let text = format!(
        "[vault.{VAULT}]\nprovider = \"file\"\ncreate = true\npath = '{}'\n",
        folder.path().join("new.sealed").display()
    );
    std::fs::write(&file, text).expect("written");
    let id = keep(&app, &server, None);
    let mut opened = open(&app, &id);
    trust(&mut opened);
    let (number, _) = asked(&mut opened, 2);
    assert_eq!(opened.heard.vaults, [VAULT]);
    answer(&opened, number, typed("password", PASSWORD).kept_in(VAULT));
    let (number, question) = asked(&mut opened, 3);
    assert!(question.title.contains("new vault home"), "{question:?}");
    answer(&opened, number, typed("password", MASTER));
    opened.until("it is kept", |_| !kept(&app, &id).secrets.is_empty());
    assert!(folder.path().join("new.sealed").exists());
    let vaults = app.core.vaults().expect("they are used");
    assert_eq!(names(vaults), [(VAULT.to_owned(), VaultState::Unlocked)]);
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

/// An app over a `bohio-app.cfg` that holds `text`, with the folder it is in.
fn managing(text: &str) -> (App, tempfile::TempDir, PathBuf) {
    let folder = tempfile::tempdir().expect("a folder");
    let file = folder.path().join("bohio-app.cfg");
    std::fs::write(&file, text).expect("written");
    let config = file.clone();
    let app = App::with(|_, mut settings| {
        settings.config = Some(config);
        settings.vaults()
    });
    (app, folder, file)
}

fn map(entries: &[(&str, &str)]) -> Value {
    let mut map = Map::new();
    for (key, value) in entries {
        map.set(key, Value::from(*value));
    }
    map.into()
}

fn member<'a>(settings: &'a Value, key: &str) -> Option<&'a str> {
    let map = TryAsRef::<Map>::try_as_ref(settings)?;
    map.get(key).and_then(TryAsRef::<str>::try_as_ref)
}

/// The encrypted file `name` of `folder` as a vault's settings name it, made when it is not there.
fn sealed(folder: &tempfile::TempDir, name: &str) -> Value {
    let path = folder.path().join(name);
    let mut settings = Map::new();
    settings.set("path", Value::from(path.to_str().expect("a path")));
    settings.set("create", Value::from(true));
    settings.into()
}

/// A `file` vault to keep as `name`, in place of the one named `was`.
fn saving(vaults: &Managed, was: Option<&str>, name: &str, settings: Value) -> VaultSaving {
    let mut saving = VaultSaving::default();
    saving.was = was.map(str::to_owned);
    saving.name = name.to_owned();
    saving.provider = "file".to_owned();
    saving.settings = Some(settings);
    saving.revision = vaults.list().expect("they are listed").revision;
    saving
}

fn master(word: &str) -> VaultUnlocking {
    let mut unlocking = VaultUnlocking::default();
    unlocking.secret = Some(Secret::new(word.to_owned()));
    unlocking
}

fn set_up(vaults: &Managed, name: &str) {
    let mut acting = VaultActing::default();
    acting.action = "set_up".to_owned();
    acting.input = Some(map(&[("password", MASTER)]));
    let made = vaults.act(name, acting).expect("answers");
    assert_eq!(made.outcome, VaultOutcome::Done, "{:?}", made.why);
    assert_eq!(made.vault.state, VaultState::Unlocked);
}

fn names(vaults: &Managed) -> Vec<(String, VaultState)> {
    let listed = vaults.list().expect("they are listed").vaults;
    listed
        .into_iter()
        .map(|row| (row.name, row.state))
        .collect()
}

#[test]
fn a_vault_is_added_opened_changed_renamed_and_removed() {
    use VaultState::{Locked, Unlocked};
    let (app, folder, file) = managing("# Kept by hand.\n");
    let vaults = app.core.vaults().expect("they are used");
    let providers = vaults.providers().expect("they are told").providers;
    let provider = providers.iter().find(|each| each.id == "file");
    let provider = provider.expect("the file provider");
    assert!(provider.available && provider.settings.is_some());
    let listed = vaults.list().expect("they are listed");
    assert!(listed.vaults.is_empty() && listed.toml);
    assert_eq!(Path::new(&listed.file), file);

    let new = saving(vaults, None, "home", sealed(&folder, "home.sealed"));
    vaults.check(&new).expect("it could be kept");
    let written = std::fs::read_to_string(&file).expect("read");
    assert_eq!(written, "# Kept by hand.\n", "checking writes nothing");
    vaults.save(&new).expect("it is kept");

    // Its store is not made yet, which an action does.
    let row = vaults.vault("home").expect("it is there");
    assert_eq!((row.state, row.takes_secret), (Locked, false), "{row:?}");
    assert_eq!(row.actions[0].name, "set_up");
    assert!(row.actions[0].form.is_some() && row.can_write && row.can_lock);
    set_up(vaults, "home");

    let row = vaults.lock("home").expect("it locks");
    assert_eq!((row.state, row.takes_secret), (Locked, true), "{row:?}");
    let wrong = vaults.unlock("home", master("not it")).expect("answers");
    assert_eq!(wrong.outcome, VaultOutcome::Refused, "{:?}", wrong.why);
    assert_eq!(wrong.vault.state, Locked);
    let right = vaults.unlock("home", master(MASTER)).expect("answers");
    assert_eq!(right.outcome, VaultOutcome::Done, "{:?}", right.why);
    assert_eq!(right.vault.state, Unlocked);
    assert_eq!(right.vault.places, ["home"]);

    let mut keeping = VaultKeeping::default();
    (keeping.title, keeping.account) = ("The box".to_owned(), Some(USER.to_owned()));
    keeping.secret = Some(Secret::new(PASSWORD.to_owned()));
    let reference = vaults.keep("home", &keeping).expect("it is kept");
    let found = vaults.logins("home").expect("they are listed");
    assert_eq!(found.logins.len(), 1, "{found:?}");
    let login = &found.logins[0];
    assert_eq!(login.reference, reference);
    assert_eq!(
        (login.title.as_str(), login.account.as_deref()),
        ("The box", Some(USER))
    );

    // Another vault and a line written by hand leave it open.
    let new = saving(vaults, None, "work", sealed(&folder, "work.sealed"));
    vaults.save(&new).expect("it is kept");
    let written = std::fs::read_to_string(&file).expect("read");
    std::fs::write(&file, format!("{written}# And more.\n")).expect("written");
    assert_eq!(
        names(vaults),
        [("home".to_owned(), Unlocked), ("work".to_owned(), Locked)]
    );

    // A change of its own table builds it again.
    let form = vaults.settings("home").expect("a form");
    assert_eq!(form.provider, "file");
    let mut settings = form.settings.clone();
    let map = guatiao::TryAsMut::<Map>::try_as_mut(&mut settings).expect("a map");
    map.set("locks_after_secs", Value::from(600_i64));
    let change = saving(vaults, Some("home"), "home", settings);
    vaults.save(&change).expect("it is changed");
    let written = std::fs::read_to_string(&file).expect("read");
    assert!(written.contains("locks_after_secs = 600"), "{written}");
    let kept = written.contains("# Kept by hand.") && written.contains("# And more.");
    assert!(kept, "{written}");
    assert_eq!(vaults.vault("home").expect("there").state, Locked);

    let form = vaults.settings("home").expect("a form");
    let rename = saving(vaults, Some("home"), "attic", form.settings);
    vaults.save(&rename).expect("it is renamed");
    assert_eq!(
        names(vaults),
        [("attic".to_owned(), Locked), ("work".to_owned(), Locked)]
    );
    assert!(matches!(vaults.vault("home"), Err(VaultError::NotThere(_))));

    // What was read before a change no longer serves to make one.
    assert!(matches!(vaults.save(&rename), Err(VaultError::Changed(_))));
    let stale = vaults.remove("attic", &rename.revision, false);
    assert!(matches!(stale, Err(VaultError::Changed(_))));
    for name in ["attic", "work"] {
        let revision = vaults.list().expect("listed").revision;
        vaults
            .remove(name, &revision, false)
            .expect("it is removed");
    }
    assert!(names(vaults).is_empty());
    let written = std::fs::read_to_string(&file).expect("read");
    assert!(written.contains("# Kept by hand."), "{written}");
    assert!(
        folder.path().join("home.sealed").exists(),
        "the store stays"
    );
}

#[test]
fn a_password_is_kept_by_hand_and_another_takes_its_place() {
    let (app, folder, _file) = managing("");
    let vaults = app.core.vaults().expect("they are used");
    let new = saving(vaults, None, "home", sealed(&folder, "home.sealed"));
    vaults.save(&new).expect("it is kept");
    set_up(vaults, "home");
    let mut keeping = VaultKeeping::default();
    keeping.title = "Attic".to_owned();
    let nothing = vaults.keep("home", &keeping);
    assert!(matches!(nothing, Err(VaultError::BadRequest(_))));

    keeping.secret = Some(Secret::new("one".to_owned()));
    let first = vaults.keep("home", &keeping).expect("it is kept");
    assert!(first.starts_with("secret:home/"), "{first}");
    keeping.replaces = Some(first.clone());
    assert_eq!(vaults.keep("home", &keeping).expect("kept"), first);
    keeping.replaces = None;
    assert_ne!(vaults.keep("home", &keeping).expect("kept"), first);
    vaults.lock("home").expect("it locks");
    let shut = vaults.keep("home", &keeping);
    assert!(matches!(shut, Err(VaultError::Refused(_))));
}

#[test]
fn the_first_vault_makes_the_file() {
    let (app, folder, file) = managing("");
    std::fs::remove_file(&file).expect("removed");
    let vaults = app.core.vaults().expect("they are used");
    assert!(names(vaults).is_empty());
    let new = saving(vaults, None, "home", sealed(&folder, "home.sealed"));
    vaults.save(&new).expect("it is kept");
    assert_eq!(names(vaults), [("home".to_owned(), VaultState::Locked)]);
    assert!(file.exists());
}

#[test]
fn no_secret_of_a_vaults_settings_is_answered_or_said() {
    const WRITTEN: &str = "written-by-hand-99";
    const PLAIN: &str = "typed-in-plain-77";
    let (app, folder, file) = managing("");
    let key = folder.path().join("key.txt");
    let store = folder.path().join("home.sealed");
    let text = format!(
        "[vault.home]\nprovider = \"file\"\npath = '{}'\nkey = \"{WRITTEN}\"\nunlock_with = \"{WRITTEN}\"\n",
        store.display()
    );
    std::fs::write(&file, &text).expect("written");
    let vaults = app.core.vaults().expect("they are used");

    let listed = vaults.list().expect("they are listed");
    assert_eq!(listed.vaults[0].state, VaultState::Broken, "{listed:?}");
    let form = vaults.settings("home").expect("a form");
    assert_eq!(
        member(&form.settings, "key"),
        Some(form.placeholder.as_str())
    );
    assert_eq!(member(&form.settings, "path"), store.to_str());
    assert_eq!(form.unlock_with.as_deref(), Some(form.placeholder.as_str()));
    let unlocked = vaults.unlock("home", master(MASTER)).expect("answers");
    assert_eq!(unlocked.outcome, VaultOutcome::Unavailable);
    // The form as it is keeps what the file holds, which is still no way to keep it.
    let mut back = saving(vaults, Some("home"), "home", form.settings.clone());
    back.unlock_with = form.unlock_with.clone();
    let kept = vaults.check(&back).expect_err("a secret in plain");
    for said in [
        format!("{listed:?}"),
        format!("{form:?}"),
        format!("{unlocked:?}"),
        format!("{kept} {kept:?}"),
    ] {
        assert!(!said.contains(WRITTEN), "{said}");
    }

    let mut settings = Map::new();
    settings.set("path", Value::from(store.to_str().expect("a path")));
    settings.set("key", Value::from(PLAIN));
    let plain = saving(vaults, Some("home"), "home", settings.clone().into());
    let refused = vaults.save(&plain).expect_err("a secret in plain");
    let said = format!("{refused}");
    assert!(said.contains("key") && !said.contains(PLAIN), "{said}");
    assert_eq!(std::fs::read_to_string(&file).expect("read"), text);

    // Where it is kept is no secret, and is shown.
    std::fs::write(&key, "the key").expect("written");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mine = std::fs::Permissions::from_mode(0o600);
        std::fs::set_permissions(&key, mine).expect("mine alone");
    }
    let named = format!("file:{}", key.display());
    settings.set("key", Value::from(named.as_str()));
    let good = saving(vaults, Some("home"), "home", settings.into());
    vaults.save(&good).expect("it is kept");
    let form = vaults.settings("home").expect("a form");
    assert_eq!(member(&form.settings, "key"), Some(named.as_str()));
    let written = std::fs::read_to_string(&file).expect("read");
    assert!(!written.contains(WRITTEN), "{written}");
}

#[test]
fn a_table_that_cannot_be_used_costs_the_others_nothing() {
    let (app, folder, file) = managing("");
    let vaults = app.core.vaults().expect("they are used");
    let new = saving(vaults, None, "home", sealed(&folder, "home.sealed"));
    vaults.save(&new).expect("it is kept");
    set_up(vaults, "home");
    let written = std::fs::read_to_string(&file).expect("read");
    let more = "\n[vault.odd]\nprovider = \"no-such\"\n";
    std::fs::write(&file, format!("{written}{more}")).expect("written");
    let listed = vaults.list().expect("they are listed").vaults;
    assert_eq!(listed[0].state, VaultState::Unlocked, "{listed:?}");
    assert_eq!(listed[1].state, VaultState::Broken);
    assert!(listed[1].why.is_some());

    let refused = |saving: &VaultSaving| {
        let error = vaults.save(saving).expect_err("refused");
        error.to_string()
    };
    for (name, word) in [("", "name"), ("a/b", "slash"), ("home", "already")] {
        let new = saving(vaults, None, name, sealed(&folder, "x.sealed"));
        let said = refused(&new);
        assert!(said.contains(word), "{said}");
    }
    let gone = saving(
        vaults,
        Some("cellar"),
        "cellar",
        sealed(&folder, "x.sealed"),
    );
    assert!(matches!(vaults.save(&gone), Err(VaultError::NotThere(_))));
    let mut own = saving(vaults, None, "attic", sealed(&folder, "x.sealed"));
    own.unlock_with = Some("secret:attic/box#password".to_owned());
    assert!(refused(&own).contains("itself"));

    // Two that would need each other.
    let mut first = saving(vaults, None, "attic", sealed(&folder, "x.sealed"));
    first.unlock_with = Some("secret:cellar/box#password".to_owned());
    vaults.save(&first).expect("it is kept");
    let mut second = saving(vaults, None, "cellar", sealed(&folder, "y.sealed"));
    second.unlock_with = Some("secret:attic/box#password".to_owned());
    assert!(matches!(vaults.check(&second), Err(VaultError::Refused(_))));
}

#[test]
fn a_file_that_is_not_toml_is_written_whole_only_when_the_person_says_so() {
    let text = "#!json\n{\"vault\": {}}\n";
    let (app, folder, file) = managing(text);
    let vaults = app.core.vaults().expect("they are used");
    assert!(!vaults.list().expect("listed").toml);
    let mut new = saving(vaults, None, "home", sealed(&folder, "home.sealed"));
    let said = vaults.save(&new).expect_err("refused").to_string();
    assert!(said.contains("not TOML"), "{said}");
    assert_eq!(std::fs::read_to_string(&file).expect("read"), text);
    new.write_whole = true;
    vaults.save(&new).expect("it is written whole");
    assert_eq!(names(vaults), [("home".to_owned(), VaultState::Locked)]);
    let revision = vaults.list().expect("listed").revision;
    assert!(vaults.remove("home", &revision, false).is_err());
    vaults
        .remove("home", &revision, true)
        .expect("it is written whole");
    assert!(names(vaults).is_empty());
}

#[test]
fn an_app_in_another_language_reaches_the_vaults() {
    let (app, folder, _file) = managing("# Mine.\n");
    let mut registry = Registry::new("test", "1");
    registry
        .register_local("the core", app_local::library)
        .expect("it registers");
    let offer = registry
        .offer::<dyn Core>("bohio_app_core")
        .expect("it is offered")
        .expect("its table fits");
    let core = offer
        .instantiate(&app.settings.to_value().expect("settings"))
        .expect("an instance");
    let vaults = core.vaults().expect("the vaults");
    assert!(!vaults.providers().expect("told").providers.is_empty());
    let mut new = VaultSaving::default();
    new.name = "home".to_owned();
    new.provider = "file".to_owned();
    new.settings = Some(sealed(&folder, "home.sealed"));
    vaults.check(new.clone()).expect("it could be kept");
    let late = vaults
        .save(new.clone())
        .expect_err("no revision of this file");
    assert!(late.is_busy(), "{late}");
    new.revision = vaults.list().expect("listed").revision;
    vaults.save(new).expect("it is kept");
    assert_eq!(vaults.vault("home").expect("there").provider, "file");
    assert!(vaults.vault("cellar").expect_err("none").is_not_found());

    let plain = bohio_app::model::Settings::new(folder.path().join("other-key"));
    let core = offer
        .instantiate(&plain.to_value().expect("settings"))
        .expect("an instance");
    assert!(core.vaults().is_err(), "a core that leaves them alone");
}

mod app_local {
    use super::CoreProvider;
    guatiao::local_providers!(CoreProvider);
}

#[test]
fn an_outline_asks_no_vault_how_it_stands() {
    let (app, folder, _file) = managing("[vault.odd]\nprovider = \"no-such-provider\"\n");
    let vaults = app.core.vaults().expect("they are used");
    let new = saving(vaults, None, "home", sealed(&folder, "home.sealed"));
    vaults.save(&new).expect("it is kept");
    let outline = vaults.outline().expect("an outline");
    let states: Vec<_> = outline
        .vaults
        .iter()
        .map(|row| (row.name.as_str(), row.state, row.why.is_some()))
        .collect();
    assert_eq!(
        states,
        [
            ("home", VaultState::Unknown, false),
            ("odd", VaultState::Broken, true)
        ]
    );
    assert_eq!(outline.revision, vaults.list().expect("listed").revision);
}
