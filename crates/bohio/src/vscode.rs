//! `bohio-vscode/1`: the VS Code server of this host, installed, started and reached through streams of a link.
//!
//! A peer that holds `vscode` may make the host download (or be sent) a VS Code server build and run it as the account the
//! node runs as, so the permission is as wide as `exec` without a program list: nothing narrower is claimed. [`serve`] decides
//! one stream by the open's [`Request`]:
//!
//! - `prepare`: the server of one commit is installed, or found installed. The host downloads it itself unless the request
//!   says it is offline or the download fails; it then answers `upload`, the client sends the archive and finishes the
//!   stream, and the SHA-256 the request stated is checked before anything is unpacked.
//! - `start`: the server is started on a loopback port with a connection token made here and kept in a file only its user
//!   reads, or the one this node already runs for that commit is found. The answer carries the port and the token.
//! - `connect`: the stream becomes a byte pipe to that server's port, one stream for each connection the editor makes.
//!
//! The server is Microsoft's (or VSCodium's), fetched from its owner and never bundled: the person accepts its license terms,
//! which a start states with `accept_license`. A server is a process of this node, started in a tree that ends with the node
//! and ended when the editor has gone (the server's own `--enable-remote-auto-shutdown`). The host needs `curl` and `tar`
//! (`[vscode] curl`, `tar`).

#![forbid(unsafe_code)]

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Read, Write as _};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use bohio_proto::hash::Algorithm;
use bohio_proto::vscode::{Answer, Op, Reply, Request, State};
use bohio_proto::{ErrorBody, ErrorCode};
use bohio_transfer::hash::Hasher;
use cabuya::forward::Options as PumpOptions;
use cabuya::mux::{CloseReason, LinkStream};
use coqui_peer::PeerId;
use serde::Deserialize;

use crate::config::VscodeConfig;
use crate::knobs::HostDeath;
use crate::link::{NodeEvent, NodeEvents};
use crate::platform::{self, Control, Spec};
use crate::policy::{Grant, Permission};

/// The server's own log, in its folder.
const FILE_LOG: &str = "bohio-server.log";
/// The connection token, in the server's folder, readable by its user only.
const FILE_TOKEN: &str = "bohio-token";

/// The servers this node started, until it stops: a server's process tree ends when its entry is dropped.
#[derive(Default)]
pub struct Servers {
    /// One install or start at a time: two streams asking for the same commit must not unpack into one folder.
    working: Mutex<()>,
    running: Mutex<Vec<Running>>,
}

impl core::fmt::Debug for Servers {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Servers").finish_non_exhaustive()
    }
}

struct Running {
    dir: PathBuf,
    control: Arc<Control>,
    port: u16,
    token: String,
}

impl Running {
    fn alive(&self) -> bool {
        matches!(self.control.try_wait(), Ok(None))
    }
}

impl Servers {
    /// No server running.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn find(&self, dir: &Path) -> Option<(u16, String)> {
        let mut running = self.running.lock().unwrap_or_else(PoisonError::into_inner);
        running.retain(Running::alive);
        running
            .iter()
            .find(|server| server.dir == dir)
            .map(|server| (server.port, server.token.clone()))
    }

    fn count(&self) -> usize {
        let mut running = self.running.lock().unwrap_or_else(PoisonError::into_inner);
        running.retain(Running::alive);
        running.len()
    }

    fn add(&self, server: Running) {
        let mut running = self.running.lock().unwrap_or_else(PoisonError::into_inner);
        running.retain(|other| other.dir != server.dir && other.alive());
        running.push(server);
    }
}

/// What [`serve`] needs besides the stream.
#[derive(Clone, Copy)]
pub struct Context<'a> {
    /// What this peer may do.
    pub grant: &'a Grant,
    /// The `[vscode]` settings.
    pub config: &'a VscodeConfig,
    /// The bounds and intervals of the byte pipe to the server (`[forward]`'s).
    pub pump: &'a PumpOptions,
    /// The servers this node runs.
    pub servers: &'a Servers,
    /// The node's own `PATH`, where `curl` and `tar` are looked for.
    pub path: &'a OsStr,
    /// The peer.
    pub peer: PeerId,
    /// Where the owner hears what happened.
    pub events: &'a dyn NodeEvents,
}

fn body(code: ErrorCode, message: impl Into<String>) -> ErrorBody {
    ErrorBody::new(code, message)
}

fn send(stream: &dyn LinkStream, answer: &Answer) {
    if let Ok(bytes) = answer.encode() {
        let _ = stream.send(&bytes);
    }
}

fn io_body(doing: &str, error: &io::Error) -> ErrorBody {
    body(ErrorCode::Io, format!("{doing}: {error}"))
}

/// Serves one `bohio-vscode/1` stream whose open carried `metadata`.
///
/// Order of checks: the request is read and its words are plain (the stream is refused with the reason otherwise), `[vscode]
/// enabled` (`unsupported`), the grant holds `vscode` (`denied`), the operation. A failed `prepare` or `start` gets one error
/// frame; a `connect` that cannot reach the server ends the stream refused, with the reason. `serve` does not close the stream.
pub fn serve(stream: &dyn LinkStream, metadata: &[u8], context: &Context<'_>) {
    let request = match Request::from_metadata(metadata) {
        Ok(request) => request,
        Err(_) => {
            return stream.close_with(CloseReason::Refused, "that is not a bohio-vscode/1 request");
        }
    };
    if let Err(why) = request.validate() {
        return stream.close_with(CloseReason::Refused, why);
    }
    let checked = || -> Result<PathBuf, ErrorBody> {
        if !context.config.enabled {
            return Err(body(
                ErrorCode::Unsupported,
                "this host does not serve the VS Code server",
            ));
        }
        if !context.grant.allows(Permission::Vscode) {
            return Err(body(
                ErrorCode::Denied,
                "this peer may not use the VS Code server",
            ));
        }
        let root = context.config.root.as_ref().ok_or_else(|| {
            body(
                ErrorCode::Unsupported,
                "this host has no [vscode] root to install servers under",
            )
        })?;
        Ok(dir_of(root, &request))
    };
    let dir = match checked() {
        Ok(dir) => dir,
        Err(error) => {
            report(context, &request, &format!("{:?}", error.code));
            if request.op == Op::Connect {
                return stream.close_with(CloseReason::Refused, &error.message);
            }
            return send(stream, &Answer::Error(error));
        }
    };
    let outcome = match request.op {
        Op::Prepare => prepare(stream, &request, &dir, context),
        Op::Start => start(&request, &dir, context),
        Op::Connect => return connect(stream, &request, &dir, context),
        _ => Err(body(ErrorCode::Unsupported, "that operation is not known")),
    };
    match outcome {
        Ok(reply) => {
            report(
                context,
                &request,
                match reply.state {
                    State::Present => "present",
                    State::Installed => "installed",
                    _ => "started",
                },
            );
            send(stream, &Answer::Reply(reply));
        }
        Err(error) => {
            report(context, &request, &format!("{:?}", error.code));
            send(stream, &Answer::Error(error));
        }
    }
}

fn report(context: &Context<'_>, request: &Request, outcome: &str) {
    let op = match request.op {
        Op::Prepare => "prepare",
        Op::Start => "start",
        _ => "connect",
    };
    context.events.event(&NodeEvent::Vscode {
        peer: context.peer,
        op: op.to_owned(),
        commit: request.commit.clone(),
        outcome: outcome.to_owned(),
    });
}

fn dir_of(root: &Path, request: &Request) -> PathBuf {
    root.join(format!(
        "{}-{}-{}-{}",
        request.flavour, request.quality, request.platform, request.arch
    ))
    .join(&request.commit)
}

/// Whether `dir` holds a complete server: it is renamed into place only after it was unpacked and checked.
fn installed(dir: &Path) -> bool {
    dir.join("product.json").is_file()
}

fn prepare(
    stream: &dyn LinkStream,
    request: &Request,
    dir: &Path,
    context: &Context<'_>,
) -> Result<Reply, ErrorBody> {
    let _working = context
        .servers
        .working
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if installed(dir) {
        return Ok(Reply::of(State::Present));
    }
    let mut why = None;
    if !request.offline {
        match download(request, dir, context) {
            Ok(()) => return Ok(Reply::of(State::Installed)),
            Err(error) => why = Some(error),
        }
    }
    let Some(wanted) = &request.sha256 else {
        return Err(body(
            ErrorCode::BadRequest,
            format!(
                "{}the archive cannot be uploaded without its SHA-256",
                why.map(|error| format!("{error}; ")).unwrap_or_default()
            ),
        ));
    };
    send(
        stream,
        &Answer::Reply(Reply {
            why,
            ..Reply::of(State::Upload)
        }),
    );
    receive_archive(stream, request, dir, wanted, context)?;
    Ok(Reply::of(State::Installed))
}

/// The archive's place while it is fetched or sent, in a folder of its own beside the servers.
fn incoming(request: &Request, context: &Context<'_>) -> Result<PathBuf, ErrorBody> {
    let root = context.config.root.as_ref().ok_or_else(|| {
        body(
            ErrorCode::Unsupported,
            "this host has no [vscode] root to install servers under",
        )
    })?;
    let folder = root.join(".incoming");
    fs::create_dir_all(&folder).map_err(|error| io_body("the folder could not be made", &error))?;
    let name = token().map_err(|error| io_body("no random value", &error))?;
    Ok(folder.join(format!("{}-{name}.archive", request.commit)))
}

fn download(request: &Request, dir: &Path, context: &Context<'_>) -> Result<(), String> {
    let url = match (&request.url, request.flavour.as_str()) {
        (Some(url), _) => url.clone(),
        (None, "vscode") => format!(
            "https://update.code.visualstudio.com/commit:{}/server-{}-{}/{}",
            request.commit, request.platform, request.arch, request.quality
        ),
        (None, flavour) => return Err(format!("no download address is known for {flavour}")),
    };
    let archive = incoming(request, context).map_err(|error| error.message)?;
    let outcome = (|| {
        let config = context.config;
        let mut args: Vec<OsString> = [
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--connect-timeout",
        ]
        .map(OsString::from)
        .into();
        args.push(config.connect_timeout.0.as_secs().max(1).to_string().into());
        args.extend(
            ["--retry"]
                .map(OsString::from)
                .into_iter()
                .chain([config.download_retries.to_string().into()])
                .chain(["--proto", "=http,https", "--output"].map(OsString::from)),
        );
        args.push(archive.clone().into_os_string());
        args.push(url.into());
        let found = tool(&config.curl, context.path);
        let ran =
            run(&found, args, None).map_err(|error| format!("curl could not run: {error}"))?;
        if !ran.success {
            return Err(format!("the download failed: {}", ran.errors.trim()));
        }
        if let Some(wanted) = &request.sha256 {
            let got = sha256_of(&archive).map_err(|error| error.to_string())?;
            if !got.eq_ignore_ascii_case(wanted) {
                return Err(format!(
                    "the download's SHA-256 is {got}, not the {wanted} that was stated"
                ));
            }
        }
        unpack(&archive, dir, context)
    })();
    let _ = fs::remove_file(&archive);
    outcome
}

fn receive_archive(
    stream: &dyn LinkStream,
    request: &Request,
    dir: &Path,
    wanted: &str,
    context: &Context<'_>,
) -> Result<(), ErrorBody> {
    let archive = incoming(request, context)?;
    let outcome = (|| {
        let failed = |why: String| body(ErrorCode::Io, why);
        let mut file = fs::File::create(&archive).map_err(|error| failed(error.to_string()))?;
        let mut hash = Hasher::new(&[Algorithm::Sha256])
            .map_err(|_| body(ErrorCode::Internal, "SHA-256 is not available"))?;
        loop {
            match stream.receive(None) {
                Ok(Some(chunk)) => {
                    hash.update(&chunk);
                    file.write_all(&chunk)
                        .map_err(|error| failed(error.to_string()))?;
                }
                Ok(None) if stream.finished_by_peer() => break,
                Ok(None) | Err(_) => {
                    return Err(failed("the upload ended before it was finished".to_owned()));
                }
            }
        }
        file.flush().map_err(|error| failed(error.to_string()))?;
        drop(file);
        let got = hash.finish().remove(&Algorithm::Sha256).unwrap_or_default();
        if !got.eq_ignore_ascii_case(wanted) {
            return Err(body(
                ErrorCode::BadRequest,
                format!("the upload's SHA-256 is {got}, not the {wanted} that was stated"),
            ));
        }
        unpack(&archive, dir, context).map_err(failed)
    })();
    let _ = fs::remove_file(&archive);
    outcome
}

/// Unpacks `archive` beside `dir` and renames it into place, so a folder that exists is a complete one. The archive's top folder
/// is dropped; a member that is absolute or climbs out is refused before anything is written.
fn unpack(archive: &Path, dir: &Path, context: &Context<'_>) -> Result<(), String> {
    let tar = tool(&context.config.tar, context.path);
    // `tar` runs in the root with paths below it: a drive letter in an argument is read by GNU tar as a host name.
    let root = context
        .config
        .root
        .as_deref()
        .ok_or_else(|| "this host has no [vscode] root".to_owned())?;
    // A `.tar.gz` is read with `z`; a `.zip` (the Windows servers) has none, and `bsdtar` reads it.
    let (list, extract) = if is_zip(archive) {
        ("-tf", "-xf")
    } else {
        ("-tzf", "-xzf")
    };
    let listed = run(&tar, vec![list.into(), below(root, archive)], Some(root))
        .map_err(|error| format!("tar could not run: {error}"))?;
    if !listed.success {
        return Err(format!(
            "the archive cannot be read: {}",
            listed.errors.trim()
        ));
    }
    if listed.output.lines().any(escapes) {
        return Err("the archive names a path outside its folder".to_owned());
    }
    let parent = dir
        .parent()
        .ok_or_else(|| "the install folder has no parent".to_owned())?;
    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let partial = parent.join(format!(
        ".partial-{}",
        token().map_err(|error| error.to_string())?
    ));
    fs::create_dir_all(&partial).map_err(|error| error.to_string())?;
    let outcome = (|| {
        let unpacked = run(
            &tar,
            vec![
                extract.into(),
                below(root, archive),
                "-C".into(),
                below(root, &partial),
                "--strip-components=1".into(),
                "--no-same-owner".into(),
            ],
            Some(root),
        )
        .map_err(|error| format!("tar could not run: {error}"))?;
        if !unpacked.success {
            return Err(format!(
                "the archive could not be unpacked: {}",
                unpacked.errors.trim()
            ));
        }
        if !installed(&partial) {
            return Err("the archive is not a VS Code server: it has no product.json".to_owned());
        }
        fs::rename(&partial, dir).map_err(|error| error.to_string())
    })();
    if outcome.is_err() {
        let _ = fs::remove_dir_all(&partial);
    }
    outcome
}

fn start(request: &Request, dir: &Path, context: &Context<'_>) -> Result<Reply, ErrorBody> {
    if !request.accept_license {
        return Err(body(
            ErrorCode::Denied,
            "the server's license terms were not accepted (https://aka.ms/vscode-server-license)",
        ));
    }
    let _working = context
        .servers
        .working
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if !installed(dir) {
        return Err(body(
            ErrorCode::NotFound,
            "the server is not installed: prepare it first",
        ));
    }
    if let Some((port, token)) = context.servers.find(dir)
        && answers(port, &request.commit)
    {
        return Ok(Reply {
            port: Some(port),
            token: Some(token),
            ..Reply::of(State::Started)
        });
    }
    if context.servers.count() >= context.config.max_servers {
        return Err(body(
            ErrorCode::Busy,
            "the host is running as many VS Code servers as it allows",
        ));
    }
    let token = token_file(dir).map_err(|error| io_body("the token could not be kept", &error))?;
    let (control, port) = launch(dir, context).map_err(|why| body(ErrorCode::Io, why))?;
    context.servers.add(Running {
        dir: dir.to_owned(),
        control,
        port,
        token: token.clone(),
    });
    Ok(Reply {
        port: Some(port),
        token: Some(token),
        ..Reply::of(State::Started)
    })
}

/// What a server has said so far: the text up to the line that names its port, then only the port.
struct Said {
    text: String,
    port: Option<u16>,
}

/// Copies a pipe of the server to its log and, until the port is known, to what the host reads from it.
fn drain(mut pipe: impl Read + Send + 'static, log: Arc<Mutex<fs::File>>, said: Arc<Mutex<Said>>) {
    thread::spawn(move || {
        let mut buffer = [0_u8; 4096];
        while let Ok(read) = pipe.read(&mut buffer) {
            if read == 0 {
                break;
            }
            let _ = log
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .write_all(&buffer[..read]);
            let mut said = said.lock().unwrap_or_else(PoisonError::into_inner);
            if said.port.is_none() {
                said.text
                    .push_str(&String::from_utf8_lossy(&buffer[..read]));
                said.port = listening_port(&said.text);
            }
        }
    });
}

/// Starts the server in a tree of its own, and waits for the line in its output that names the port.
fn launch(dir: &Path, context: &Context<'_>) -> Result<(Arc<Control>, u16), String> {
    let name = server_program(dir)?;
    let program = dir.join("bin").join(name);
    let args: Vec<OsString> = [
        "--start-server",
        "--host",
        "127.0.0.1",
        "--port",
        "0",
        "--connection-token-file",
    ]
    .map(OsString::from)
    .into_iter()
    .chain([dir.join(FILE_TOKEN).into_os_string()])
    .chain(
        [
            "--accept-server-license-terms",
            "--enable-remote-auto-shutdown",
            "--telemetry-level",
            "off",
        ]
        .map(OsString::from),
    )
    .collect();
    let spawned = platform::spawn(server_spec(program, args, dir))
        .map_err(|error| format!("the server could not start: {error}"))?;
    let platform::Spawned {
        control,
        stdout,
        stderr,
        ..
    } = spawned;
    let log_path = dir.join(FILE_LOG);
    let log = Arc::new(Mutex::new(
        fs::File::create(&log_path).map_err(|error| error.to_string())?,
    ));
    let said = Arc::new(Mutex::new(Said {
        text: String::new(),
        port: None,
    }));
    drain(stdout, Arc::clone(&log), Arc::clone(&said));
    drain(stderr, log, Arc::clone(&said));
    let wait = context.config.start_wait.0;
    let until = Instant::now() + wait;
    let tail = || {
        let said = said.lock().unwrap_or_else(PoisonError::into_inner);
        let lines: Vec<&str> = said
            .text
            .lines()
            .filter(|line| !line.trim().is_empty())
            .collect();
        lines[lines.len().saturating_sub(8)..].join(" | ")
    };
    loop {
        if let Some(port) = said.lock().unwrap_or_else(PoisonError::into_inner).port {
            return Ok((control, port));
        }
        if let Ok(Some(status)) = control.try_wait() {
            // Whatever it wrote before it ended is read before it is told.
            thread::sleep(Duration::from_millis(100));
            return Err(format!(
                "the server ended ({}) before it listened: {}",
                status
                    .code
                    .map_or_else(|| "a signal".to_owned(), |code| format!("exit {code}")),
                tail()
            ));
        }
        if Instant::now() >= until {
            let _ = control.kill();
            return Err(format!(
                "the server did not say its port within {wait:?}: {}",
                tail()
            ));
        }
        thread::sleep(Duration::from_millis(50));
    }
}

/// The process to start: a Windows batch file is run by `cmd`, which reads its arguments.
fn server_spec(program: PathBuf, args: Vec<OsString>, dir: &Path) -> Spec {
    let base = |program: OsString, args: Vec<OsString>, raw_args: Option<OsString>| Spec {
        program,
        args,
        raw_args,
        cwd: Some(dir.to_owned()),
        env: bohio_proto::exec::Env::default(),
        stdin: false,
        on_host_death: HostDeath::Kill,
        reset_signals: true,
        cgroup: false,
    };
    if cfg!(windows) && platform::is_batch(&program) {
        // The script reads its first argument with `%1` and compares it as text, so an argument is quoted only when `cmd` would
        // otherwise read it as something else.
        let mut line = OsString::from(" \"\"");
        line.push(&program);
        line.push("\"");
        for arg in &args {
            line.push(" ");
            if arg
                .to_string_lossy()
                .contains([' ', '\t', '&', '(', ')', '^', '%', '!', '<', '>', '|'])
            {
                line.push("\"");
                line.push(arg);
                line.push("\"");
            } else {
                line.push(arg);
            }
        }
        line.push("\"");
        return base(
            "cmd".into(),
            vec!["/D".into(), "/S".into(), "/C".into()],
            Some(line),
        );
    }
    base(program.into_os_string(), args, None)
}

fn connect(stream: &dyn LinkStream, request: &Request, dir: &Path, context: &Context<'_>) {
    let Some((port, _)) = context.servers.find(dir) else {
        report(context, request, "refused");
        return stream.close_with(CloseReason::Refused, "the server is not started");
    };
    match TcpStream::connect_timeout(&loopback(port), Duration::from_secs(5)) {
        Ok(connection) => {
            report(context, request, "connected");
            cabuya::forward::pump_with(stream, &connection, context.pump);
        }
        Err(_) => {
            report(context, request, "refused");
            stream.close_with(CloseReason::Refused, "the server is not running");
        }
    }
}

fn loopback(port: u16) -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, port))
}

/// Whether an archive member's name is absolute or climbs out of the folder it is unpacked into.
fn escapes(name: &str) -> bool {
    name.starts_with('/')
        || name.starts_with('\\')
        || name.split(['/', '\\']).any(|part| part == "..")
        || name.as_bytes().get(1) == Some(&b':')
}

/// The port in the server's `Extension host agent listening on PORT` line.
fn listening_port(log: &str) -> Option<u16> {
    log.lines().find_map(|line| {
        let (_, rest) = line.split_once("listening on ")?;
        rest.trim().parse().ok()
    })
}

/// The program under `bin/` that starts the server: `serverApplicationName` of its `product.json`.
fn server_program(dir: &Path) -> Result<String, String> {
    #[derive(Deserialize)]
    struct Product {
        #[serde(rename = "serverApplicationName")]
        name: String,
    }
    let product: Product = serde_json::from_slice(
        &fs::read(dir.join("product.json")).map_err(|error| error.to_string())?,
    )
    .map_err(|_| "the server's product.json names no serverApplicationName".to_owned())?;
    if product.name.is_empty()
        || !product
            .name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        return Err("the server's program name is not a plain name".to_owned());
    }
    Ok(if cfg!(windows) {
        format!("{}.cmd", product.name)
    } else {
        product.name
    })
}

/// Whether something on `port` is this commit's server: its `/version` answers the commit.
fn answers(port: u16, commit: &str) -> bool {
    let Ok(mut connection) = TcpStream::connect_timeout(&loopback(port), Duration::from_secs(2))
    else {
        return false;
    };
    let _ = connection.set_read_timeout(Some(Duration::from_secs(3)));
    // HTTP/1.0, so the answer is not chunked and the connection ends with it.
    let sent = connection.write_all(b"GET /version HTTP/1.0\r\nHost: localhost\r\n\r\n");
    let mut text = Vec::new();
    let _ = connection.take(4096).read_to_end(&mut text);
    sent.is_ok() && String::from_utf8_lossy(&text).contains(commit)
}

fn token() -> io::Result<String> {
    let mut bytes = [0_u8; 24];
    getrandom::fill(&mut bytes).map_err(|error| io::Error::other(error.to_string()))?;
    Ok(hex(&bytes))
}

/// Makes the connection token file, readable by its user only, and returns the token.
fn token_file(dir: &Path) -> io::Result<String> {
    let token = token()?;
    let path = dir.join(FILE_TOKEN);
    let _ = fs::remove_file(&path);
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options.open(&path)?.write_all(token.as_bytes())?;
    Ok(token)
}

fn hex(bytes: &[u8]) -> String {
    use core::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

fn sha256_of(path: &Path) -> io::Result<String> {
    let mut hash = Hasher::new(&[Algorithm::Sha256])
        .map_err(|_| io::Error::other("SHA-256 is not available"))?;
    let mut file = fs::File::open(path)?;
    let mut buffer = vec![0_u8; 256 * 1024];
    loop {
        match file.read(&mut buffer)? {
            0 => break,
            read => hash.update(&buffer[..read]),
        }
    }
    Ok(hash.finish().remove(&Algorithm::Sha256).unwrap_or_default())
}

/// `name` as the node's own `PATH` finds it, else as written (a path, or what the system finds).
fn tool(name: &str, path: &OsStr) -> PathBuf {
    platform::find_program(name, path).unwrap_or_else(|| PathBuf::from(name))
}

/// Whether `archive` starts as a zip does (`PK`) and not as gzip.
fn is_zip(archive: &Path) -> bool {
    let mut magic = [0_u8; 2];
    fs::File::open(archive)
        .and_then(|mut file| file.read_exact(&mut magic))
        .is_ok_and(|()| &magic == b"PK")
}

/// `path` as a path below `root` with `/` between its parts, which every `tar` reads; `path` itself when it is not below `root`.
fn below(root: &Path, path: &Path) -> OsString {
    match path.strip_prefix(root) {
        Ok(rest) => rest
            .components()
            .map(|part| part.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/")
            .into(),
        Err(_) => path.as_os_str().to_owned(),
    }
}

/// What a helper program did.
struct Ran {
    success: bool,
    output: String,
    errors: String,
}

/// Runs `program` to its end in a tree of its own, and collects what it wrote.
fn run(program: &Path, args: Vec<OsString>, cwd: Option<&Path>) -> io::Result<Ran> {
    let spawned = platform::spawn(Spec {
        program: program.as_os_str().to_owned(),
        args,
        raw_args: None,
        cwd: cwd.map(Path::to_owned),
        env: bohio_proto::exec::Env::default(),
        stdin: false,
        on_host_death: HostDeath::Kill,
        reset_signals: true,
        cgroup: false,
    })?;
    let platform::Spawned {
        control,
        stdout,
        stderr,
        ..
    } = spawned;
    let collect = |mut pipe: Box<dyn Read + Send>| {
        thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = pipe.read_to_end(&mut bytes);
            bytes
        })
    };
    let output = collect(Box::new(stdout));
    let errors = collect(Box::new(stderr));
    let exit = loop {
        if let Some(exit) = control.try_wait()? {
            break exit;
        }
        thread::sleep(Duration::from_millis(10));
    };
    let text = |reader: thread::JoinHandle<Vec<u8>>| {
        String::from_utf8_lossy(&reader.join().unwrap_or_default()).into_owned()
    };
    Ok(Ran {
        success: exit.code == Some(0),
        output: text(output),
        errors: text(errors),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_member_that_leaves_its_folder_is_refused() {
        for bad in [
            "/etc/passwd",
            "../x",
            "a/../../x",
            "a\\..\\x",
            "C:/x",
            "\\x",
        ] {
            assert!(escapes(bad), "{bad}");
        }
        for good in [
            "vscode-server-linux-x64/",
            "vscode-server-linux-x64/out/a..b.js",
        ] {
            assert!(!escapes(good), "{good}");
        }
    }

    #[test]
    fn the_listening_line_gives_the_port() {
        let log = "*\n* License\nServer bound to 127.0.0.1:40123\nExtension host agent listening on 40123\n";
        assert_eq!(listening_port(log), Some(40123));
        assert_eq!(listening_port("Server bound to /a/sock\n"), None);
    }
}
