//! `bohio-vscode/1` served by a node over memory pipes: a server installed from an uploaded or downloaded archive, started, found
//! running again and reached through streams, against a stand-in for the server (the editor's real one is measured separately).
//! Nothing here leaves the machine: the download is from a loopback address.

#![forbid(unsafe_code)]

mod support;

use std::fs;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use bohio::config::{NodeConfig, Span, VscodeConfig};
use bohio::link::{NodeEvent, NodeEvents};
use bohio::node::{MemoryGrants, MemoryKeys, Node, PeerLink};
use bohio::policy::{Grant, Permission};
use bohio_client::Error;
use bohio_client::link::{Settings, stream};
use bohio_proto::vscode::{Op, Request, State};
use bohio_proto::{ErrorBody, ErrorCode};
use cabuya::auth::{Identity, Method};
use cabuya::mux::StreamEnd;
use coqui_peer::PeerId;
use coqui_transport::{Channel, StreamChannel, memory};

const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";
const WAIT: Duration = Duration::from_secs(30);

#[derive(Default)]
struct Recorder(Mutex<Vec<NodeEvent>>);

impl NodeEvents for Recorder {
    fn event(&self, event: &NodeEvent) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(event.clone());
    }
}

struct Wire {
    channels: [Arc<StreamChannel>; 2],
    threads: Vec<JoinHandle<()>>,
}

impl Drop for Wire {
    fn drop(&mut self) {
        for channel in &self.channels {
            channel.close();
        }
        for handle in self.threads.drain(..) {
            let _ = handle.join();
        }
    }
}

struct World {
    link: PeerLink,
    events: Arc<Recorder>,
    grants: Arc<MemoryGrants>,
    client: PeerId,
    _wire: Wire,
}

/// A folder of the test's own, removed after the node and the servers it started are gone.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("bohio-vscode-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn root(&self) -> PathBuf {
        self.0.join("servers")
    }

    fn installed(&self) -> PathBuf {
        self.root().join("vscode-stable-linux-x64").join(COMMIT)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        thread::sleep(Duration::from_millis(200));
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn world(scratch: &Scratch, grant: Grant) -> World {
    world_with(scratch, grant, |_| {})
}

fn world_with(scratch: &Scratch, grant: Grant, adjust: impl FnOnce(&mut VscodeConfig)) -> World {
    let mut vscode = VscodeConfig {
        root: Some(scratch.root()),
        ..VscodeConfig::default()
    };
    adjust(&mut vscode);
    let mut config = NodeConfig {
        vscode,
        ..NodeConfig::default()
    };
    config.link.recheck = Span(Duration::from_millis(20));
    let events = Arc::new(Recorder::default());
    let make = |config: NodeConfig| {
        let identity = Identity::generate(Method::DEFAULT).expect("an identity");
        let id = identity.peer_id();
        let keys = Arc::new(MemoryKeys::new());
        let grants = Arc::new(MemoryGrants::new());
        let node =
            Node::new(config, identity, keys.clone(), grants.clone()).expect("the node is built");
        (node, id, keys, grants)
    };
    let (host, host_id, host_keys, host_grants) = make(config);
    let host = Arc::new(host.with_events(events.clone()));
    let (client, client_id, client_keys, _) = make(NodeConfig::default());
    let client = Arc::new(client);
    host_keys.accept(client_id);
    host_grants.set(client_id, grant);
    client_keys.accept(host_id);
    let settings = Settings::default();
    let (one, two) = memory::pipe(1024 * 1024);
    let dial_end = Arc::new(stream(one, &settings).expect("a channel"));
    let answer_end = Arc::new(stream(two, &settings).expect("a channel"));
    let threads = vec![
        thread::spawn({
            let (node, channel) = (client.clone(), dial_end.clone());
            move || {
                let _ = node.connect_channel(&*channel, &host_id, None);
                channel.close();
            }
        }),
        thread::spawn({
            let (node, channel) = (host, answer_end.clone());
            move || {
                node.serve_channel(&*channel, None);
                channel.close();
            }
        }),
    ];
    let until = Instant::now() + WAIT;
    let link = loop {
        if let Some(link) = client.peer(&host_id) {
            break link;
        }
        assert!(Instant::now() < until, "no link came up");
        thread::sleep(Duration::from_millis(20));
    };
    World {
        link,
        events,
        grants: host_grants,
        client: client_id,
        _wire: Wire {
            channels: [dial_end, answer_end],
            threads,
        },
    }
}

fn can() -> Grant {
    Grant::allowing([Permission::Info, Permission::Vscode])
}

fn remote(error: &Error) -> &ErrorBody {
    match error {
        Error::Remote(body) => body,
        other => panic!("expected the host's error, got {other:?}"),
    }
}

/// The server archive of the tests, for `COMMIT`: its path and SHA-256.
fn archive(dir: &Path) -> (PathBuf, String) {
    support::vscode::archive(dir, COMMIT)
}

fn opener(file: &Path) -> impl FnMut() -> std::io::Result<Box<dyn Read + Send>> {
    let file = file.to_owned();
    move || Ok(Box::new(fs::File::open(&file)?) as Box<dyn Read + Send>)
}

fn uploading(digest: &str) -> Request {
    let mut request = Request::new(Op::Prepare, COMMIT);
    request.offline = true;
    request.sha256 = Some(digest.to_owned());
    request
}

fn started(world: &World) -> bohio_proto::vscode::Reply {
    let mut request = Request::new(Op::Start, COMMIT);
    request.accept_license = true;
    bohio_client::vscode::start(&world.link, &request, Some(WAIT)).unwrap()
}

fn prepared(world: &World, file: &Path, digest: &str) {
    let mut source = opener(file);
    bohio_client::vscode::prepare(
        &world.link,
        &uploading(digest),
        Some(&mut source),
        Some(WAIT),
    )
    .unwrap();
}

#[test]
fn an_uploaded_server_is_installed_once_and_found_again() {
    let scratch = Scratch::new("upload");
    let (file, digest) = archive(&scratch.0);
    let world = world(&scratch, can());
    let mut source = opener(&file);
    let reply = bohio_client::vscode::prepare(
        &world.link,
        &uploading(&digest),
        Some(&mut source),
        Some(WAIT),
    )
    .unwrap();
    assert_eq!(reply.state, State::Installed);
    // The second ask needs no archive, and none is sent.
    let again =
        bohio_client::vscode::prepare(&world.link, &uploading(&digest), None, Some(WAIT)).unwrap();
    assert_eq!(again.state, State::Present);
    assert!(scratch.installed().join("product.json").is_file());
    assert!(scratch.installed().join("bin").is_dir());
    let left: Vec<_> = fs::read_dir(scratch.root().join(".incoming"))
        .unwrap()
        .flatten()
        .collect();
    assert!(
        left.is_empty(),
        "the received archive was left behind: {left:?}"
    );
    let events = world.events.0.lock().unwrap().clone();
    assert!(
        events.iter().any(|event| matches!(event, NodeEvent::Vscode { op, commit, outcome, .. } if op == "prepare" && commit == COMMIT && outcome == "installed")),
        "the owner hears who did what: {events:?}"
    );
}

/// The Windows servers are zips, which the `tar` of Windows and macOS reads.
#[cfg(any(windows, target_os = "macos"))]
#[test]
fn a_zip_is_installed_where_tar_reads_one() {
    let scratch = Scratch::new("zip");
    let (file, digest) = support::vscode::zip(&scratch.0, COMMIT);
    let world = world(&scratch, can());
    prepared(&world, &file, &digest);
    assert!(scratch.installed().join("product.json").is_file());
    assert!(scratch.installed().join("bin").is_dir());
    let reply = started(&world);
    assert_eq!(reply.state, State::Started);
}

#[test]
fn an_upload_with_the_wrong_digest_installs_nothing() {
    let scratch = Scratch::new("digest");
    let (file, digest) = archive(&scratch.0);
    let wrong = format!(
        "{}{}",
        &digest[..63],
        if digest.ends_with('0') { '1' } else { '0' }
    );
    let world = world(&scratch, can());
    let mut source = opener(&file);
    let error = bohio_client::vscode::prepare(
        &world.link,
        &uploading(&wrong),
        Some(&mut source),
        Some(WAIT),
    )
    .expect_err("the digest is wrong");
    assert!(remote(&error).message.contains("SHA-256"), "{error:?}");
    assert!(!scratch.installed().exists());
}

#[test]
fn an_offline_host_with_no_archive_to_send_says_so() {
    let scratch = Scratch::new("noarchive");
    let world = world(&scratch, can());
    let mut request = uploading(&"0".repeat(64));
    let error = bohio_client::vscode::prepare(&world.link, &request, None, Some(WAIT))
        .expect_err("nothing to send");
    assert_eq!(remote(&error).code, ErrorCode::Unavailable, "{error:?}");
    // Nor can the host take an upload it cannot check.
    request.sha256 = None;
    let error = bohio_client::vscode::prepare(&world.link, &request, None, Some(WAIT))
        .expect_err("no digest");
    assert!(remote(&error).message.contains("SHA-256"), "{error:?}");
}

/// Serves `file` to the next request on a loopback port, as the one place a server is downloaded from.
fn download_server(file: &Path) -> (String, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/server.tar.gz", listener.local_addr().unwrap());
    let body = fs::read(file).unwrap();
    let handle = thread::spawn(move || {
        let (mut connection, _) = listener.accept().unwrap();
        let mut request = vec![0_u8; 4096];
        let _ = connection.read(&mut request);
        let _ = write!(
            connection,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = connection.write_all(&body);
        let _ = connection.shutdown(Shutdown::Both);
    });
    (url, handle)
}

#[test]
fn a_host_that_can_download_the_server_does() {
    let scratch = Scratch::new("download");
    let (file, digest) = archive(&scratch.0);
    let (url, served) = download_server(&file);
    let world = world(&scratch, can());
    let mut request = Request::new(Op::Prepare, COMMIT);
    request.url = Some(url);
    request.sha256 = Some(digest);
    let reply = bohio_client::vscode::prepare(&world.link, &request, None, Some(WAIT)).unwrap();
    assert_eq!(reply.state, State::Installed);
    served.join().unwrap();
    assert!(scratch.installed().join("product.json").is_file());
}

#[test]
fn a_download_that_fails_asks_for_the_archive_and_takes_it() {
    let scratch = Scratch::new("fallback");
    let (file, digest) = archive(&scratch.0);
    // A port nothing listens on, with no retries so the test does not wait on them.
    let closed = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let world = world_with(&scratch, can(), |vscode| vscode.download_retries = 0);
    let mut request = Request::new(Op::Prepare, COMMIT);
    request.url = Some(format!("http://{closed}/server.tar.gz"));
    request.sha256 = Some(digest);
    let error = bohio_client::vscode::prepare(&world.link, &request, None, Some(WAIT))
        .expect_err("no archive to send");
    // The reason the download failed is told with the ask.
    assert_eq!(remote(&error).code, ErrorCode::Unavailable, "{error:?}");
    assert!(remote(&error).message.contains("download"), "{error:?}");
    let mut source = opener(&file);
    let reply = bohio_client::vscode::prepare(&world.link, &request, Some(&mut source), Some(WAIT))
        .unwrap();
    assert_eq!(reply.state, State::Installed);
}

/// One connection of the editor's: `asked` goes in through a local port, a stream carries it to the server, and what the server
/// answers comes back.
fn through(world: &World, request: &Request, asked: &[u8]) -> Vec<u8> {
    let local = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = local.local_addr().unwrap();
    thread::scope(|scope| {
        scope.spawn(|| {
            let (connection, _) = local.accept().unwrap();
            let (stream, _) = bohio_client::vscode::connect(&world.link, request).unwrap();
            cabuya::forward::pump(&*stream, &connection);
        });
        let mut client = TcpStream::connect(address).unwrap();
        client.set_read_timeout(Some(WAIT)).unwrap();
        client.write_all(asked).unwrap();
        let mut answer = Vec::new();
        let mut buffer = vec![0_u8; 65536];
        // An echo answers as much as it was sent; the version answers once and closes.
        while answer.len() < asked.len() || asked.starts_with(b"GET ") {
            match client.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(read) => answer.extend_from_slice(&buffer[..read]),
            }
        }
        let _ = client.shutdown(Shutdown::Both);
        answer
    })
}

#[test]
fn a_started_server_is_reached_by_streams_and_found_running_again() {
    let scratch = Scratch::new("start");
    let (file, digest) = archive(&scratch.0);
    let world = world(&scratch, can());
    prepared(&world, &file, &digest);

    // The license is the person's to accept.
    let error =
        bohio_client::vscode::start(&world.link, &Request::new(Op::Start, COMMIT), Some(WAIT))
            .expect_err("the license");
    assert!(remote(&error).message.contains("license"), "{error:?}");

    let first = started(&world);
    assert_eq!(first.state, State::Started);
    let (port, token) = (first.port.unwrap(), first.token.clone().unwrap());
    assert!(token.len() >= 32);
    // A second ask finds the same server, with the same token.
    let second = started(&world);
    assert_eq!((second.port, second.token), (Some(port), Some(token)));
    // The token is kept in a file only its user reads.
    let kept = fs::read_to_string(scratch.installed().join("bohio-token")).unwrap();
    assert_eq!(Some(kept), first.token);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = fs::metadata(scratch.installed().join("bohio-token"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o077, 0, "{mode:o}");
    }

    // Several connections, each its own stream, each answered by the server it reached.
    let connect = Request::new(Op::Connect, COMMIT);
    for round in 0..3 {
        let message = format!("hello {round} ").repeat(5000);
        let echoed = through(&world, &connect, message.as_bytes());
        assert_eq!(echoed, message.as_bytes());
        // The server answers /version with its commit, the way the editor asks.
        let text = through(
            &world,
            &connect,
            b"GET /version HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        );
        let text = String::from_utf8_lossy(&text);
        assert!(text.contains(COMMIT), "{text}");
    }
}

#[test]
fn a_server_ends_with_the_node_that_started_it() {
    let scratch = Scratch::new("ends");
    let (file, digest) = archive(&scratch.0);
    let port = {
        let world = world(&scratch, can());
        prepared(&world, &file, &digest);
        started(&world).port.unwrap()
    };
    let until = Instant::now() + WAIT;
    while TcpStream::connect(("127.0.0.1", port)).is_ok() {
        assert!(
            Instant::now() < until,
            "the server outlived the node that started it"
        );
        thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn the_node_runs_no_more_servers_than_it_is_set_to() {
    let scratch = Scratch::new("max");
    let (file, digest) = archive(&scratch.0);
    let world = world_with(&scratch, can(), |vscode| vscode.max_servers = 1);
    prepared(&world, &file, &digest);
    started(&world);
    // A second commit is a second server.
    let other = "fedcba9876543210fedcba9876543210fedcba98";
    let mut request = Request::new(Op::Prepare, other);
    request.offline = true;
    request.sha256 = Some(digest.clone());
    let mut source = opener(&file);
    // The stand-in reads its commit from the product.json of the folder it runs in.
    bohio_client::vscode::prepare(&world.link, &request, Some(&mut source), Some(WAIT)).unwrap();
    let mut second = Request::new(Op::Start, other);
    second.accept_license = true;
    let error = bohio_client::vscode::start(&world.link, &second, Some(WAIT))
        .expect_err("one server at most");
    assert_eq!(remote(&error).code, ErrorCode::Busy, "{error:?}");
}

#[test]
fn a_connection_before_the_server_started_is_refused_with_a_reason() {
    let scratch = Scratch::new("notstarted");
    let world = world(&scratch, can());
    let (stream, cause) =
        bohio_client::vscode::connect(&world.link, &Request::new(Op::Connect, COMMIT)).unwrap();
    assert!(matches!(stream.receive(Some(WAIT)), Ok(None) | Err(_)));
    match cause.end() {
        Some(StreamEnd::Refused(why)) => assert!(why.contains("not started"), "{why}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_server_that_ends_at_once_is_reported_with_its_log() {
    let scratch = Scratch::new("crash");
    let (file, digest) = archive(&scratch.0);
    let world = world(&scratch, can());
    prepared(&world, &file, &digest);
    // The server is told to fail by the program name it is started under.
    let product = scratch.installed().join("product.json");
    fs::write(
        &product,
        fs::read_to_string(&product)
            .unwrap()
            .replace("code-server", "no-such-program"),
    )
    .unwrap();
    let mut request = Request::new(Op::Start, COMMIT);
    request.accept_license = true;
    let error = bohio_client::vscode::start(&world.link, &request, Some(WAIT))
        .expect_err("the server cannot run");
    // A program that is not there fails to spawn, or, as a script of Windows, ends with the shell's complaint in the log.
    let message = &remote(&error).message;
    assert!(
        message.contains("could not start") || message.contains("before it listened"),
        "{message}"
    );
}

#[test]
fn a_key_that_was_not_granted_is_refused() {
    let scratch = Scratch::new("denied");
    let world = world(
        &scratch,
        Grant::allowing([Permission::Info, Permission::Exec]),
    );
    let mut request = Request::new(Op::Start, COMMIT);
    request.accept_license = true;
    let error =
        bohio_client::vscode::start(&world.link, &request, Some(WAIT)).expect_err("not granted");
    assert!(
        matches!(&error, Error::Remote(body) if body.code == ErrorCode::Denied && body.message.starts_with("refused"))
            || matches!(error, Error::Transport(_)),
        "{error:?}"
    );
    assert!(!scratch.root().exists(), "nothing was made for a stranger");
}

#[test]
fn a_node_with_the_server_off_says_unsupported() {
    let scratch = Scratch::new("off");
    let world = world_with(&scratch, can(), |vscode| vscode.enabled = false);
    let mut request = Request::new(Op::Start, COMMIT);
    request.accept_license = true;
    let error =
        bohio_client::vscode::start(&world.link, &request, Some(WAIT)).expect_err("switched off");
    assert_eq!(remote(&error).code, ErrorCode::Unsupported, "{error:?}");
}

#[test]
fn a_grant_taken_away_ends_a_running_connection_revoked() {
    let scratch = Scratch::new("revoked");
    let (file, digest) = archive(&scratch.0);
    let world = world(&scratch, can());
    prepared(&world, &file, &digest);
    started(&world);
    let (stream, cause) =
        bohio_client::vscode::connect(&world.link, &Request::new(Op::Connect, COMMIT)).unwrap();
    stream.send(b"ping").unwrap();
    assert_eq!(
        stream.receive(Some(WAIT)).unwrap().as_deref(),
        Some(&b"ping"[..])
    );
    world.grants.set(world.client, Grant::none());
    let until = Instant::now() + WAIT;
    loop {
        match stream.receive(Some(Duration::from_millis(200))) {
            Ok(Some(_)) => {}
            Err(coqui_transport::Failure::Timeout) if Instant::now() < until => {}
            _ => break,
        }
    }
    assert!(
        matches!(cause.end(), Some(StreamEnd::Revoked(_))),
        "{:?}",
        cause.end()
    );
}

#[test]
fn a_request_that_names_a_path_is_refused() {
    let scratch = Scratch::new("path");
    let world = world(&scratch, can());
    for commit in ["../../escape", "0123456 789"] {
        let mut request = Request::new(Op::Start, commit);
        request.accept_license = true;
        let error = bohio_client::vscode::start(&world.link, &request, Some(WAIT))
            .expect_err("not a commit");
        assert!(
            matches!(&error, Error::Remote(body) if body.message.starts_with("refused")),
            "{commit}: {error:?}"
        );
    }
    assert!(!scratch.0.join("escape").exists());
}
