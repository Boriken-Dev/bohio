//! `web`: the page's files and its link on one port of loopback, the core served over that link, and how each ends.

mod support;

use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use bohio_app::kinds::Core;
use bohio_app::model::{Event, Open, Surface};
use bohio_app_cli::{Cli, Command, Web, World};
use clap::Parser;
use guatiao::library::Registry;
use guatiao_source_remote::transport::ws::WsConnect;
use guatiao_source_remote::{LinkOptions, RemoteSource, Trust};

use support::node::TestNode;
use support::{Home, NoApp, Shared, WAIT, typed, until};

/// Stand-ins for what `flutter build web` writes, each with the type it has to be answered as.
const FILES: [(&str, &str, &str); 10] = [
    ("index.html", "text/html", "<!DOCTYPE html>"),
    ("main.dart.js", "text/javascript", "main();"),
    ("canvaskit/canvaskit.wasm", "application/wasm", "\0asm"),
    ("assets/FontManifest.json", "application/json", "[]"),
    (
        "assets/AssetManifest.bin",
        "application/octet-stream",
        "bin",
    ),
    ("assets/fonts/a.ttf", "font/ttf", "ttf"),
    ("assets/fonts/b.otf", "font/otf", "otf"),
    ("icons/Icon-192.png", "image/png", "png"),
    ("favicon.ico", "image/x-icon", "ico"),
    ("assets/a b.png", "image/png", "spaced"),
];

/// What is in no answer: a file beside the page's folder.
const SECRET: &str = "not of the page";

/// A folder of a page, inside one that also holds [`SECRET`].
struct Pages(tempfile::TempDir);

impl Pages {
    fn new() -> Self {
        let around = tempfile::tempdir().expect("a folder");
        for (name, _, content) in FILES {
            let file = around.path().join("web").join(name);
            std::fs::create_dir_all(file.parent().expect("a folder")).expect("made");
            std::fs::write(file, content).expect("written");
        }
        std::fs::write(around.path().join("secret.txt"), SECRET).expect("written");
        Self(around)
    }

    fn folder(&self) -> PathBuf {
        self.0.path().join("web")
    }
}

/// A server over `home` for the files of `pages`, gone with the test's process.
fn serve(home: &Home, pages: &Pages) -> (SocketAddr, String) {
    let web = Web::bind(home.places().settings(), &pages.folder(), 0).expect("it listens");
    let address = web.address().expect("an address");
    let key = web.key().to_owned();
    thread::spawn(move || web.run(Arc::default()));
    (address, key)
}

struct Answered {
    status: u16,
    /// The status line and the headers, in small letters.
    head: String,
    body: String,
}

/// Sends `head`, the lines of a request, and reads the answer.
fn ask(address: SocketAddr, head: &str) -> Answered {
    let mut stream = TcpStream::connect(address).expect("it connects");
    stream.set_read_timeout(Some(WAIT)).expect("a timeout");
    write!(stream, "{head}\r\n\r\n").expect("sent");
    let mut said = Vec::new();
    let mut byte = [0];
    while !said.ends_with(b"\r\n\r\n") {
        stream.read_exact(&mut byte).expect("a head");
        said.push(byte[0]);
    }
    let head = String::from_utf8(said).expect("text").to_ascii_lowercase();
    let status = head[9..12].parse().expect("a status");
    // A connection may be kept open, so the body is as long as it is said to be.
    let length = head
        .lines()
        .find_map(|line| line.strip_prefix("content-length: "))
        .map_or(0, |length| length.parse().expect("a length"));
    let mut body = vec![0; length];
    stream.read_exact(&mut body).expect("a body");
    Answered {
        status,
        head,
        body: String::from_utf8_lossy(&body).into_owned(),
    }
}

fn get(address: SocketAddr, path: &str) -> Answered {
    let head = format!("GET {path} HTTP/1.1\r\nHost: {address}\r\nConnection: close");
    ask(address, &head)
}

/// Asks for the link with `lines` beside what every WebSocket says.
fn upgrade(address: SocketAddr, lines: &str) -> Answered {
    let head = format!(
        "GET /link HTTP/1.1\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\n\
         Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n{lines}"
    );
    ask(address, &head)
}

fn guarded(answer: &Answered) {
    for line in [
        "cache-control: no-store\r\n",
        "x-content-type-options: nosniff\r\n",
        "referrer-policy: no-referrer\r\n",
        "content-security-policy: default-src 'self'; script-src 'self' 'wasm-unsafe-eval';",
        "frame-ancestors 'none'",
    ] {
        assert!(answer.head.contains(line), "{line}: {}", answer.head);
    }
}

#[test]
fn the_files_of_the_folder_are_answered_with_their_types_and_no_others() {
    let (home, pages) = (Home::new(), Pages::new());
    let (address, _) = serve(&home, &pages);

    for (name, kind, content) in FILES {
        let answer = get(address, &format!("/{}", name.replace(' ', "%20")));
        assert_eq!(answer.status, 200, "{name}");
        let typed = format!("content-type: {kind}\r\n");
        assert!(answer.head.contains(&typed), "{name}: {}", answer.head);
        assert_eq!(answer.body, content, "{name}");
        guarded(&answer);
    }
    assert_eq!(get(address, "/").body, "<!DOCTYPE html>");

    let outside = pages.0.path().join("secret.txt");
    let outside = outside.to_str().expect("a path").replace('\\', "/");
    for path in [
        "/../secret.txt",
        "/%2e%2e/secret.txt",
        "/..%2fsecret.txt",
        "/..%5csecret.txt",
        "/assets/../../secret.txt",
        "//../secret.txt",
        &format!("/{outside}"),
        &format!("//{outside}"),
        "/nothing",
    ] {
        let answer = get(address, path);
        assert_eq!(answer.status, 404, "{path}: {}", answer.body);
        assert_eq!(answer.body, "", "{path}");
        guarded(&answer);
    }
    // A folder is not listed.
    for path in ["/assets/", "/canvaskit/"] {
        let answer = get(address, path);
        assert_eq!(answer.status, 404, "{path}");
        assert_eq!(answer.body, "", "{path}");
    }
}

#[test]
fn a_link_is_for_this_address_and_its_own_page() {
    let (home, pages) = (Home::new(), Pages::new());
    let (address, _) = serve(&home, &pages);
    let port = address.port();
    let here = format!("127.0.0.1:{port}");
    let named = format!("localhost:{port}");
    let page = |host: &str, origin: &str| format!("Host: {host}\r\nOrigin: {origin}");

    for lines in [
        page(&here, &format!("http://{here}")),
        page(&named, &format!("http://{named}")),
        // A program that is no browser names no page.
        format!("Host: {here}"),
    ] {
        let answer = upgrade(address, &lines);
        assert_eq!(answer.status, 101, "{lines}");
        // RFC 6455, section 1.3: the answer to its sample key.
        assert!(answer.head.contains("s3pplmbitxaq9kygzzhzrbk+xoo="));
    }
    for lines in [
        page("example.com", "http://example.com"),
        page(&format!("example.com:{port}"), &format!("http://{here}")),
        page("127.0.0.1:1", "http://127.0.0.1:1"),
        page("127.0.0.1", "http://127.0.0.1"),
        page(&here, "http://example.com"),
        page(&here, "null"),
        page(&here, &format!("https://{here}")),
        page(&here, &format!("http://{named}")),
        format!("Origin: http://{here}"),
    ] {
        let answer = upgrade(address, &lines);
        assert_eq!(answer.status, 403, "{lines}");
        guarded(&answer);
    }
    assert_eq!(get(address, "/link").status, 400);
}

/// The registry a new link to `address` with `key` fills, what ends the link, and why nothing came of it.
fn dial(address: SocketAddr, key: &str) -> (Registry, RemoteSource, Vec<String>) {
    let connect = WsConnect::new(&format!("ws://{address}/link"));
    let options = LinkOptions::new(Trust::Trusted).key(key.as_bytes());
    let source = RemoteSource::new(Box::new(connect), options);
    let mut registry = Registry::new("page", "1");
    registry
        .add_source("web", source.clone())
        .expect("it is added");
    let refused = registry.refresh().refused;
    let refused = refused.iter().map(|each| format!("{each:?}")).collect();
    (registry, source, refused)
}

/// The core a new link is handed, and what ends that link.
fn link(address: SocketAddr, key: &str) -> (Arc<dyn Core>, Registry, RemoteSource) {
    let (registry, source, refused) = dial(address, key);
    assert!(refused.is_empty(), "{refused:?}");
    let core = registry
        .offers::<dyn Core>()
        .next()
        .expect("a core is offered")
        .shared()
        .expect("it exists already");
    (core, registry, source)
}

/// Opens a terminal of `node` through `core` and reads it until it has done what was typed.
fn terminal(core: &dyn Core, node: &TestNode) -> u64 {
    let surface = Surface::Terminal {
        shell: Some(if cfg!(windows) { "cmd" } else { "sh" }.to_owned()),
        folder: None,
        term: None,
        columns: None,
        rows: None,
    };
    let request = Open::new(node.address.clone(), surface).node(node.id.clone());
    let id = core.open(request).expect("it begins");

    let say = if cfg!(windows) {
        "set /a 40000+2345\r"
    } else {
        "echo $((40000+2345))\r"
    };
    let mut printed = String::new();
    let end = Instant::now() + WAIT;
    while !printed.contains("42345") {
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
    id
}

#[test]
fn a_wrong_key_is_handed_no_core() {
    let (home, pages) = (Home::new(), Pages::new());
    let (address, key) = serve(&home, &pages);
    let wrong = "0".repeat(key.len());
    let (registry, _source, refused) = dial(address, &wrong);
    assert!(!refused.is_empty());
    assert!(registry.offers::<dyn Core>().next().is_none());
}

#[test]
fn links_stand_by_themselves_and_their_sessions_end_with_them() {
    let (home, pages) = (Home::new(), Pages::new());
    let node = TestNode::start();
    node.admit(&home);
    let (address, key) = serve(&home, &pages);

    let (core, registry, source) = link(address, &key);
    let (other, its_registry, its_source) = link(address, &key);
    let id = terminal(&*core, &node);
    let Err(unknown) = other.session(id) else {
        panic!("one link sees the session of another");
    };
    assert!(unknown.is_not_found(), "{unknown}");
    terminal(&*other, &node);
    assert_eq!(node.links(), 2, "each session holds a link to the node");

    drop((core, registry));
    source.disconnect();
    until("the node still has the first session's link", || {
        node.links() == 1
    });
    drop((other, its_registry));
    its_source.disconnect();
    until("the node still has the second session's link", || {
        node.links() == 0
    });
}

/// A way to `to` that can be cut, as when a page's process is ended: nothing says goodbye. The `Host` it passes on is that
/// of `to`.
fn way(to: SocketAddr) -> (SocketAddr, impl FnOnce()) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("it listens");
    let at = listener.local_addr().expect("an address");
    let ends = thread::spawn(move || {
        let (mut near, _) = listener.accept().expect("a page");
        let mut head = Vec::new();
        let mut byte = [0];
        while !head.ends_with(b"\r\n\r\n") {
            near.read_exact(&mut byte).expect("a request");
            head.push(byte[0]);
        }
        let head = String::from_utf8(head).expect("text");
        let mut far = TcpStream::connect(to).expect("it connects");
        far.write_all(head.replace(&at.to_string(), &to.to_string()).as_bytes())
            .expect("sent");
        for (mut from, mut into) in [
            (near.try_clone(), far.try_clone()),
            (far.try_clone(), near.try_clone()),
        ]
        .map(|(from, into)| (from.expect("a handle"), into.expect("a handle")))
        {
            thread::spawn(move || std::io::copy(&mut from, &mut into));
        }
        [near, far]
    });
    (at, move || {
        for end in ends.join().expect("the way") {
            end.shutdown(Shutdown::Both).expect("cut");
        }
    })
}

#[test]
fn a_page_that_goes_without_a_goodbye_ends_its_sessions() {
    let (home, pages) = (Home::new(), Pages::new());
    let node = TestNode::start();
    node.admit(&home);
    let (address, key) = serve(&home, &pages);

    let (through, cut) = way(address);
    let (core, _registry, _source) = link(through, &key);
    terminal(&*core, &node);
    assert_eq!(node.links(), 1);
    cut();
    until("the node still has the session's link", || {
        node.links() == 0
    });
}

/// Runs `web` over `home` with `args`, in a thread of its own.
fn command(
    home: &Home,
    pages: Option<PathBuf>,
    args: &[&str],
) -> (Shared, Shared, Arc<AtomicBool>, thread::JoinHandle<u8>) {
    let cli = Cli::try_parse_from(["bohio-app-cli", "web"].iter().chain(args)).expect("it parses");
    let mut places = home.places();
    places.web = pages;
    let (out, err) = (Shared::default(), Shared::default());
    let stop = Arc::new(AtomicBool::new(false));
    let running = thread::spawn({
        let (mut out, mut err, stop) = (out.clone(), err.clone(), Arc::clone(&stop));
        move || {
            let mut app = NoApp::default();
            let world = World {
                out: &mut out,
                err: &mut err,
                ask: None,
                app: &mut app,
                input: typed(""),
                stop,
            };
            bohio_app_cli::run(&cli, &places, world)
        }
    });
    (out, err, stop, running)
}

#[test]
fn web_prints_one_address_and_ends_its_sessions_when_asked_to_stop() {
    let (home, pages) = (Home::new(), Pages::new());
    let node = TestNode::start();
    node.admit(&home);
    let (out, err, stop, running) = command(&home, Some(pages.folder()), &["--port", "0"]);

    out.until("\n");
    let said = out.text();
    let line = said.strip_suffix('\n').expect("one line");
    let (address, key) = line
        .strip_prefix("http://")
        .and_then(|rest| rest.split_once("/#"))
        .expect("an address with its key");
    assert_eq!(key.len(), 32, "{said}");
    assert!(key.chars().all(|c| c.is_ascii_hexdigit()), "{said}");
    let address: SocketAddr = address.parse().expect("an address");
    assert!(address.ip().is_loopback(), "{said}");
    assert_eq!(get(address, "/").body, "<!DOCTYPE html>");

    let (core, _registry, _source) = link(address, key);
    terminal(&*core, &node);
    assert_eq!(node.links(), 1);
    let asked = Instant::now();
    stop.store(true, Ordering::SeqCst);
    until("it goes on", || running.is_finished());
    // Sooner than the longest the end waits, so the cores were gone when it ended.
    assert!(
        asked.elapsed() < Duration::from_secs(4),
        "{:?}",
        asked.elapsed()
    );
    assert_eq!(running.join().expect("the run"), 0, "{}", err.text());
    assert_eq!(out.text(), said, "one address and nothing else");
    assert_eq!(err.text(), "");
    until("the node still has the session's link", || {
        node.links() == 0
    });
    assert!(TcpStream::connect(address).is_err(), "it still listens");
}

#[test]
fn web_says_that_a_port_is_in_use_and_how_a_page_is_made() {
    let (home, pages) = (Home::new(), Pages::new());
    let taken = TcpListener::bind("127.0.0.1:0").expect("it listens");
    let port = taken.local_addr().expect("an address").port().to_string();
    let (out, err, _stop, running) = command(&home, Some(pages.folder()), &["--port", &port]);
    until("it goes on", || running.is_finished());
    assert_eq!(running.join().expect("the run"), 1);
    assert_eq!(out.text(), "");
    let words = format!("port {port} is in use");
    assert!(err.text().contains(&words), "{}", err.text());

    for folder in [None, Some(home.file("web"))] {
        let (out, err, _stop, running) = command(&home, folder, &["--port", "0"]);
        until("it goes on", || running.is_finished());
        assert_eq!(running.join().expect("the run"), 1);
        assert_eq!(out.text(), "");
        let words = "flutter build web --no-web-resources-cdn --csp";
        assert!(err.text().contains(words), "{}", err.text());
    }
}

#[test]
fn web_serves_at_8390_when_no_port_is_named() {
    let cli = Cli::try_parse_from(["bohio-app-cli", "web"]).expect("it parses");
    assert!(matches!(cli.command, Command::Web { port: 8390 }));
}
