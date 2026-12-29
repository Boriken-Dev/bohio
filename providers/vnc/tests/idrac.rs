//! The provider against a controller in the test's own process: its web login, its WebSocket, and VNC inside with the vendor's
//! messages between. What crosses is written and compared as bytes.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::guatiao::{Secret, Status};
use bohio_api::model::{DesktopOpen, InputModel};
use bohio_api::testing::{FakeAnswer, FakeAsker, Questions};
use bohio_api::{Asker, DesktopSession, DesktopSource, Interval};
use bohio_vnc::{Idrac, IdracConfig};
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use tungstenite::protocol::Role;
use tungstenite::{Message, WebSocket};

const WAIT: Duration = Duration::from_secs(10);
const WIDTH: u16 = 4;
const HEIGHT: u16 = 2;
/// The second token, which the console is asked for: 24 digits, eight bytes of three each.
const KEY2: &str = "186185067163102139123171";

type Secured = StreamOwned<ServerConnection, TcpStream>;

/// What the controller does once a console is open.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Manner {
    Shows,
    /// Somebody else has the console: no picture, and no word but the vendor's.
    IsShared,
    /// Ends the console when a key is typed.
    EndsAtAKey,
    /// Takes its time once the console is taken.
    IsSlow,
    /// Gives no console to who logged in.
    HasNone,
}

/// What the controller saw.
#[derive(Debug, PartialEq, Eq)]
enum Seen {
    Login(String, String),
    Logout,
    Key(Vec<u8>),
    Pointer(Vec<u8>),
    Goodbye,
    Other(u8),
}

struct Controller {
    port: u16,
    seen: Receiver<Seen>,
}

impl Controller {
    /// The next that is `wanted`; the ones before it are passed over.
    #[track_caller]
    fn sees(&self, wanted: &Seen) {
        let end = Instant::now() + WAIT;
        while let Ok(seen) = self
            .seen
            .recv_timeout(end.saturating_duration_since(Instant::now()))
        {
            if seen == *wanted {
                return;
            }
        }
        panic!("it never saw {wanted:?}");
    }
}

fn controller(manner: Manner) -> Controller {
    let own = rcgen::generate_simple_self_signed(["idrac".to_owned()]).unwrap();
    let key = own.signing_key.serialize_der().try_into().unwrap();
    #[allow(deprecated, reason = "ring is the provider this workspace builds with")]
    let config =
        ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![own.cert.der().clone()], key)
            .unwrap();
    let config = Arc::new(config);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tell, seen) = channel();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { return };
            let link = ServerConnection::new(Arc::clone(&config)).unwrap();
            let tell = tell.clone();
            thread::spawn(move || {
                let _ = answer(StreamOwned::new(link, stream), port, manner, &tell);
            });
        }
    });
    Controller { port, seen }
}

/// The head of the next request.
fn head(stream: &mut Secured) -> std::io::Result<String> {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        stream.read_exact(&mut byte)?;
        head.extend(byte);
    }
    Ok(String::from_utf8(head).unwrap())
}

fn header<'a>(head: &'a str, name: &str) -> &'a str {
    head.lines()
        .filter_map(|line| line.split_once(": "))
        .find(|(each, _)| each.eq_ignore_ascii_case(name))
        .map_or("", |(_, value)| value)
}

fn answer(
    mut stream: Secured,
    port: u16,
    manner: Manner,
    tell: &Sender<Seen>,
) -> std::io::Result<()> {
    loop {
        let head = head(&mut stream)?;
        let line = head.lines().next().unwrap();
        let (status, more, body) = if line.starts_with("POST /sysmgmt/2015/bmc/session ") {
            let who = |name| header(&head, name).trim_matches('"').to_owned();
            let (user, password) = (who("user"), who("password"));
            let right = password == "calvin";
            tell.send(Seen::Login(user, password)).unwrap();
            if right {
                let more = "XSRF-TOKEN: x1\r\nSet-Cookie: -http-session-=c1; path=/; secure\r\n";
                ("201 Created", more, "{\"authResult\":0}".to_owned())
            } else {
                ("401 Unauthorized", "", String::new())
            }
        } else if line.starts_with("DELETE /sysmgmt/2015/bmc/session ") {
            assert_eq!(header(&head, "cookie"), "-http-session-=c1");
            tell.send(Seen::Logout).unwrap();
            ("200 OK", "", String::new())
        } else if line.starts_with("GET /sysmgmt/2015/server/vconsole ") {
            assert_eq!(header(&head, "xsrf-token"), "x1");
            if manner == Manner::HasNone {
                ("500 Internal Server Error", "", String::new())
            } else {
                let place = format!(
                    "https://idrac/restgui/vconsole/index.html?kvmport={port}&VCSID=141100108170087134083000&VCSID2={KEY2}"
                );
                ("200 OK", "", format!("{{\"Location\":\"{place}\"}}"))
            }
        } else if line.starts_with("GET /vnc/vconsole?vck=141100108170087134083000 ") {
            assert_eq!(header(&head, "cookie"), "-http-session-=c1");
            let accept = tungstenite::handshake::derive_accept_key(
                header(&head, "sec-websocket-key").as_bytes(),
            );
            write!(
                stream,
                "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\nSec-WebSocket-Protocol: binary\r\n\r\n"
            )?;
            stream.flush()?;
            let console = Console {
                link: WebSocket::from_raw_socket(stream, Role::Server, None),
                heard: Vec::new(),
                manner,
                tell,
            };
            return console.serve();
        } else {
            ("404 Not Found", "", String::new())
        };
        write!(
            stream,
            "HTTP/1.1 {status}\r\n{more}Content-Length: {}\r\n\r\n{body}",
            body.len()
        )?;
        stream.flush()?;
    }
}

/// The controller's end of a console that is open.
struct Console<'a> {
    link: WebSocket<Secured>,
    /// What came of VNC and was not read yet.
    heard: Vec<u8>,
    manner: Manner,
    tell: &'a Sender<Seen>,
}

impl Console<'_> {
    fn say(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.link
            .send(Message::binary(bytes.to_vec()))
            .map_err(std::io::Error::other)
    }

    /// Hears one frame, which is a message of the vendor's or some of VNC.
    fn hear(&mut self) -> std::io::Result<()> {
        let message = self.link.read().map_err(std::io::Error::other)?;
        let Message::Binary(bytes) = message else {
            return Ok(());
        };
        match bytes[..] {
            [0xf7, 0, 0xf9] => drop(self.tell.send(Seen::Goodbye)),
            [0xf7, ..] => {}
            _ => self.heard.extend(&bytes),
        }
        Ok(())
    }

    fn take(&mut self, length: usize) -> std::io::Result<Vec<u8>> {
        while self.heard.len() < length {
            self.hear()?;
        }
        Ok(self.heard.drain(..length).collect())
    }

    fn serve(mut self) -> std::io::Result<()> {
        self.say(&[0xf7, 0xb3])?;
        let Message::Binary(key) = self.link.read().map_err(std::io::Error::other)? else {
            panic!("no answer to the question for the second token");
        };
        assert_eq!(key.len(), 34);
        assert!(key[2..].starts_with(KEY2.as_bytes()));
        if self.manner == Manner::IsSlow {
            thread::sleep(Duration::from_secs(2));
        }
        self.say(b"RFB 003.008\n")?;
        assert_eq!(self.take(12)?, b"RFB 003.008\n");
        // The vendor speaks in the middle of the handshake.
        let mut identity = vec![0; 46];
        identity[..2].copy_from_slice(&[0xf7, 0xac]);
        identity[38] = 22;
        self.say(&identity)?;
        self.say(&[1, 1])?;
        assert_eq!(self.take(1)?, [1]);
        self.say(&[0; 4])?;
        self.take(1)?;
        let mut hello = [WIDTH.to_be_bytes(), HEIGHT.to_be_bytes()].concat();
        // 16 bits, little endian, five of each colour: red at 11, green at 6, blue at 0.
        hello.extend([16, 16, 0, 1, 0, 31, 0, 31, 0, 31, 11, 6, 0, 0, 0, 0]);
        hello.extend(b"\0\0\0\x07OpenVNC");
        self.say(&hello)?;
        if self.manner == Manner::IsShared {
            self.say(&[0xf7, 0xa4])?;
        }
        loop {
            self.message()?;
        }
    }

    fn message(&mut self) -> std::io::Result<()> {
        let kind = self.take(1)?[0];
        let seen = match kind {
            2 => {
                let head = self.take(3)?;
                self.take(4 * usize::from(u16::from_be_bytes([head[1], head[2]])))?;
                return Ok(());
            }
            3 => {
                let whole = self.take(9)?[0] == 0;
                if whole && self.manner != Manner::IsShared {
                    self.show()?;
                }
                return Ok(());
            }
            4 if self.manner == Manner::EndsAtAKey => {
                self.take(7)?;
                return self.say(&[0xf7, 0xa9, 3]);
            }
            4 => Seen::Key(self.take(7)?),
            5 => Seen::Pointer(self.take(5)?),
            other => Seen::Other(other),
        };
        let _ = self.tell.send(seen);
        Ok(())
    }

    /// Shows a red picture whose last pixel is white, between two messages of the vendor's.
    fn show(&mut self) -> std::io::Result<()> {
        self.say(&[0xf7, 0xa1, 1])?;
        let mut all = vec![0, 0, 0, 1, 0, 0, 0, 0];
        all.extend(WIDTH.to_be_bytes());
        all.extend(HEIGHT.to_be_bytes());
        all.extend([0; 4]);
        let pixels = usize::from(WIDTH) * usize::from(HEIGHT);
        for _ in 1..pixels {
            all.extend((31_u16 << 11).to_le_bytes());
        }
        all.extend((31_u16 << 11 | 31 << 6 | 31).to_le_bytes());
        self.say(&all)?;
        self.say(&[0xf7, 0xab, 0, 0])
    }
}

fn config(port: u16) -> IdracConfig {
    IdracConfig {
        host: "127.0.0.1".to_owned(),
        port,
        user: Some("root".to_owned()),
        password: None,
        tls: "system".to_owned(),
        ca_file: None,
        fingerprint: None,
        connect_timeout: Interval::from_secs(10),
    }
}

/// Somebody who trusts the certificate and gives these passwords, one after the other.
fn person(passwords: &'static [&'static str]) -> (Object<dyn Asker>, Arc<Questions>) {
    let left = Mutex::new(passwords.iter());
    FakeAsker::answering("ana", move |question| {
        if question.identity.is_some() {
            return FakeAnswer::Trusts;
        }
        let password = left.lock().unwrap().next().unwrap();
        FakeAnswer::Fills(vec![
            ("username", "root".to_owned()),
            ("password", (*password).to_owned()),
        ])
    })
}

fn open(
    controller: &Controller,
    asker: Object<dyn Asker>,
) -> Result<Object<dyn DesktopSession>, ProviderError> {
    Idrac::try_from(config(controller.port))
        .unwrap()
        .open_with(DesktopOpen::default(), asker)
}

fn error<T>(answer: Result<T, ProviderError>) -> (Status, String) {
    match answer {
        Ok(_) => panic!("it was opened"),
        Err(why) => (why.status, why.message().to_string()),
    }
}

fn login(password: &str) -> Seen {
    Seen::Login("root".to_owned(), password.to_owned())
}

#[test]
fn a_console_opens_with_a_login_and_shows_its_colours() {
    let controller = controller(Manner::Shows);
    let (asker, questions) = person(&["calvin"]);
    let session = open(&controller, asker).unwrap();
    let asked = questions.asked();
    assert_eq!(asked.len(), 2, "each question once");
    assert_eq!(asked[0].identity.as_ref().unwrap().algorithm, "x509");
    assert!(asked[1].identity.is_none());

    let mut pixels = [9; WIDTH as usize * HEIGHT as usize * 3];
    session.capture("main", None, &mut pixels).unwrap();
    assert_eq!(pixels[..3], [255, 0, 0]);
    assert_eq!(pixels[pixels.len() - 3..], [255; 3]);
    assert_eq!(session.state().unwrap().name.as_deref(), Some("OpenVNC"));
    assert!(
        session.news(0).unwrap().notices.is_empty(),
        "it is encrypted"
    );
    controller.sees(&login("calvin"));
    controller.sees(&Seen::Logout);
}

#[test]
fn what_is_typed_arrives_while_nothing_else_does() {
    let controller = controller(Manner::Shows);
    let session = open(&controller, person(&["calvin"]).0).unwrap();
    let event = |kind: &str| InputModel {
        kind: kind.to_owned(),
        ..InputModel::default()
    };
    let moved = InputModel {
        x: Some(3),
        y: Some(1),
        ..event("move")
    };
    let typed = InputModel {
        key: Some("enter".to_owned()),
        ..event("key")
    };
    session.input(vec![moved, typed]).unwrap();
    controller.sees(&Seen::Pointer(vec![0, 0, 3, 0, 1]));
    controller.sees(&Seen::Key(vec![1, 0, 0, 0, 0, 0xff, 0x0d]));
    controller.sees(&Seen::Key(vec![0, 0, 0, 0, 0, 0xff, 0x0d]));

    // It has one size, and no clipboard.
    assert_eq!(
        error(session.set_clipboard_text("a")).0,
        Status::GUATIAO_ERR_UNSUPPORTED
    );
    assert_eq!(
        error(session.resize("main", 800, 600)).0,
        Status::GUATIAO_ERR_UNSUPPORTED
    );
}

#[test]
fn letting_go_says_goodbye_before_it_returns() {
    let controller = controller(Manner::Shows);
    let session = open(&controller, person(&["calvin"]).0).unwrap();
    drop(session);
    // The program may end now, so it is there already.
    let seen: Vec<_> = controller.seen.try_iter().collect();
    assert!(seen.contains(&Seen::Goodbye), "{seen:?}");
    assert!(
        !seen.iter().any(|each| matches!(each, Seen::Other(_))),
        "nothing else was asked for: {seen:?}"
    );
}

#[test]
fn a_console_that_opens_too_late_is_given_back() {
    let controller = controller(Manner::IsSlow);
    let mut config = config(controller.port);
    config.connect_timeout = Interval::from_millis(1500);
    let source = Idrac::try_from(config).unwrap();
    let (status, words) = error(source.open_with(DesktopOpen::default(), person(&["calvin"]).0));
    assert_eq!(status, Status::GUATIAO_ERR_GONE);
    assert!(words.contains("in time"), "{words}");
    controller.sees(&Seen::Goodbye);
    controller.sees(&Seen::Logout);
}

#[test]
fn a_console_somebody_else_has_open_is_refused_in_words() {
    let controller = controller(Manner::IsShared);
    let (status, words) = error(open(&controller, person(&["calvin"]).0));
    assert_eq!(status, Status::GUATIAO_ERR_REFUSED);
    assert!(words.contains("somebody else"), "{words}");
    controller.sees(&Seen::Goodbye);
}

#[test]
fn a_console_the_controller_ends_says_so() {
    let controller = controller(Manner::EndsAtAKey);
    let session = open(&controller, person(&["calvin"]).0).unwrap();
    let typed = InputModel {
        kind: "key".to_owned(),
        key: Some("enter".to_owned()),
        ..InputModel::default()
    };
    session.input(vec![typed]).unwrap();
    let end = Instant::now() + WAIT;
    let ended = loop {
        if let Some(ended) = session.news(200).unwrap().ended {
            break ended;
        }
        assert!(Instant::now() < end, "it never said so");
    };
    let words = ended.text.unwrap();
    assert!(words.contains("the controller ended"), "{words}");
}

#[test]
fn a_wrong_password_is_asked_for_again() {
    let first = controller(Manner::Shows);
    let (asker, questions) = person(&["wrong", "calvin"]);
    open(&first, asker).unwrap();
    assert_eq!(questions.asked().len(), 3);
    first.sees(&login("wrong"));
    first.sees(&login("calvin"));

    let second = controller(Manner::Shows);
    let (status, words) = error(open(&second, person(&["one", "two", "three"]).0));
    assert_eq!(status, Status::GUATIAO_ERR_REFUSED);
    assert!(words.contains("refused the login"), "{words}");
    assert!(!words.contains("three"), "{words}");
}

#[test]
fn a_password_of_the_settings_is_the_first_that_is_tried() {
    let controller = controller(Manner::Shows);
    let mut config = config(controller.port);
    config.password = Some(Secret::new("old".to_owned()));
    let (asker, questions) = person(&["calvin"]);
    Idrac::try_from(config)
        .unwrap()
        .open_with(DesktopOpen::default(), asker)
        .unwrap();
    // The certificate, and the password that took the old one's place.
    assert_eq!(questions.asked().len(), 2);
    controller.sees(&login("old"));
    controller.sees(&login("calvin"));
}

#[test]
fn a_password_without_its_account_is_not_tried_with_another() {
    let controller = controller(Manner::Shows);
    let mut config = config(controller.port);
    config.user = None;
    config.password = Some(Secret::new("old".to_owned()));
    let (asker, _) = person(&["wrong", "calvin"]);
    Idrac::try_from(config)
        .unwrap()
        .open_with(DesktopOpen::default(), asker)
        .unwrap();
    let logins: Vec<_> = controller.seen.try_iter().take(2).collect();
    assert_eq!(logins, [login("wrong"), login("calvin")]);
}

#[test]
fn a_controller_that_is_not_trusted_gets_no_password() {
    let controller = controller(Manner::Shows);
    let source = Idrac::try_from(config(controller.port)).unwrap();
    let (status, words) = error(source.open());
    assert_eq!(status, Status::GUATIAO_ERR_REFUSED);
    assert!(words.contains("nobody trusted it"), "{words}");

    let mut config = config(controller.port);
    config.fingerprint = Some(format!("sha256:{}", "ab".repeat(32)));
    let source = Idrac::try_from(config).unwrap();
    let (asker, questions) = person(&["calvin"]);
    let (status, words) = error(source.open_with(DesktopOpen::default(), asker));
    assert_eq!(status, Status::GUATIAO_ERR_REFUSED);
    assert!(words.contains("not the machine"), "{words}");
    assert!(questions.asked().is_empty());
    assert!(controller.seen.try_iter().next().is_none());
}

#[test]
fn a_controller_without_a_console_ends_the_login() {
    let controller = controller(Manner::HasNone);
    let (status, words) = error(open(&controller, person(&["calvin"]).0));
    assert_eq!(status, Status::GUATIAO_ERR_GONE);
    assert!(words.contains("gives no console"), "{words}");
    controller.sees(&Seen::Logout);
}

#[test]
fn settings_that_make_no_sense_are_refused() {
    for tls in ["off", "auto", "ca"] {
        let mut config = config(443);
        config.tls = tls.to_owned();
        let why = Idrac::try_from(config).err().unwrap();
        assert_eq!(why.status, Status::GUATIAO_ERR_BAD_VALUE);
    }
}

/// A look at a real controller, `IDRAC_HOST`, as `IDRAC_USER` with `IDRAC_PASSWORD`. It types nothing. The picture goes to
/// the file `IDRAC_PICTURE`, as a PPM. Without a password it goes as far as the question for one.
#[test]
#[ignore = "it needs a controller"]
fn a_real_controller_shows_its_console() {
    let from = |name: &str| std::env::var(name).ok().filter(|text| !text.is_empty());
    let config = IdracConfig {
        host: from("IDRAC_HOST").expect("IDRAC_HOST names it"),
        user: from("IDRAC_USER").or(Some("root".to_owned())),
        // What it is by default.
        connect_timeout: Interval::from_secs(30),
        ..config(443)
    };
    let password = from("IDRAC_PASSWORD");
    let (asker, questions) = FakeAsker::answering("ana", move |question| {
        if question.identity.is_some() {
            return FakeAnswer::Trusts;
        }
        match &password {
            Some(password) => FakeAnswer::Fills(vec![("password", password.clone())]),
            None => FakeAnswer::Ends("declined"),
        }
    });
    let mut request = DesktopOpen::default();
    request.view_only = true;
    let start = Instant::now();
    let opened = Idrac::try_from(config).unwrap().open_with(request, asker);
    for question in questions.asked() {
        println!("asked: {} {:?}", question.title, question.detail);
    }
    println!("after {:?}", start.elapsed());
    let session = match opened {
        Ok(session) => session,
        Err(why) => {
            println!("it did not open: {}", why.message());
            return;
        }
    };
    let display = &session.state().unwrap().displays[0];
    let (width, height) = (display.width, display.height);
    println!("it shows {width} by {height}");
    let size = usize::try_from(width * height * 3).unwrap();
    let mut pixels = vec![0; size];
    session.capture("main", None, &mut pixels).unwrap();
    if let Some(file) = from("IDRAC_PICTURE") {
        let mut all = format!("P6 {width} {height} 255\n").into_bytes();
        all.extend(&pixels);
        std::fs::write(file, all).unwrap();
    }
    let start = Instant::now();
    drop(session);
    println!("it was let go in {:?}", start.elapsed());
}
