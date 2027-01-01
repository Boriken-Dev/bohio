//! A cluster of two nodes in the test's own process: its API over TLS and its consoles' WebSockets.
//!
//! Node `alpha` has machine 100 `web` (running, with a serial port), 101 `db` (stopped), 102 `app` (running, its port
//! only in the settings) and container 200 `cache` (running). Node `beta` has machine 300 `far`, when it answers.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use bohio_api::Interval;
use bohio_proxmox::Cluster;
use coqui_vnc::{Credentials, Login, LoginOptions, Tls};
use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair};
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use sha2::{Digest, Sha256};
use tungstenite::protocol::Role;
use tungstenite::{Message, WebSocket};

pub const WAIT: Duration = Duration::from_secs(20);
pub const USER: &str = "tester@pve!made-up";
/// An account with a password that a form would choke on, and what the node gives for it.
pub const ACCOUNT: &str = "ana@pam";
pub const ITS_PASSWORD: &str = "a b&c=+%/";
pub const CODE: &str = "123456";
const TICKET: &str = "PVE:ana@pam:6553F100::c2ln+/==";
const CHALLENGE: &str = "PVE:!tfa!%7B%22totp%22%3Atrue%7D:6553F100::c2ln";
const AGAINST_FORGERY: &str = "6553F100:Zm9yZ2U";
pub const SECRET: &str = "0f8e7d6c-1111-2222-3333-444455556666";
/// What the screen's VNC asks for, with what a URL or a setting would choke on.
pub const PASSWORD: &str = "p\"@s&+?w0rd";
pub const WIDTH: u16 = 4;
pub const HEIGHT: u16 = 2;

type Secured = StreamOwned<ServerConnection, TcpStream>;

/// What the second node does.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Beta {
    /// Never answers.
    #[default]
    Silent,
    /// Is listed as offline.
    Offline,
    Answers,
    /// Is not of the cluster.
    Gone,
}

/// How the cluster behaves, which a test may change while it runs.
#[derive(Clone, Default)]
pub struct Manner {
    pub beta: Beta,
    /// Requests with this in their line are refused for want of a right.
    pub forbidden: Option<&'static str>,
    /// Requests with this in their line are answered after a minute.
    pub slow: Option<&'static str>,
    /// Requests with this in their line are answered for ever.
    pub endless: Option<&'static str>,
    /// Requests with this in their line are sent to another host.
    pub moved: Option<&'static str>,
    /// The account has a second factor.
    pub second_factor: bool,
    /// The token sees no node.
    pub blind: bool,
    /// What a task ends with; `OK` when `None`.
    pub task_exit: Option<&'static str>,
    pub task_never_ends: bool,
    /// The terminal turns its ticket down.
    pub no_hello: bool,
}

/// What a console heard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Heard {
    /// The first line of a terminal.
    Hello(String),
    Input(Vec<u8>),
    Size(u16, u16),
    Alive,
    Closed,
    Key(Vec<u8>),
    Pointer(Vec<u8>),
}

#[derive(Default)]
struct State {
    manner: Manner,
    requests: Vec<String>,
    /// The tickets given out, and whether each was used.
    tickets: BTreeMap<String, bool>,
    given: u32,
    /// Machine 100 and container 200.
    stopped: BTreeMap<u32, bool>,
}

pub struct Fake {
    pub port: u16,
    pub fingerprint: String,
    /// The authority that signed the node's certificate, in PEM.
    pub authority: String,
    state: Arc<Mutex<State>>,
    heard: Receiver<Heard>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The settings that reach the fake, with its certificate known.
pub fn cluster(fake: &Fake) -> Cluster {
    let mut cluster = Cluster::at("127.0.0.1");
    cluster.port = fake.port;
    cluster.user = Some(USER.to_owned());
    cluster.secret = Some(bohio_api::guatiao::Secret::new(SECRET.to_owned()));
    cluster.fingerprint = Some(fake.fingerprint.clone());
    cluster.connect_timeout = Interval::from_secs(3);
    cluster
}

impl Fake {
    pub fn start(manner: Manner) -> Self {
        let authority_key = KeyPair::generate().unwrap();
        let mut authority = CertificateParams::new(Vec::new()).unwrap();
        authority.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let authority_certificate = authority.self_signed(&authority_key).unwrap();
        let issuer = Issuer::from_params(&authority, &authority_key);
        let node_key = KeyPair::generate().unwrap();
        let node = CertificateParams::new(vec!["127.0.0.1".to_owned()])
            .unwrap()
            .signed_by(&node_key, &issuer)
            .unwrap();
        #[allow(deprecated, reason = "ring is the provider this workspace builds with")]
        let config =
            ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(
                    vec![node.der().clone()],
                    node_key.serialize_der().try_into().unwrap(),
                )
                .unwrap();
        let config = Arc::new(config);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let state = Arc::new(Mutex::new(State {
            manner,
            ..State::default()
        }));
        let (tell, heard) = channel();
        let theirs = Arc::clone(&state);
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { return };
                // An answer goes out in small parts, and Linux would hold each back until the one before is acknowledged.
                stream.set_nodelay(true).unwrap();
                let link = ServerConnection::new(Arc::clone(&config)).unwrap();
                let (state, tell) = (Arc::clone(&theirs), tell.clone());
                thread::spawn(move || {
                    let _ = answer(StreamOwned::new(link, stream), &state, &tell);
                });
            }
        });
        Self {
            port,
            fingerprint: fingerprint(node.der()),
            authority: authority_certificate.pem(),
            state,
            heard,
        }
    }

    pub fn change(&self, change: impl FnOnce(&mut Manner)) {
        change(&mut lock(&self.state).manner);
    }

    /// The request lines so far, without the query.
    pub fn requests(&self) -> Vec<String> {
        lock(&self.state).requests.clone()
    }

    /// How many requests have `part` in their line.
    pub fn asked(&self, part: &str) -> usize {
        self.requests()
            .iter()
            .filter(|line| line.contains(part))
            .count()
    }

    pub fn stopped(&self, vmid: u32) -> bool {
        lock(&self.state)
            .stopped
            .get(&vmid)
            .copied()
            .unwrap_or(false)
    }

    /// The next that is `wanted`; the ones before it are passed over.
    #[track_caller]
    pub fn hears(&self, wanted: impl Fn(&Heard) -> bool) -> Heard {
        let end = Instant::now() + WAIT;
        while let Ok(heard) = self
            .heard
            .recv_timeout(end.saturating_duration_since(Instant::now()))
        {
            if wanted(&heard) {
                return heard;
            }
        }
        panic!("it never heard what was wanted");
    }
}

/// `sha256:HEX` of a certificate.
fn fingerprint(certificate: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut words = String::from("sha256:");
    for byte in Sha256::digest(certificate) {
        let _ = write!(words, "{byte:02x}");
    }
    words
}

/// The head of the next request.
fn head(stream: &mut Secured) -> std::io::Result<String> {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        stream.read_exact(&mut byte)?;
        head.extend(byte);
    }
    Ok(String::from_utf8_lossy(&head).into_owned())
}

fn header<'a>(head: &'a str, name: &str) -> &'a str {
    head.lines()
        .filter_map(|line| line.split_once(": "))
        .find(|(each, _)| each.eq_ignore_ascii_case(name))
        .map_or("", |(_, value)| value)
}

/// `%XX` and `+` of a query undone.
fn unescaped(text: &str) -> String {
    let mut bytes = Vec::new();
    let mut rest = text.bytes();
    while let Some(byte) = rest.next() {
        match byte {
            b'%' => {
                let hex = [rest.next().unwrap(), rest.next().unwrap()];
                let hex = std::str::from_utf8(&hex).unwrap();
                bytes.push(u8::from_str_radix(hex, 16).unwrap());
            }
            b'+' => bytes.push(b' '),
            other => bytes.push(other),
        }
    }
    String::from_utf8(bytes).unwrap()
}

fn respond(stream: &mut Secured, status: &str, body: &str) -> std::io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )?;
    stream.flush()
}

fn answer(mut stream: Secured, state: &Mutex<State>, tell: &Sender<Heard>) -> std::io::Result<()> {
    loop {
        let head = head(&mut stream)?;
        let mut line = head.split(' ');
        let method = line.next().unwrap_or_default().to_owned();
        let target = line.next().unwrap_or_default().to_owned();
        let length = header(&head, "content-length").parse().unwrap_or(0);
        let mut form = vec![0; length];
        stream.read_exact(&mut form)?;
        let form = String::from_utf8_lossy(&form).into_owned();
        let (path, query) = target.split_once('?').unwrap_or((target.as_str(), ""));
        let path = path.strip_prefix("/api2/json").unwrap_or(path).to_owned();
        let line = format!("{method} {path}");
        let manner = {
            let mut state = lock(state);
            state.requests.push(line.clone());
            state.manner.clone()
        };
        let has = |part: Option<&str>| part.is_some_and(|part| line.contains(part));
        if line == "POST /access/ticket" {
            match ticket(&form, manner.second_factor) {
                Some(data) => respond(&mut stream, "200 OK", &format!(r#"{{"data":{data}}}"#))?,
                None => respond(
                    &mut stream,
                    "401 Unauthorized",
                    r#"{"data":null,"message":"authentication failure\n"}"#,
                )?,
            }
            continue;
        }
        let token = header(&head, "authorization") == format!("PVEAPIToken={USER}={SECRET}");
        let cookie = header(&head, "cookie").strip_prefix("PVEAuthCookie=");
        let account = cookie.map(unescaped).as_deref() == Some(TICKET)
            && (method == "GET" || header(&head, "csrfpreventiontoken") == AGAINST_FORGERY);
        if !token && !account {
            respond(
                &mut stream,
                "401 Unauthorized",
                r#"{"data":null,"message":"invalid token value!\n"}"#,
            )?;
            continue;
        }
        if has(manner.forbidden) {
            respond(
                &mut stream,
                "403 Forbidden",
                r#"{"data":null,"message":"Permission check failed\n"}"#,
            )?;
            continue;
        }
        if has(manner.moved) {
            write!(
                stream,
                "HTTP/1.1 302 Found\r\nLocation: https://elsewhere.invalid/api2/json{path}\r\nContent-Length: 0\r\n\r\n"
            )?;
            stream.flush()?;
            continue;
        }
        if has(manner.slow) || (manner.beta == Beta::Silent && path.starts_with("/nodes/beta/")) {
            thread::sleep(Duration::from_secs(60));
            return Ok(());
        }
        if has(manner.endless) {
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n"
            )?;
            let chunk = vec![b' '; 64 * 1024];
            loop {
                write!(stream, "{:x}\r\n", chunk.len())?;
                stream.write_all(&chunk)?;
                stream.write_all(b"\r\n")?;
            }
        }
        if path.ends_with("/vncwebsocket") {
            return console(stream, &head, &path, query, state, tell, &manner);
        }
        match routed(&method, &path, &form, state, &manner) {
            Some(data) => respond(&mut stream, "200 OK", &format!(r#"{{"data":{data}}}"#))?,
            None => respond(
                &mut stream,
                "500 Internal Server Error",
                r#"{"data":null,"message":"no such thing\n"}"#,
            )?,
        }
    }
}

/// What an account gets for what it signs in with.
fn ticket(form: &str, second_factor: bool) -> Option<String> {
    let fields: BTreeMap<_, _> = form
        .split('&')
        .filter_map(|field| field.split_once('='))
        .map(|(name, value)| (name, unescaped(value)))
        .collect();
    let has = |name: &str, value: &str| fields.get(name).is_some_and(|each| each == value);
    let given = |ticket: &str, more: &str| {
        Some(format!(
            r#"{{"username":"{ACCOUNT}","ticket":"{ticket}","CSRFPreventionToken":"{AGAINST_FORGERY}"{more}}}"#
        ))
    };
    if !has("username", ACCOUNT) {
        return None;
    }
    if has("tfa-challenge", CHALLENGE) {
        return has("password", &format!("totp:{CODE}"))
            .then(|| given(TICKET, ""))
            .flatten();
    }
    if !has("password", ITS_PASSWORD) {
        return None;
    }
    if second_factor {
        return given(CHALLENGE, r#","NeedTFA":1"#);
    }
    given(TICKET, "")
}

/// The `data` of an answer.
fn routed(
    method: &str,
    path: &str,
    form: &str,
    state: &Mutex<State>,
    manner: &Manner,
) -> Option<String> {
    let mut state = lock(state);
    let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    let status = |state: &State, vmid: u32| {
        if state.stopped.get(&vmid).copied().unwrap_or(false) {
            "stopped"
        } else {
            "running"
        }
    };
    let data = match (method, parts.as_slice()) {
        ("GET", ["version"]) => r#"{"version":"8.2.4","release":"8.2"}"#.to_owned(),
        ("GET", ["nodes"]) if manner.blind => "[]".to_owned(),
        ("GET", ["nodes"]) => {
            let beta = match manner.beta {
                Beta::Gone => "",
                Beta::Offline => r#",{"node":"beta","status":"offline"}"#,
                Beta::Silent | Beta::Answers => r#",{"node":"beta","status":"online"}"#,
            };
            format!(r#"[{{"node":"alpha","status":"online","level":""}}{beta}]"#)
        }
        ("GET", ["nodes", "alpha", "qemu"]) => format!(
            r#"[{{"vmid":100,"name":"web","status":"{}","tags":"prod;web","cpus":2}},
                {{"vmid":101,"name":"db","status":"stopped"}},
                {{"vmid":"102","name":"app","status":"running","new_field":{{"deep":[1]}}}},
                {{"name":"no number"}}, 7]"#,
            status(&state, 100)
        ),
        ("GET", ["nodes", "alpha", "lxc"]) => format!(
            r#"[{{"vmid":200,"name":"cache","status":"{}","type":"lxc"}}]"#,
            status(&state, 200)
        ),
        ("GET", ["nodes", "beta", "qemu"]) => {
            r#"[{"vmid":300,"name":"far","status":"stopped"}]"#.to_owned()
        }
        ("GET", ["nodes", "beta", "lxc"]) => "[]".to_owned(),
        ("GET", ["nodes", "alpha", "qemu", "100", "pending"]) => {
            r#"[{"key":"cores","value":2},{"key":"serial0","value":"socket"}]"#.to_owned()
        }
        ("GET", ["nodes", "alpha", "qemu", _, "pending"]) => {
            r#"[{"key":"cores","value":2},{"key":"serial0","pending":"socket"}]"#.to_owned()
        }
        ("GET", ["nodes", "alpha", _, vmid, "status", "current"]) => {
            format!(
                r#"{{"status":"{}","uptime":12}}"#,
                status(&state, vmid.parse().ok()?)
            )
        }
        ("POST", ["nodes", "alpha", _, vmid, "status", verb]) => {
            let stops = matches!(*verb, "stop" | "shutdown");
            if manner.task_exit.is_none() && !manner.task_never_ends {
                state.stopped.insert(vmid.parse().ok()?, stops);
            }
            format!(r#""UPID:alpha:000A1B2C:{verb}:{vmid}:{USER}:""#)
        }
        ("GET", ["nodes", "alpha", "tasks", task, "status"]) if task.starts_with("UPID:") => {
            if manner.task_never_ends {
                r#"{"status":"running"}"#.to_owned()
            } else {
                let exit = manner.task_exit.unwrap_or("OK");
                format!(r#"{{"status":"stopped","exitstatus":"{exit}"}}"#)
            }
        }
        (
            "POST",
            [
                "nodes",
                "alpha",
                kind,
                vmid,
                proxy @ ("vncproxy" | "termproxy"),
            ],
        ) => {
            // The terminal's door takes no field, and the screen's is told that it is a WebSocket.
            let wanted = if *proxy == "vncproxy" {
                "websocket=1"
            } else {
                ""
            };
            if form != wanted || (*proxy == "vncproxy" && *kind != "qemu") {
                return None;
            }
            state.given += 1;
            let ticket = format!("PVEVNC:{vmid}-{}::a+b/c=&?\"d", state.given);
            state.tickets.insert(ticket.clone(), false);
            let ticket = ticket.replace('"', "\\\"");
            if *proxy == "vncproxy" {
                let password = PASSWORD.replace('"', "\\\"");
                format!(
                    r#"{{"port":"5900","ticket":"{ticket}","password":"{password}","user":"{USER}","cert":"x"}}"#
                )
            } else {
                format!(r#"{{"port":5901,"ticket":"{ticket}","user":"{USER}","upid":"UPID:x"}}"#)
            }
        }
        _ => return None,
    };
    Some(data)
}

/// Upgrades to the console that a ticket opens, once.
fn console(
    mut stream: Secured,
    head: &str,
    path: &str,
    query: &str,
    state: &Mutex<State>,
    tell: &Sender<Heard>,
    manner: &Manner,
) -> std::io::Result<()> {
    let value = |name: &str| {
        query
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .find(|(each, _)| *each == name)
            .map(|(_, value)| unescaped(value))
            .unwrap_or_default()
    };
    let (port, ticket) = (value("port"), value("vncticket"));
    let fresh = lock(state)
        .tickets
        .get_mut(&ticket)
        .is_some_and(|used| !std::mem::replace(used, true));
    if !fresh {
        return respond(&mut stream, "401 Unauthorized", r#"{"data":null}"#);
    }
    assert!(path.starts_with("/nodes/alpha/"), "{path}");
    assert_eq!(header(head, "sec-websocket-protocol"), "binary");
    let accept =
        tungstenite::handshake::derive_accept_key(header(head, "sec-websocket-key").as_bytes());
    write!(
        stream,
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\nSec-WebSocket-Protocol: binary\r\n\r\n"
    )?;
    stream.flush()?;
    let link = WebSocket::from_raw_socket(stream, Role::Server, None);
    let mut console = Console {
        link,
        heard: Vec::new(),
        tell,
    };
    match port.as_str() {
        "5900" => console.screen(),
        "5901" => console.terminal(&ticket, manner),
        other => panic!("no console at {other}"),
    }
}

/// The node's end of a console that is open.
struct Console<'a> {
    link: WebSocket<Secured>,
    /// What came of VNC and was not read yet.
    heard: Vec<u8>,
    tell: &'a Sender<Heard>,
}

impl Console<'_> {
    fn say(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.link
            .send(Message::binary(bytes.to_vec()))
            .map_err(std::io::Error::other)
    }

    /// The next message that carries something.
    fn hear(&mut self) -> std::io::Result<Vec<u8>> {
        loop {
            match self.link.read() {
                Ok(message @ (Message::Binary(_) | Message::Text(_))) => {
                    return Ok(message.into_data().to_vec());
                }
                Ok(Message::Close(_)) => {}
                Ok(_) => {}
                Err(why) => {
                    let _ = self.tell.send(Heard::Closed);
                    return Err(std::io::Error::other(why));
                }
            }
        }
    }

    fn terminal(&mut self, ticket: &str, manner: &Manner) -> std::io::Result<()> {
        let hello = String::from_utf8_lossy(&self.hear()?).into_owned();
        let _ = self.tell.send(Heard::Hello(hello.clone()));
        if manner.no_hello || hello != format!("{USER}:{ticket}\n") {
            return self.say(b"authentication failed");
        }
        self.say(b"OKlogin: ")?;
        loop {
            let frame = self.hear()?;
            let text = String::from_utf8_lossy(&frame).into_owned();
            let heard = if text == "2" {
                Heard::Alive
            } else if let Some(size) = text.strip_prefix("1:") {
                let mut size = size.split(':').map(|n| n.parse().unwrap());
                Heard::Size(size.next().unwrap(), size.next().unwrap())
            } else {
                let rest = frame.strip_prefix(b"0:").expect("a frame of input");
                let colon = rest.iter().position(|b| *b == b':').unwrap();
                let length: usize = std::str::from_utf8(&rest[..colon])
                    .unwrap()
                    .parse()
                    .unwrap();
                let data = rest[colon + 1..].to_vec();
                assert_eq!(data.len(), length, "the length of a frame is of its bytes");
                // A line that echoes, until it is told to hang up.
                if data == b"hang up\n" {
                    self.link.close(None).map_err(std::io::Error::other)?;
                    // Until the other end has answered, so that nothing cuts the goodbye off.
                    while self.link.read().is_ok() {}
                    return Ok(());
                }
                self.say(&data)?;
                Heard::Input(data)
            };
            let _ = self.tell.send(heard);
        }
    }

    fn take(&mut self, length: usize) -> std::io::Result<Vec<u8>> {
        while self.heard.len() < length {
            let more = self.hear()?;
            self.heard.extend(more);
        }
        Ok(self.heard.drain(..length).collect())
    }

    /// VNC with a password, and a red picture whose last pixel is white.
    fn screen(&mut self) -> std::io::Result<()> {
        let challenge = [7; 16];
        self.say(b"RFB 003.008\n")?;
        assert_eq!(self.take(12)?, b"RFB 003.008\n");
        self.say(&[1, 2])?;
        assert_eq!(self.take(1)?, [2]);
        self.say(&challenge)?;
        assert_eq!(
            self.take(16)?,
            expected(&challenge),
            "the password of the screen is the one its door gave"
        );
        self.say(&[0; 4])?;
        self.take(1)?;
        let mut hello = [WIDTH.to_be_bytes(), HEIGHT.to_be_bytes()].concat();
        hello.extend([32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 16, 8, 0, 0, 0, 0]);
        hello.extend(b"\0\0\0\x03web");
        self.say(&hello)?;
        loop {
            match self.take(1)?[0] {
                0 => drop(self.take(19)?),
                2 => {
                    let head = self.take(3)?;
                    self.take(4 * usize::from(u16::from_be_bytes([head[1], head[2]])))?;
                }
                3 => {
                    if self.take(9)?[0] == 0 {
                        self.show()?;
                    }
                }
                4 => {
                    let key = self.take(7)?;
                    let _ = self.tell.send(Heard::Key(key));
                }
                5 => {
                    let pointer = self.take(5)?;
                    let _ = self.tell.send(Heard::Pointer(pointer));
                }
                6 => {
                    let head = self.take(7)?;
                    let length = i32::from_be_bytes(head[3..].try_into().unwrap());
                    self.take(length.unsigned_abs() as usize)?;
                }
                other => panic!("a message of VNC that no plain server is sent: {other}"),
            }
        }
    }

    fn show(&mut self) -> std::io::Result<()> {
        let mut all = vec![0, 0, 0, 1, 0, 0, 0, 0];
        all.extend(WIDTH.to_be_bytes());
        all.extend(HEIGHT.to_be_bytes());
        all.extend([0; 4]);
        for _ in 1..usize::from(WIDTH) * usize::from(HEIGHT) {
            all.extend([0, 0, 255, 0]);
        }
        all.extend([255; 4]);
        self.say(&all)
    }
}

/// What a client that has [`PASSWORD`] answers to `challenge`.
fn expected(challenge: &[u8; 16]) -> Vec<u8> {
    let mut login = Login::new(LoginOptions::new("").tls(Tls::Never));
    login.receive(b"RFB 003.008\n").unwrap();
    login.receive(&[1, 2]).unwrap();
    login.receive(challenge).unwrap();
    drop(login.take_output());
    login.log_in(&Credentials::new("", PASSWORD)).unwrap();
    let answered = login.take_output();
    answered[answered.len() - 16..].to_vec()
}
