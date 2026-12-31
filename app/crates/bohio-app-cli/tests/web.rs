//! The core served over guatiao's link, called through a socket of loopback.

mod support;

use std::sync::Arc;
use std::thread;
use std::time::Instant;

use bohio_app::kinds::Core;
use bohio_app::model::{Event, Open, Surface};
use bohio_app_cli::Web;
use guatiao::library::Registry;
use guatiao_source_remote::transport::ws::WsConnect;
use guatiao_source_remote::{LinkOptions, RemoteSource, Trust};

use support::node::TestNode;
use support::{Home, WAIT, until};

/// The core a new link to `web` is handed, and what ends that link.
fn link(address: &str, key: &str) -> (Arc<dyn Core>, Registry, RemoteSource) {
    let connect = WsConnect::new(&format!("ws://{address}/"));
    let options = LinkOptions::new(Trust::Trusted).key(key.as_bytes());
    let source = RemoteSource::new(Box::new(connect), options);
    let mut registry = Registry::new("page", "1");
    registry
        .add_source("web", source.clone())
        .expect("it is added");
    let refused = registry.refresh().refused;
    assert!(refused.is_empty(), "{refused:?}");
    let core = registry
        .offers::<dyn Core>()
        .next()
        .expect("a core is offered")
        .shared()
        .expect("it exists already");
    (core, registry, source)
}

#[test]
fn a_terminal_opened_over_a_link_ends_with_the_link() {
    let home = Home::new();
    let node = TestNode::start();
    node.admit(&home);
    let web = Web::bind(home.places().settings(), 0).expect("it listens");
    let address = web.address().expect("an address").to_string();
    let key = web.key().to_owned();
    thread::spawn(move || web.run());

    let (core, registry, source) = link(&address, &key);
    let surface = Surface::Terminal {
        shell: Some(if cfg!(windows) { "cmd" } else { "sh" }.to_owned()),
        folder: None,
        term: None,
        columns: None,
        rows: None,
    };
    let request = Open::new(node.address.clone(), surface).node(node.id.clone());
    let id = core.open(request).expect("it begins");

    let (say, needle) = if cfg!(windows) {
        ("set /a 40000+2345\r", "42345")
    } else {
        ("echo $((40000+2345))\r", "42345")
    };
    let mut printed = String::new();
    let end = Instant::now() + WAIT;
    while !printed.contains(needle) {
        assert!(Instant::now() < end, "{printed}");
        for event in core.news(100).expect("news").events {
            match event {
                Event::Opened { session, .. } => {
                    assert_eq!(session, id);
                    let session = core.session(id).expect("the session");
                    session.write(say.as_bytes()).expect("typed");
                }
                Event::Output { data, .. } => printed.push_str(&String::from_utf8_lossy(&data.0)),
                other => panic!("{other:?}"),
            }
        }
    }

    // A second link has a core of its own, which knows nothing of the first one's session.
    let (other, _its_registry, _its_link) = link(&address, &key);
    let Err(unknown) = other.session(id) else {
        panic!("one link sees the session of another");
    };
    assert!(unknown.is_not_found(), "{unknown}");

    assert_eq!(node.links(), 1, "the session holds its link to the node");
    drop((core, registry));
    source.disconnect();
    until("the node still has the session's link", || {
        node.links() == 0
    });
}
