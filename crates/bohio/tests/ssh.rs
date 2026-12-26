//! A machine reached over SSH, served by a node as sources: a peer runs a program and attaches the console on it, with
//! the node's grants deciding what the peer may do. The machine is an in-process SSH server (`sh` runs its commands).

#![forbid(unsafe_code)]

use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use bohio::access::Sources;
use bohio::config::{AccessConfig, NodeConfig, SourceTables, Span};
use bohio::node::{MemoryGrants, MemoryKeys, Node, PeerLink};
use bohio::policy::{Grant, Permission};
use bohio_api::Asker;
use bohio_api::guatiao::library::Object;
use bohio_api::testing::{FakeAnswer, FakeAsker, Questions};
use bohio_client::Error;
use bohio_client::control::Control;
use bohio_client::exec::Exec;
use bohio_client::link::{Settings, stream};
use bohio_client::shell::Shell;
use bohio_proto::ErrorCode;
use bohio_proto::exec::Request;
use bohio_proto::shell::{Answer, Input, Output, Request as ShellRequest};
use cabuya::auth::{Identity, Method};
use coqui_transport::{Channel, StreamChannel, memory};

#[path = "../../../providers/ssh/tests/support/mod.rs"]
mod support;
use support::{FakeSsh, shell_available};

const WAIT: Duration = Duration::from_secs(60);

macro_rules! need_shell {
    () => {
        if !shell_available() {
            eprintln!("SKIPPED: no `sh` on PATH for the in-process SSH server to run commands");
            return;
        }
    };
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
    _host: Arc<Node>,
    _wire: Wire,
}

fn tables(text: &str) -> SourceTables {
    #[derive(serde::Deserialize)]
    struct Whole {
        source: SourceTables,
    }
    toml::from_str::<Whole>(text).expect("source tables").source
}

/// A node that serves the ssh source `remote` (the table `source_toml`) as its terminal and exec sources, and a
/// client granted `grant`, linked over memory pipes.
fn world(source_toml: &str, grant: Grant) -> World {
    world_with(source_toml, grant, NodeConfig::default())
}

/// As [`world`], on a node with `config`.
fn world_with(source_toml: &str, grant: Grant, config: NodeConfig) -> World {
    let sources = Sources::unconfigured();
    sources
        .reconfigure(
            &tables(source_toml),
            &AccessConfig {
                terminal: Some(vec!["native".to_owned(), "remote".to_owned()]),
                desktop: Some(Vec::new()),
                exec: Some(vec!["native".to_owned(), "remote".to_owned()]),
                fs: Some(vec!["native".to_owned(), "remote".to_owned()]),
                ..AccessConfig::default()
            },
        )
        .expect("the sources build");
    let make = |sources: Option<Sources>, config: NodeConfig| {
        let identity = Identity::generate(Method::DEFAULT).expect("an identity");
        let id = identity.peer_id();
        let keys = Arc::new(MemoryKeys::new());
        let grants = Arc::new(MemoryGrants::new());
        let mut node = Node::new(config, identity, keys.clone(), grants.clone())
            .expect("the node is built")
            .with_path(std::env::var_os("PATH").unwrap_or_default());
        if let Some(sources) = sources {
            node = node.with_sources(sources);
        }
        let _ = Span(Duration::ZERO);
        (Arc::new(node), id, keys, grants)
    };
    let (host, host_id, host_keys, host_grants) = make(Some(sources), config);
    let (client, client_id, client_keys, _) = make(None, NodeConfig::default());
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
            let (node, channel) = (host.clone(), answer_end.clone());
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
        _host: host,
        _wire: Wire {
            channels: [dial_end, answer_end],
            threads,
        },
    }
}

fn source_toml(server: &FakeSsh, extra: &str) -> String {
    format!(
        "[source.remote]\nprovider = \"ssh\"\nhost = \"127.0.0.1\"\nport = {}\nuser = \"{}\"\nidentity = {:?}\nhost_key = \"{}\"\nagent = false\n{extra}",
        server.port,
        support::USER,
        server.identity().to_string_lossy(),
        server.pin()
    )
}

fn granted() -> Grant {
    Grant::allowing([Permission::Info, Permission::Exec, Permission::Shell])
        .with_sources(["remote"])
}

#[test]
fn a_peer_runs_a_program_on_the_machine_through_the_ssh_source() {
    need_shell!();
    let server = FakeSsh::start();
    let world = world(&source_toml(&server, ""), granted());
    let mut request = Request::argv(["sh", "-c", "echo out; echo err >&2; exit 4"]);
    request.source = Some("remote".to_owned());
    let done = Exec::start(&world.link, &request)
        .expect("the stream opens")
        .wait(Some(WAIT))
        .expect("the program ends");
    assert_eq!(String::from_utf8_lossy(&done.stdout), "out\n");
    assert_eq!(String::from_utf8_lossy(&done.stderr), "err\n");
    assert_eq!(done.exit.code, Some(4));
    assert!(
        server
            .seen
            .lock()
            .unwrap()
            .commands
            .iter()
            .any(|command| command.contains("'echo out; echo err >&2; exit 4'")),
        "the machine ran it"
    );
}

#[test]
fn a_peer_attaches_the_machines_login_shell_as_the_console_of_the_source() {
    need_shell!();
    let server = FakeSsh::start();
    let world = world(&source_toml(&server, ""), granted());
    let shell = Shell::start(
        &world.link,
        &ShellRequest::console(Some("remote")),
        Some(WAIT),
    )
    .expect("the console opens");
    shell.write(b"echo from-$((6*7))\n").expect("typing");
    let heard = shell
        .read_until(b"from-42", Some(Duration::from_secs(20)))
        .unwrap_or_else(|error| {
            panic!(
                "the machine does not answer ({error:?}); it saw {:?}",
                server.seen.lock().unwrap()
            )
        });
    assert!(String::from_utf8_lossy(&heard).contains("from-42"));
    assert!(
        server
            .seen
            .lock()
            .unwrap()
            .commands
            .contains(&"<shell>".to_owned())
    );
}

#[test]
fn info_lists_the_source_and_says_why_an_unreachable_one_is_not_available() {
    let server = FakeSsh::start();
    let world = world(&source_toml(&server, ""), granted());
    let info = Control::open(&world.link)
        .expect("control")
        .info(Some(WAIT))
        .expect("info");
    let remote = info
        .access
        .exec
        .iter()
        .find(|entry| entry.name == "remote")
        .expect("the source is listed");
    assert_eq!(remote.provider, "ssh");
    assert!(remote.available, "{remote:?}");

    // The same source on a port nothing listens on: the node starts, and `info` says why.
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = closed.local_addr().unwrap().port();
    drop(closed);
    let dead = source_toml(&server, "").replace(&server.port.to_string(), &port.to_string());
    let world = self::world(&dead, granted());
    let info = Control::open(&world.link)
        .expect("control")
        .info(Some(WAIT))
        .expect("info");
    let remote = info
        .access
        .exec
        .iter()
        .find(|entry| entry.name == "remote")
        .expect("the source is listed");
    assert!(!remote.available);
    assert!(
        remote
            .reason
            .as_deref()
            .is_some_and(|reason| reason.contains(&port.to_string())),
        "{remote:?}"
    );
    // A program on it is refused, not hung.
    let mut request = Request::argv(["true"]);
    request.source = Some("remote".to_owned());
    match Exec::start(&world.link, &request)
        .expect("the stream opens")
        .wait(Some(WAIT))
    {
        Err(Error::Remote(body)) => assert_eq!(body.code, ErrorCode::Unavailable),
        other => panic!("expected the host's refusal, got {other:?}"),
    }
}

#[test]
fn a_peer_not_granted_the_source_cannot_run_a_program_on_it() {
    need_shell!();
    let server = FakeSsh::start();
    let world = world(
        &source_toml(&server, ""),
        Grant::allowing([Permission::Info, Permission::Exec]),
    );
    let mut request = Request::argv(["true"]);
    request.source = Some("remote".to_owned());
    // The link refuses the open itself, or the engine answers `denied`.
    let refused = Exec::start(&world.link, &request)
        .and_then(|exec| exec.wait(Some(WAIT)).map(drop))
        .expect_err("the source is not the peer's");
    assert!(
        matches!(&refused, Error::Transport(_))
            || matches!(&refused, Error::Remote(body) if body.code == ErrorCode::Denied),
        "{refused:?}"
    );
    assert!(server.seen.lock().unwrap().commands.is_empty());
}

/// A directory as the machine's shell names it, and so as the files source of a POSIX path does (`/c/...` for a drive).
fn posix(path: &std::path::Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    match text.split_once(":/") {
        Some((drive, rest)) if drive.len() == 1 => {
            format!("/{}/{rest}", drive.to_ascii_lowercase())
        }
        _ => text,
    }
}

fn files_granted(root: &str) -> Grant {
    Grant::allowing([Permission::Info, Permission::FsRead, Permission::FsWrite])
        .with_sources(["remote"])
        .with_fs_roots([root.to_owned()])
}

#[test]
fn a_peer_reads_and_changes_the_machines_files_through_the_ssh_source() {
    let server = FakeSsh::start();
    let machine = tempfile::tempdir().unwrap();
    let root = posix(machine.path());
    let world = world(&source_toml(&server, ""), files_granted(&root));
    let remote = bohio_client::Sourced::new(&world.link, "remote");
    let fs = bohio_client::fs::Fs::connect(&remote).expect("the control stream opens");

    fs.mkdir(&format!("{root}/work"), false).expect("mkdir");
    assert!(machine.path().join("work").is_dir(), "the machine has it");

    // A file goes up with a transfer and comes back the same.
    let here = tempfile::tempdir().unwrap();
    let content: Vec<u8> = (0..300_000_u32).map(|n| (n % 251) as u8).collect();
    std::fs::write(here.path().join("up.bin"), &content).unwrap();
    bohio_client::sync::put(
        &remote,
        &here.path().join("up.bin"),
        &format!("{root}/work/up.bin"),
        &bohio_client::sync::PutOptions::default(),
    )
    .expect("put");
    assert_eq!(
        std::fs::read(machine.path().join("work/up.bin")).unwrap(),
        content
    );
    let stat = fs.stat(&format!("{root}/work/up.bin"), true).expect("stat");
    assert_eq!(stat.size, content.len() as u64);

    let listed = fs.list_all(&format!("{root}/work")).expect("list");
    assert_eq!(
        listed
            .iter()
            .map(|entry| entry.name.as_str())
            .collect::<Vec<_>>(),
        ["up.bin"]
    );

    fs.rename(
        &format!("{root}/work/up.bin"),
        &format!("{root}/work/moved.bin"),
        false,
    )
    .expect("rename");
    bohio_client::sync::get(
        &remote,
        &format!("{root}/work/moved.bin"),
        &here.path().join("down.bin"),
        &bohio_client::sync::GetOptions::default(),
    )
    .expect("get");
    assert_eq!(
        std::fs::read(here.path().join("down.bin")).unwrap(),
        content
    );

    // A read stream and a hash name the source as well.
    let reader = bohio_client::fs::Reader::start(
        &remote,
        &bohio_proto::fs::ReadRequest::whole(format!("{root}/work/moved.bin")),
        Some(WAIT),
    )
    .expect("read");
    assert_eq!(reader.read_to_end(Some(WAIT)).expect("bytes"), content);

    fs.remove(&format!("{root}/work"), true).expect("remove");
    assert!(!machine.path().join("work").exists());
}

#[test]
fn a_peer_is_held_to_its_roots_on_the_machine_and_to_the_sources_it_holds() {
    let server = FakeSsh::start();
    let machine = tempfile::tempdir().unwrap();
    std::fs::create_dir(machine.path().join("inside")).unwrap();
    std::fs::create_dir(machine.path().join("outside")).unwrap();
    let granted_root = posix(&machine.path().join("inside"));
    let world = world(&source_toml(&server, ""), files_granted(&granted_root));
    let remote = bohio_client::Sourced::new(&world.link, "remote");
    let fs = bohio_client::fs::Fs::connect(&remote).unwrap();
    fs.stat(&granted_root, true).expect("inside the root");
    for path in [
        posix(&machine.path().join("outside")),
        format!("{granted_root}/../outside"),
        "/etc/passwd".to_owned(),
    ] {
        match fs.stat(&path, true) {
            Err(Error::Remote(body)) => assert_eq!(body.code, ErrorCode::OutsideRoot, "{path}"),
            other => panic!("{path}: expected outside_root, got {other:?}"),
        }
    }

    // Without the source in its grant the peer is refused, and the machine is not touched.
    let world = self::world(
        &source_toml(&server, ""),
        Grant::allowing([Permission::Info, Permission::FsRead, Permission::FsWrite])
            .with_fs_roots([granted_root.clone()]),
    );
    let remote = bohio_client::Sourced::new(&world.link, "remote");
    let fs = bohio_client::fs::Fs::connect(&remote).unwrap();
    match fs.mkdir(&format!("{granted_root}/made"), false) {
        Err(Error::Remote(body)) => assert_eq!(body.code, ErrorCode::Denied),
        other => panic!("expected a refusal, got {other:?}"),
    }
    assert!(!machine.path().join("inside/made").exists());
}

#[test]
fn info_lists_the_files_source_with_what_it_lacks() {
    let server = FakeSsh::start();
    let machine = tempfile::tempdir().unwrap();
    let world = world(
        &source_toml(&server, ""),
        files_granted(&posix(machine.path())),
    );
    let info = Control::open(&world.link)
        .unwrap()
        .info(Some(WAIT))
        .unwrap();
    let remote = info
        .access
        .fs
        .iter()
        .find(|entry| entry.name == "remote")
        .expect("listed");
    assert!(remote.available, "{remote:?}");
    assert!(remote.lacks.iter().any(|word| word == "confined"));
    assert!(remote.offers.iter().any(|word| word == "posix_paths"));
}

/// A measurement, not a check: a file goes through a node to the `native` source and to an ssh source of a real server on
/// this machine, alternately, and the time of each is printed. It needs `BOHIO_BENCH_SSH` (`PORT,USER,IDENTITY,PIN,SERVER_DIR`)
/// and `BOHIO_BENCH_DIR` (a directory of this machine), and runs with `-- --ignored --nocapture`.
#[test]
#[ignore = "a measurement against a real server; see the test's comment"]
fn a_large_transfer_to_the_ssh_source_against_the_native_source() {
    let (Ok(spec), Ok(dir)) = (
        std::env::var("BOHIO_BENCH_SSH"),
        std::env::var("BOHIO_BENCH_DIR"),
    ) else {
        panic!("BOHIO_BENCH_SSH and BOHIO_BENCH_DIR are not set");
    };
    let parts: Vec<&str> = spec.split(',').collect();
    let [port, user, identity, pin, server_dir] = parts[..] else {
        panic!("BOHIO_BENCH_SSH is PORT,USER,IDENTITY,PIN,SERVER_DIR");
    };
    let bytes: u64 = std::env::var("BOHIO_BENCH_BYTES")
        .ok()
        .and_then(|text| text.parse().ok())
        .unwrap_or(1024 * 1024 * 1024);
    let runs: usize = std::env::var("BOHIO_BENCH_RUNS")
        .ok()
        .and_then(|text| text.parse().ok())
        .unwrap_or(3);
    let native_dir = format!("{dir}/native");
    let ssh_dir = format!("{server_dir}/scratch");
    std::fs::create_dir_all(&native_dir).unwrap();
    let source = format!(
        "[source.remote]\nprovider = \"ssh\"\nhost = \"127.0.0.1\"\nport = {port}\nuser = \"{user}\"\nidentity = {identity:?}\nhost_key = \"{pin}\"\nagent = false\n"
    );
    let granted = || {
        Grant::allowing([Permission::Info, Permission::FsRead, Permission::FsWrite])
            .with_sources(["remote"])
            .with_fs_roots([native_dir.clone(), ssh_dir.clone()])
    };
    let local = format!("{dir}/source.bin");
    {
        use std::io::Write as _;
        let mut file = std::io::BufWriter::new(std::fs::File::create(&local).unwrap());
        let mut block = vec![0_u8; 1024 * 1024];
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        let mut written = 0_u64;
        while written < bytes {
            for chunk in block.chunks_mut(8) {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                let word = state.to_le_bytes();
                chunk.copy_from_slice(&word[..chunk.len()]);
            }
            let take = usize::try_from((bytes - written).min(block.len() as u64)).unwrap();
            file.write_all(&block[..take]).unwrap();
            written += take as u64;
        }
        file.flush().unwrap();
    }
    let mib = |seconds: f64| bytes as f64 / 1_048_576.0 / seconds;
    let median = |mut times: Vec<f64>| {
        times.sort_by(f64::total_cmp);
        (times[times.len() / 2], times[0], times[times.len() - 1])
    };
    for (label, extra) in [
        ("sftp default", ""),
        (
            "sftp tuned (64 in flight, 128 KiB)",
            "sftp_in_flight = 64\nsftp_packet = 131072\n",
        ),
    ] {
        let world = world(&format!("{source}{extra}"), granted());
        let ssh = bohio_client::Sourced::new(&world.link, "remote");
        let mut native_up = Vec::new();
        let mut ssh_up = Vec::new();
        let mut native_down = Vec::new();
        let mut ssh_down = Vec::new();
        for _ in 0..runs {
            for (name, link, target, up, down) in [
                (
                    "native",
                    &world.link as &dyn bohio_client::Open,
                    format!("{native_dir}/x.bin"),
                    &mut native_up,
                    &mut native_down,
                ),
                (
                    "ssh",
                    &ssh as &dyn bohio_client::Open,
                    format!("{ssh_dir}/x.bin"),
                    &mut ssh_up,
                    &mut ssh_down,
                ),
            ] {
                let began = Instant::now();
                bohio_client::sync::put(
                    link,
                    std::path::Path::new(&local),
                    &target,
                    &bohio_client::sync::PutOptions::default(),
                )
                .unwrap_or_else(|error| panic!("{name} put: {error:?}"));
                up.push(began.elapsed().as_secs_f64());
                let back = format!("{dir}/back.bin");
                let began = Instant::now();
                bohio_client::sync::get(
                    link,
                    &target,
                    std::path::Path::new(&back),
                    &bohio_client::sync::GetOptions::default(),
                )
                .unwrap_or_else(|error| panic!("{name} get: {error:?}"));
                down.push(began.elapsed().as_secs_f64());
                assert_eq!(std::fs::metadata(&back).unwrap().len(), bytes);
                let _ = std::fs::remove_file(&back);
                let _ = std::fs::remove_file(&target);
            }
        }
        for (name, what, times) in [
            ("native", "put", native_up),
            ("ssh", "put", ssh_up),
            ("native", "get", native_down),
            ("ssh", "get", ssh_down),
        ] {
            let (mid, low, high) = median(times);
            println!(
                "bench [{label}] {name} {what} {} MiB: median {mid:.2}s ({:.0} MiB/s), best {low:.2}s, worst {high:.2}s over {runs}",
                bytes / 1_048_576,
                mib(mid)
            );
        }
    }
    let _ = std::fs::remove_file(&local);
}

/// A node serving a real machine over SSH from another site: the program starts and a file goes there and back, timed. The
/// host, account and directory are the environment's, so the repository names none: `BOHIO_TEST_LIVE_SSH` is
/// `HOST,USER,REMOTE_DIR` (a directory the account may write, made and removed by the test), and the login is the agent's.
/// `BOHIO_TEST_LIVE_BYTES` (default 4 MiB) sizes the file. The numbers are printed, and are a measurement of one link, not a
/// result.
#[test]
#[ignore = "a measurement against a real machine; see the test's comment"]
fn a_live_machine_serves_programs_and_files_through_the_ssh_source() {
    let Ok(spec) = std::env::var("BOHIO_TEST_LIVE_SSH") else {
        eprintln!("SKIPPED: BOHIO_TEST_LIVE_SSH (HOST,USER,REMOTE_DIR) is not set");
        return;
    };
    let parts: Vec<&str> = spec.split(',').collect();
    let [host, user, dir] = parts[..] else {
        panic!("BOHIO_TEST_LIVE_SSH is HOST,USER,REMOTE_DIR");
    };
    let bytes: usize = std::env::var("BOHIO_TEST_LIVE_BYTES")
        .ok()
        .and_then(|text| text.parse().ok())
        .unwrap_or(4 * 1024 * 1024);
    // Quoted for a TOML string: the environment's text is not trusted to hold no quote or backslash.
    let quoted = |text: &str| text.replace('\\', "\\\\").replace('"', "\\\"");
    let (host, user) = (quoted(host), quoted(user));
    let source = format!(
        "[source.remote]\nprovider = \"ssh\"\nhost = \"{host}\"\nuser = \"{user}\"\nagent = true\nconnect_timeout = \"30s\"\noperation_timeout = \"120s\"\n"
    );
    let grant = Grant::allowing([
        Permission::Info,
        Permission::Exec,
        Permission::FsRead,
        Permission::FsWrite,
    ])
    .with_sources(["remote"])
    .with_fs_roots([dir.to_owned()]);
    let world = world(&source, grant);

    let mut times = Vec::new();
    for _ in 0..5 {
        let mut request = Request::argv(["true"]);
        request.source = Some("remote".to_owned());
        let started = Instant::now();
        let done = Exec::start(&world.link, &request)
            .expect("the stream opens")
            .wait(Some(WAIT))
            .expect("the program ends");
        assert_eq!(done.exit.code, Some(0));
        times.push(started.elapsed());
    }
    times.sort();
    eprintln!(
        "live exec `true`: min {:?}, median {:?}, max {:?}",
        times[0],
        times[times.len() / 2],
        times[times.len() - 1]
    );

    let remote = bohio_client::Sourced::new(&world.link, "remote");
    let fs = bohio_client::fs::Fs::connect(&remote).expect("the control stream opens");
    // A directory of this run's own, made without `parents` so one that exists is an error, and removed however the test ends:
    // nothing already under REMOTE_DIR is touched.
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    let work = format!("{dir}/live-{}-{unique}", std::process::id());
    fs.mkdir(&work, false)
        .expect("mkdir of a directory that must not exist");
    struct Cleanup<F: FnMut()>(F);
    impl<F: FnMut()> Drop for Cleanup<F> {
        fn drop(&mut self) {
            (self.0)();
        }
    }
    let _cleanup = Cleanup(|| {
        let _ = fs.remove(&work, true);
    });
    let here = tempfile::tempdir().unwrap();
    let content: Vec<u8> = (0..bytes).map(|n| (n % 251) as u8).collect();
    std::fs::write(here.path().join("up.bin"), &content).unwrap();
    let started = Instant::now();
    bohio_client::sync::put(
        &remote,
        &here.path().join("up.bin"),
        &format!("{work}/up.bin"),
        &bohio_client::sync::PutOptions::default(),
    )
    .expect("put");
    let up = started.elapsed();
    let started = Instant::now();
    bohio_client::sync::get(
        &remote,
        &format!("{work}/up.bin"),
        &here.path().join("down.bin"),
        &bohio_client::sync::GetOptions::default(),
    )
    .expect("get");
    let down = started.elapsed();
    let same = std::fs::read(here.path().join("down.bin")).unwrap() == content;
    #[allow(clippy::cast_precision_loss, reason = "a printed rate")]
    let rate = |time: Duration| bytes as f64 / (1024.0 * 1024.0) / time.as_secs_f64();
    eprintln!(
        "live files, {bytes} bytes: put {up:?} ({:.2} MiB/s), get {down:?} ({:.2} MiB/s)",
        rate(up),
        rate(down)
    );
    assert!(same, "the file came back different");
}

#[test]
fn a_source_that_forwards_the_nodes_display_serves_only_a_peer_that_holds_the_gui_grants() {
    need_shell!();
    let server = FakeSsh::start();
    let toml = source_toml(&server, "x11_forward = true\nx11_trusted = true\n");
    let refusal = |grant: Grant| {
        let world = world(&toml, grant);
        let mut request = Request::argv(["true"]);
        request.source = Some("remote".to_owned());
        let result = Exec::start(&world.link, &request).and_then(|exec| exec.wait(Some(WAIT)));
        let shell = Shell::start(
            &world.link,
            &ShellRequest::console(Some("remote")),
            Some(WAIT),
        );
        (result.err(), shell.err())
    };
    let mentions_display = |error: &Option<Error>| {
        matches!(error, Some(Error::Remote(body))
            if body.code == ErrorCode::Denied && body.message.contains("node's own display"))
    };
    // Exec alone, or exec with only some of the GUI grants, is refused with the reason.
    let (exec, shell) = refusal(granted());
    assert!(mentions_display(&exec), "{exec:?}");
    assert!(mentions_display(&shell), "{shell:?}");
    let (exec, _) = refusal(with_gui(&[Permission::GuiView, Permission::GuiInput]));
    assert!(mentions_display(&exec), "{exec:?}");
    // With all three the display is the peer's to have: this check lets it through.
    let (exec, shell) = refusal(with_gui(&[
        Permission::GuiView,
        Permission::GuiInput,
        Permission::GuiClipboard,
    ]));
    assert!(!mentions_display(&exec), "{exec:?}");
    assert!(!mentions_display(&shell), "{shell:?}");
}

/// The grant that runs programs and consoles on the `remote` source, with `gui` besides.
fn with_gui(gui: &[Permission]) -> Grant {
    Grant::allowing(
        [Permission::Info, Permission::Exec, Permission::Shell]
            .into_iter()
            .chain(gui.iter().copied()),
    )
    .with_sources(["remote"])
}

#[test]
fn a_write_the_machine_refuses_in_the_last_window_is_not_reported_as_done() {
    let server = FakeSsh::start_with(support::Options {
        fail_writes_from: Some(100_000),
        ..support::Options::default()
    });
    let machine = tempfile::tempdir().unwrap();
    let root = posix(machine.path());
    let mut config = NodeConfig::default();
    config.filesystem.sync_writes = false;
    let world = world_with(&source_toml(&server, ""), files_granted(&root), config);
    let remote = bohio_client::Sourced::new(&world.link, "remote");
    let target = machine.path().join("kept.bin");
    std::fs::write(&target, b"the old file").unwrap();

    let content = vec![9_u8; 200_000];
    let request = bohio_proto::fs::WriteRequest::replace(format!("{root}/kept.bin"));
    let outcome = bohio_client::fs::Writer::start(
        &bohio_client::Sourced::new(&world.link, "remote"),
        &request,
        Some(WAIT),
    )
    .and_then(|writer| {
        writer.write(&content)?;
        writer.finish(Some(WAIT)).map(|_| ())
    });
    drop(remote);
    assert!(outcome.is_err(), "the write was reported done");
    assert_eq!(std::fs::read(&target).unwrap(), b"the old file");
}

/// The source of a machine that takes a password, and a node that knows neither it nor the machine.
fn unknown_toml(server: &FakeSsh) -> String {
    let file = |name: &str| server.dir.path().join(name).to_string_lossy().into_owned();
    format!(
        "[source.remote]\nprovider = \"ssh\"\nhost = \"127.0.0.1\"\nport = {}\nuser = \"{}\"\nidentity = {:?}\nknown_hosts = {:?}\nagent = false\nreconnect_after = \"0s\"\n",
        server.port,
        support::USER,
        file("no_key"),
        file("no_known_hosts"),
    )
}

fn by_password() -> FakeSsh {
    FakeSsh::start_with(support::Options {
        password: true,
        keys: false,
        ..support::Options::default()
    })
}

/// Somebody who trusts the machine and gives its password.
fn knows(who: &str) -> (Object<dyn Asker>, Arc<Questions>) {
    FakeAsker::answering(who, |question| match question.kind.as_str() {
        "identity" => FakeAnswer::Trusts,
        _ => FakeAnswer::Fills(vec![("password", support::PASSWORD.to_owned())]),
    })
}

fn open_asking(world: &World, asker: &Object<dyn Asker>) -> Result<Shell, Error> {
    Shell::start_asking(
        &world.link,
        &ShellRequest::console(Some("remote")),
        &**asker,
        Some(WAIT),
    )
}

fn refusal(result: Result<Shell, Error>) -> bohio_proto::ErrorBody {
    match result {
        Err(Error::Remote(body)) => body,
        other => panic!("expected the host's refusal, got {other:?}"),
    }
}

fn eventually(what: &str, mut holds: impl FnMut() -> bool) {
    let until = Instant::now() + WAIT;
    while !holds() {
        assert!(Instant::now() < until, "never: {what}");
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_peer_answers_what_the_machine_wants_and_has_a_terminal_of_its_own() {
    need_shell!();
    let server = by_password();
    let world = world(
        &unknown_toml(&server),
        Grant::allowing([Permission::Info, Permission::Shell, Permission::Session])
            .with_sources(["remote"]),
    );
    let (me, seen) = knows("me");
    let shell = open_asking(&world, &me).expect("the terminal opens");
    assert_eq!(seen.kinds(), ["identity", "password"]);
    let asked = seen.asked();
    assert_eq!(
        asked[0].identity.as_ref().unwrap().fingerprint,
        server.pin()
    );
    assert_eq!(asked[1].account.as_deref(), Some(support::USER));
    shell.write(b"echo from-$((6*7))\n").expect("typing");
    shell
        .read_until(b"from-42", Some(WAIT))
        .expect("the machine answers");

    // It is not the console the node's peers share, and nobody who does not answer gets one on these answers.
    let sessions = Control::open(&world.link)
        .expect("control")
        .sessions(Some(WAIT))
        .expect("sessions");
    assert!(sessions.is_empty(), "{sessions:?}");
    let console = ShellRequest::console(Some("remote"));
    refusal(Shell::start(&world.link, &console, Some(WAIT)));

    // The same one is not asked again while it is open; another of the same peer is.
    let (again, seen) = knows("me");
    let second = open_asking(&world, &again).expect("the terminal opens");
    assert!(seen.asked().is_empty());
    let (other, seen) = knows("other");
    let third = open_asking(&world, &other).expect("the terminal opens");
    assert_eq!(seen.kinds(), ["identity", "password"]);

    // It is the peer's own, so asking to end it ends it.
    shell.kill().expect("the frame is sent");
    let (_, exit) = shell.wait(Some(WAIT)).expect("it ends");
    assert!(exit.killed);
    drop((second, third));
}

#[test]
fn each_way_a_peers_answer_can_fail_ends_the_opening() {
    let server = by_password();
    let mut config = NodeConfig::default();
    config.shell.ask_timeout = Span(Duration::from_millis(600));
    let world = world_with(&unknown_toml(&server), granted(), config);
    for (answer, words) in [
        (FakeAnswer::Ends("declined"), "neither"),
        (FakeAnswer::Ends("cancelled"), "given up"),
        (FakeAnswer::Ends("nobody"), "neither"),
        (FakeAnswer::Ends("timed_out"), "in time"),
        (FakeAnswer::Stands, "in time"),
    ] {
        let given = answer.clone();
        let (asker, seen) = FakeAsker::answering("me", move |_| given.clone());
        let body = refusal(open_asking(&world, &asker));
        assert!(body.message.contains(words), "{answer:?}: {body:?}");
        assert_eq!(seen.asked().len(), 1);
        let stood = u32::from(matches!(answer, FakeAnswer::Stands));
        assert_eq!(seen.withdrawn(), stood, "{answer:?}");
    }
    // Nobody at all: the source is opened as by a peer that never heard of questions.
    let nobody = Asker::into_object(bohio_api::ask::Nobody);
    refusal(open_asking(&world, &nobody));
}

#[test]
fn a_question_that_stands_holds_no_slot_and_ends_with_the_stream() {
    need_shell!();
    let server = by_password();
    let mut config = NodeConfig::default();
    config.shell.max_sessions = 1;
    config.shell.max_sessions_per_peer = 1;
    let world = world_with(
        &unknown_toml(&server),
        granted().with_sources(["native", "remote"]),
        config,
    );
    let mut request = ShellRequest::console(Some("remote"));
    request.asks = Some(bohio_proto::shell::Asks {
        answered_by: "person".to_owned(),
        who: None,
    });
    // A slot is free again once what held it has ended on the host, a moment after this side let go of it.
    let until = Instant::now() + WAIT;
    let ask = || loop {
        let channel = bohio_client::Open::open(
            &world.link,
            bohio_proto::protocol::SHELL,
            &request.to_metadata().unwrap(),
        )
        .expect("the stream opens");
        let frame = channel.receive(Some(WAIT)).unwrap().unwrap();
        let first = Output::decode(&frame).unwrap();
        match first {
            Output::Question(question) => break (channel, question.id),
            Output::Error(body) if body.code == ErrorCode::Busy && Instant::now() < until => {
                thread::sleep(Duration::from_millis(20));
            }
            other => panic!("expected a question, got {other:?}"),
        }
    };
    let (channel, _) = ask();
    eventually("the only slot is free", || {
        Shell::start(&world.link, &ShellRequest::argv(["sh"]), Some(WAIT)).is_ok()
    });

    // Asking to end it while it stands ends the opening.
    channel.send(&Input::Kill.encode().unwrap()).unwrap();
    let last = loop {
        let frame = channel.receive(Some(WAIT)).unwrap().unwrap();
        match Output::decode(&frame).unwrap() {
            Output::Withdrawn(_) => {}
            other => break other,
        }
    };
    assert!(matches!(last, Output::Error(_)), "{last:?}");

    // So does a stream that closes: the machine's connection goes with it.
    let ended = || server.seen.lock().unwrap().ended;
    let (channel, _) = ask();
    let before = ended();
    channel.close();
    eventually("the machine's connection ends", || ended() > before);
}

#[test]
fn an_answer_to_another_question_is_dropped() {
    let server = by_password();
    let world = world(&unknown_toml(&server), granted());
    let mut request = ShellRequest::console(Some("remote"));
    request.asks = Some(bohio_proto::shell::Asks {
        answered_by: "program".to_owned(),
        who: Some("me".to_owned()),
    });
    let channel = bohio_client::Open::open(
        &world.link,
        bohio_proto::protocol::SHELL,
        &request.to_metadata().unwrap(),
    )
    .expect("the stream opens");
    let mut asked = Vec::new();
    let answered = |id: u64, outcome: &str| {
        let answer = Input::Answer(Answer {
            id,
            outcome: outcome.to_owned(),
            values: None,
        });
        channel.send(&answer.encode().unwrap()).unwrap();
    };
    let last = loop {
        let frame = channel.receive(Some(WAIT)).unwrap().unwrap();
        match Output::decode(&frame).unwrap() {
            Output::Question(question) => {
                asked.push(question.id);
                // Answered without the fingerprint, it trusts nobody.
                answered(question.id + 7, "declined");
                answered(question.id, "answered");
                answered(question.id, "cancelled");
            }
            Output::Withdrawn(_) => {}
            other => break other,
        }
    };
    let Output::Error(body) = last else {
        panic!("expected the refusal, got {last:?}");
    };
    assert_eq!(asked, [1]);
    assert!(body.message.contains(&server.pin()), "{body:?}");
}

#[test]
fn a_source_that_asks_nothing_opens_for_one_who_answers() {
    need_shell!();
    let server = FakeSsh::start();
    let world = world(
        &source_toml(&server, ""),
        granted().with_sources(["native", "remote"]),
    );
    let (me, seen) = knows("me");
    let request = ShellRequest::argv(["sh", "-c", "echo native-$((6*7))"]);
    let shell = Shell::start_asking(&world.link, &request, &*me, Some(WAIT)).expect("it opens");
    let (output, _) = shell.wait(Some(WAIT)).expect("it ends");
    assert!(String::from_utf8_lossy(&output).contains("native-42"));
    assert!(seen.asked().is_empty());
}
