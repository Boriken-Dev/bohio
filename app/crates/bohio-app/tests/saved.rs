//! Connections the person keeps, opened as they are kept, and what is remembered of it.

mod common;

use bohio::policy::Permission;
use bohio_app::model::{Ending, Open, Settings};
use bohio_app::{BohioApp, Error};
use bohio_app_collection::{Collection, Folder, Profile, Record};

use common::*;

fn kept(app: &App) -> &Collection {
    app.core.collection().expect("a collection")
}

/// The one opening there is, once it is said how it went.
fn outcome(app: &App) -> (String, Option<String>, Option<String>) {
    let until = std::time::Instant::now() + WAIT;
    loop {
        let history = kept(app).history().expect("it reads");
        assert!(history.len() < 2, "{history:?}");
        if let Some(one) = history.into_iter().find(|one| one.outcome.is_some()) {
            return (one.name, one.connection, one.outcome);
        }
        assert!(std::time::Instant::now() < until, "nothing is remembered");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[test]
fn a_session_is_kept_and_opened_again_from_what_was_kept() {
    let node = TestNode::tcp();
    let app = App::new();
    node.admit(&app, [Permission::Shell]);
    let asked = Open::new(node.address(), terminal()).node(node.id.to_string());
    let mut connection = app.core.connection_of(&asked).expect("it reads");
    connection.name = "The node".to_owned();
    // What is inherited and means nothing to a node is passed over.
    let mut folder = Folder::default();
    folder.id = "f".to_owned();
    folder.username = Some("root".to_owned());
    folder.options.insert("agent".to_owned(), true.into());
    connection.parent = Some(folder.id.clone());
    let id = connection.id.clone();
    for record in [Record::Folder(folder), Record::Connection(connection)] {
        kept(&app).save(&record, None).expect("it is kept");
    }

    let session = app.core.open_saved(&id).expect("it begins");
    let mut opened = Opened {
        app: &app,
        id: session,
        session: app.core.session(session).expect("the session"),
        heard: Heard::default(),
    };
    opened.until("it opens", |heard| heard.opened);
    assert!(opened.heard.asked.is_empty(), "the node is known");
    assert_eq!(
        outcome(&app),
        ("The node".to_owned(), Some(id), Some("opened".to_owned()))
    );
    opened.type_in(LEAVE);
    assert_eq!(opened.ended().0, Ending::Exited);
    assert_eq!(outcome(&app).2.as_deref(), Some("opened"));
}

#[test]
fn what_is_kept_is_remembered_with_how_it_went_and_what_is_opened_once_is_not() {
    let mut node = TestNode::tcp();
    let address = node.address();
    node.end();
    let app = App::new();
    let asked = Open::new(address.as_str(), terminal());
    let mut opened = app.begin(asked.clone());
    assert_eq!(opened.ended().0, Ending::Unreachable);

    let mut connection = app.core.connection_of(&asked).expect("it reads");
    // The profile holds for what is not kept too.
    let port = connection.port.take();
    let mut profile = Profile::default();
    profile.id = "p".to_owned();
    profile.port = port;
    profile.matches.scheme = Some("bohio".to_owned());
    kept(&app)
        .save(&Record::Profile(profile), None)
        .expect("kept");
    let once = app.core.open_once(&connection).expect("it begins");
    assert_eq!(app.hears(once).ended().0, Ending::Unreachable);
    assert!(kept(&app).history().expect("it reads").is_empty());

    let id = connection.id.clone();
    let record = Record::Connection(connection);
    kept(&app).save(&record, None).expect("kept");
    let saved = app.core.open_saved(&id).expect("it begins");
    assert_eq!(app.hears(saved).ended().0, Ending::Unreachable);
    let (_, connection, how) = outcome(&app);
    assert_eq!(connection, Some(id));
    assert_eq!(how.as_deref(), Some("unreachable"));
    assert_eq!(
        kept(&app).history().expect("it reads")[0].address,
        format!("tcp://{address}")
    );
}

#[test]
fn without_a_usable_collection_sessions_open_all_the_same() {
    let folder = tempfile::tempdir().expect("a folder");
    let config = folder.path().join("bohio-app.cfg");
    std::fs::write(&config, "colection = 'x'").expect("written");
    let settings = Settings::new(folder.path().join("key"))
        .collection(folder.path().join("collection.sqlite3"), Some(config));
    let core = BohioApp::new(&settings).expect("a core");
    let Err(Error::NoCollection(words)) = core.collection() else {
        panic!("a misspelled setting is told");
    };
    assert!(words.contains("bohio-app.cfg"), "{words}");
    assert!(matches!(core.open_saved("x"), Err(Error::NoCollection(_))));
    core.open(Open::new("127.0.0.1:1", terminal()))
        .expect("it begins");
}
