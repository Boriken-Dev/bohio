//! The core as an app in another language reaches it: a provider built from settings.

mod common;

use bohio::policy::Permission;
use bohio_app::CoreProvider;
use bohio_app::kinds::Core;
use bohio_app::model::{Event, Found, News, Open, Tool};
use bohio_app_collection::Record;
use guatiao::library::Registry;
use guatiao::{FromValue, ToValue};

use common::*;

#[test]
fn two_instances_with_the_same_settings_are_one_core() {
    let node = TestNode::tcp();
    let app = App::new();
    node.admit(&app, [Permission::Shell]);
    let mut registry = Registry::new("test", "1");
    registry
        .register_local("the core", app_local::library)
        .expect("it registers");
    let offer = registry
        .offer::<dyn Core>("bohio_app_core")
        .expect("it is offered")
        .expect("its table fits");
    let settings = app.settings.to_value().unwrap();
    let main = offer.instantiate(&settings).expect("an instance");
    let pump = offer.instantiate(&settings).expect("another");
    assert_eq!(main.client_id().unwrap(), app.core.client_id().to_string());

    let request = Open::new(node.address(), terminal()).node(node.id.to_string());
    let connection = main.connection_of(request).unwrap();
    let saved = connection.id.clone();
    let record = Record::Connection(connection);
    let first = main.collection().unwrap();
    let revision = first.save(record.clone(), None).unwrap();
    // The other instance keeps the same, and a change made twice from one reading is told.
    let second = pump.collection().unwrap();
    let kept = second.contents().unwrap().records.remove(0);
    assert_eq!(kept.record, record);
    let Record::Connection(connection) = &record else {
        unreachable!("it is one")
    };
    assert_eq!(
        kept.resolved,
        Some(second.resolve(connection.clone()).unwrap())
    );
    second.save(record.clone(), Some(revision)).unwrap();
    let late = first.save(record, Some(revision)).unwrap_err();
    assert!(late.is_busy(), "{late}");
    let id = main.open_saved(&saved).unwrap();
    let mut printed = String::new();
    let mut typed = false;
    for _ in 0..200 {
        for event in pump.news(100).unwrap().events {
            match event {
                Event::Opened { session, .. } => {
                    assert_eq!(session, id);
                    main.session(id).unwrap().write(SAY.as_bytes()).unwrap();
                    typed = true;
                }
                Event::Output { data, .. } => printed.push_str(&String::from_utf8_lossy(&data.0)),
                other => panic!("{other:?}"),
            }
        }
        if printed.contains(NEEDLE) {
            break;
        }
    }
    assert!(typed && printed.contains(NEEDLE), "{printed}");
    let Err(gone) = main.session(id + 1) else {
        panic!("there is no such session");
    };
    assert!(gone.is_not_found());
}

#[test]
fn the_news_reads_back_as_it_was_written() {
    let news = News {
        events: vec![
            Event::Output {
                session: 1,
                data: guatiao::Bytes(vec![0, 255, 7]),
            },
            Event::Notice {
                session: 2,
                words: "said".to_owned(),
            },
        ],
    };
    let value = news.to_value().unwrap();
    assert_eq!(News::from_value(&value).unwrap(), news);
}

#[test]
fn another_tools_file_is_looked_at_and_then_taken() {
    let app = App::new();
    let mut registry = Registry::new("test", "1");
    registry
        .register_local("the core", app_local::library)
        .expect("it registers");
    let offer = registry
        .offer::<dyn Core>("bohio_app_core")
        .expect("it is offered")
        .expect("its table fits");
    let core = offer
        .instantiate(&app.settings.to_value().unwrap())
        .expect("an instance");
    let collection = core.collection().unwrap();

    let folder = tempfile::tempdir().expect("a folder");
    let file = folder.path().join("front.remmina");
    let text = "[remmina]\ngroup=lab\nprotocol=VNC\nserver=attic:1\npassword=aHVudGVyMg==\n";
    std::fs::write(&file, text).expect("written");
    let found = collection
        .look(Some(file.to_str().unwrap().to_owned()))
        .unwrap();
    assert_eq!(found.tool, Tool::Remmina);
    assert_eq!(found.leftovers[0].field, "password");
    assert_eq!(found.leftovers[0].value, None);
    assert!(
        found
            .records
            .iter()
            .all(|record| !matches!(record, Record::Connection(it) if !it.options.is_empty()))
    );
    let back = Found::from_value(&found.to_value().unwrap()).unwrap();
    assert_eq!(back, found);
    assert!(
        collection.contents().unwrap().records.is_empty(),
        "looking keeps nothing"
    );

    assert_eq!(collection.take(found.records.clone()).unwrap(), 2);
    let mut kept: Vec<Record> = collection
        .contents()
        .unwrap()
        .records
        .into_iter()
        .map(|kept| kept.record)
        .collect();
    kept.sort_by_key(|record| matches!(record, Record::Connection(_)));
    assert_eq!(kept, found.records);
    collection.take(found.records).expect_err("they are there");

    let missing = folder.path().join("none.reg");
    collection
        .look(Some(missing.to_str().unwrap().to_owned()))
        .expect_err("there is no such file");
}

mod app_local {
    use super::CoreProvider;
    guatiao::local_providers!(CoreProvider);
}
