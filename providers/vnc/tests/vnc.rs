//! The provider against a server in the test's own process. What crosses is written and compared as the bytes RFC 6143
//! gives, not with the provider's own library.

use std::fmt::Write as _;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::{Duration, Instant};

use bohio_api::ask::Nobody;
use bohio_api::contract::{ContractSettings, desktop};
use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::guatiao::{Secret, Status};
use bohio_api::model::{DesktopNews, DesktopOpen, InputModel};
use bohio_api::testing::{FakeAnswer, FakeAsker};
use bohio_api::{Asker, DesktopSession, DesktopSource, Interval, SoundWanted};
use bohio_vnc::{Vnc, VncConfig};
use tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tungstenite::http::StatusCode;

const WAIT: Duration = Duration::from_secs(10);
const WIDTH: u16 = 8;
const HEIGHT: u16 = 4;

/// The server's end of a connection that is open.
struct Server {
    stream: TcpStream,
    /// What the client says, a message each, without the requests for a picture.
    heard: Receiver<Vec<u8>>,
}

/// How a server lets a client in.
#[derive(Clone, Copy)]
struct Door {
    /// 1: everybody. 2: a VNC password.
    security: u8,
    /// How many logins are refused first, each with its connection.
    refusals: usize,
    /// How long it takes to answer a request for everything, after it said what the desktop is called.
    slow: Duration,
}

const OPEN: Door = Door {
    security: 1,
    refusals: 0,
    slow: Duration::ZERO,
};

fn read<const N: usize>(stream: &mut TcpStream) -> std::io::Result<[u8; N]> {
    let mut bytes = [0; N];
    stream.read_exact(&mut bytes)?;
    Ok(bytes)
}

/// Lets one client in, or answers false when its login was refused.
fn greet(stream: &mut TcpStream, door: Door, refuse: bool) -> std::io::Result<bool> {
    stream.write_all(b"RFB 003.008\n")?;
    assert_eq!(&read::<12>(stream)?, b"RFB 003.008\n");
    stream.write_all(&[1, door.security])?;
    assert_eq!(read::<1>(stream)?, [door.security]);
    if door.security == 2 {
        stream.write_all(&[7; 16])?;
        read::<16>(stream)?;
    }
    if refuse {
        stream.write_all(&[0, 0, 0, 1, 0, 0, 0, 2])?;
        stream.write_all(b"no")?;
        return Ok(false);
    }
    stream.write_all(&[0, 0, 0, 0])?;
    read::<1>(stream)?;
    let mut hello = Vec::new();
    hello.extend(WIDTH.to_be_bytes());
    hello.extend(HEIGHT.to_be_bytes());
    // 32 bits, depth 24, little endian, true colour; 8 bits each, red at 16, green at 8, blue at 0.
    hello.extend([32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 16, 8, 0, 0, 0, 0]);
    hello.extend([0, 0, 0, 5]);
    hello.extend(b"there");
    stream.write_all(&hello)?;
    Ok(true)
}

/// The talk of VeNCrypt up to where the encryption of the kind `offered` would begin.
fn vencrypt(stream: &mut TcpStream, offered: u32) -> std::io::Result<()> {
    stream.write_all(b"RFB 003.008\n")?;
    read::<12>(stream)?;
    // VeNCrypt and a VNC password; what is taken is told by the caller's next read.
    stream.write_all(&[2, 19, 2])?;
    let taken = read::<1>(stream)?;
    if taken != [19] {
        return Err(std::io::Error::other("it takes the other one"));
    }
    stream.write_all(&[0, 2])?;
    assert_eq!(read::<2>(stream)?, [0, 2]);
    stream.write_all(&[0, 1])?;
    stream.write_all(&offered.to_be_bytes())?;
    assert_eq!(read::<4>(stream)?, offered.to_be_bytes());
    stream.write_all(&[1])
}

/// The settings of a server with a certificate of its own, and the fingerprint of that.
fn own_certificate() -> (Arc<rustls::ServerConfig>, String) {
    let own = rcgen::generate_simple_self_signed(["127.0.0.1".to_owned()]).unwrap();
    let certificate = own.cert.der().clone();
    let mut fingerprint = String::from("sha256:");
    for byte in ring_sha256(&certificate) {
        write!(fingerprint, "{byte:02x}").unwrap();
    }
    let key = own.signing_key.serialize_der().try_into().unwrap();
    #[allow(deprecated, reason = "ring is the provider this workspace builds with")]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![certificate], key)
        .unwrap();
    (Arc::new(config), fingerprint)
}

/// A server with a certificate of its own that lets everybody in, the fingerprint of that, and how many clients came.
fn certified() -> (u16, String, Arc<AtomicUsize>) {
    let (config, fingerprint) = own_certificate();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let came = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&came);
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            count.fetch_add(1, Ordering::SeqCst);
            // Encrypted with a certificate, with no login inside.
            if vencrypt(&mut stream, 260).is_err() {
                continue;
            }
            let link = rustls::ServerConnection::new(Arc::clone(&config)).unwrap();
            let mut inside = rustls::StreamOwned::new(link, stream);
            let _ = shown_inside(&mut inside);
        }
    });
    (port, fingerprint, came)
}

fn ring_sha256(bytes: &[u8]) -> Vec<u8> {
    let suites = rustls::crypto::ring::ALL_CIPHER_SUITES;
    let suite = suites
        .iter()
        .find(|suite| suite.suite() == rustls::CipherSuite::TLS13_AES_128_GCM_SHA256)
        .and_then(rustls::SupportedCipherSuite::tls13)
        .unwrap();
    suite.common.hash_provider.hash(bytes).as_ref().to_vec()
}

/// What a server says once a client is in, up to its first picture, and then nothing.
fn shown_inside(inside: &mut (impl Read + Write)) -> std::io::Result<()> {
    inside.write_all(&[0; 4])?;
    inside.read_exact(&mut [0])?;
    let mut hello = [WIDTH.to_be_bytes(), HEIGHT.to_be_bytes()].concat();
    hello.extend([32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 16, 8, 0, 0, 0, 0]);
    hello.extend([0, 0, 0, 1, b'c']);
    inside.write_all(&hello)?;
    let all = plain(WIDTH, HEIGHT, [1, 2, 3]);
    inside.write_all(&update(&[rect(0, 0, WIDTH, HEIGHT, 0, &all)]))?;
    std::io::copy(inside, &mut std::io::sink()).map(drop)
}

/// The next message of a client.
fn message(stream: &mut TcpStream) -> std::io::Result<Vec<u8>> {
    let mut all = read::<1>(stream)?.to_vec();
    let rest = match all[0] {
        0 => 19,
        3 => 9,
        4 => 7,
        5 => 5,
        2 => {
            let head = read::<3>(stream)?;
            all.extend(head);
            4 * usize::from(u16::from_be_bytes([head[1], head[2]]))
        }
        6 => {
            let head = read::<7>(stream)?;
            all.extend(head);
            u32::from_be_bytes([head[3], head[4], head[5], head[6]]) as usize
        }
        // Sound: its format takes six bytes more.
        255 => {
            let head = read::<3>(stream)?;
            all.extend(head);
            if head[2] == 2 { 6 } else { 0 }
        }
        251 => {
            let head = read::<7>(stream)?;
            all.extend(head);
            16 * usize::from(head[5])
        }
        other => panic!("a client says no {other}"),
    };
    let mut tail = vec![0; rest];
    stream.read_exact(&mut tail)?;
    all.extend(tail);
    Ok(all)
}

/// One rectangle of an update, and what it holds.
fn rect(x: u16, y: u16, width: u16, height: u16, encoding: i32, data: &[u8]) -> Vec<u8> {
    let mut all = Vec::new();
    for side in [x, y, width, height] {
        all.extend(side.to_be_bytes());
    }
    all.extend(encoding.to_be_bytes());
    all.extend(data);
    all
}

fn update(rects: &[Vec<u8>]) -> Vec<u8> {
    let mut all = vec![0, 0];
    all.extend(u16::try_from(rects.len()).unwrap().to_be_bytes());
    all.extend(rects.concat());
    all
}

fn plain(width: u16, height: u16, colour: [u8; 3]) -> Vec<u8> {
    [colour[0], colour[1], colour[2], 0].repeat(usize::from(width) * usize::from(height))
}

/// A server on a port of its own. It answers a request for everything with a picture of one colour.
fn listening(door: Door) -> (u16, Receiver<Server>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (open, opened) = channel();
    thread::spawn(move || {
        for (count, stream) in listener.incoming().enumerate() {
            let Ok(mut stream) = stream else { return };
            if !matches!(greet(&mut stream, door, count < door.refusals), Ok(true)) {
                continue;
            }
            let (say, heard) = channel();
            let mut reader = stream.try_clone().unwrap();
            if open.send(Server { stream, heard }).is_err() {
                return;
            }
            thread::spawn(move || {
                while let Ok(message) = message(&mut reader) {
                    match message[..] {
                        [3, 0, 0, 0, 0, 0, a, b, c, d] => {
                            let (width, height) =
                                (u16::from_be_bytes([a, b]), u16::from_be_bytes([c, d]));
                            let name = update(&[rect(0, 0, 0, 0, -307, b"\0\0\0\x05there")]);
                            if reader.write_all(&name).is_err() {
                                return;
                            }
                            thread::sleep(door.slow);
                            let all = plain(width, height, [1, 2, 3]);
                            let whole = update(&[rect(0, 0, width, height, 0, &all)]);
                            if reader.write_all(&whole).is_err() {
                                return;
                            }
                        }
                        // Of the encodings only what the pictures may lose is told, here the quality 4.
                        [2, ..] if message.chunks(4).any(|one| one == (-28_i32).to_be_bytes()) => {
                            drop(say.send(message));
                        }
                        [0 | 2 | 3, ..] => {}
                        _ => drop(say.send(message)),
                    }
                }
            });
        }
    });
    (port, opened)
}

fn config(port: u16) -> VncConfig {
    VncConfig {
        host: "127.0.0.1".to_owned(),
        port,
        connect_to: None,
        web_path: None,
        user: None,
        password: None,
        tls: "off".to_owned(),
        ca_file: None,
        fingerprint: None,
        shared: true,
        sign_in: "any".to_owned(),
        exposed_login: false,
        quality: None,
        connect_timeout: Interval::from_secs(10),
    }
}

fn source(port: u16) -> Vnc {
    Vnc::try_from(config(port)).unwrap()
}

fn nobody() -> Object<dyn Asker> {
    Asker::into_object(Nobody)
}

/// A session whose first news were taken, and the server's end of it.
fn opened() -> (Object<dyn DesktopSession>, Server) {
    let (port, servers) = listening(OPEN);
    let session = source(port).open().unwrap();
    let server = servers.recv_timeout(WAIT).unwrap();
    heard_of(&session, |news| !news.changed.is_empty());
    (session, server)
}

/// The news up to those that `until` holds for.
#[track_caller]
fn heard_of(
    session: &Object<dyn DesktopSession>,
    until: impl Fn(&DesktopNews) -> bool,
) -> DesktopNews {
    let end = Instant::now() + WAIT;
    while Instant::now() < end {
        let news = session.news(200).unwrap();
        if until(&news) {
            return news;
        }
    }
    panic!("nothing was told of it");
}

fn error<T>(answer: Result<T, ProviderError>) -> (Status, String) {
    match answer {
        Ok(_) => panic!("it was opened"),
        Err(why) => (why.status, why.message().to_string()),
    }
}

#[test]
fn it_is_a_desktop_as_the_contract_has_it() {
    let (port, _servers) = listening(OPEN);
    desktop(&source(port), &ContractSettings::default());
}

#[test]
fn a_change_is_told_once_and_can_be_read_in_any_format() {
    let (session, mut server) = opened();
    let data = [[10, 20, 30, 0], [40, 50, 60, 0]].concat();
    let changed = update(&[
        rect(3, 1, 2, 1, 0, &data),
        rect(5, 1, 2, 1, 1, &[0, 3, 0, 1]),
    ]);
    server.stream.write_all(&changed).unwrap();
    let news = heard_of(&session, |news| !news.changed.is_empty());
    let mut places: Vec<_> = news
        .changed
        .iter()
        .map(|each| (each.area.x, each.area.y, each.area.width, each.area.height))
        .collect();
    places.sort_unstable();
    assert_eq!(places, [(3, 1, 2, 1), (5, 1, 2, 1)]);
    let area = news.changed[0].area;

    let mut pixels = [0; 8];
    let size = session
        .read_pixels("main", Some(area), "bgra8", 8, &mut pixels)
        .unwrap();
    assert_eq!((size.width, size.height), (2, 1));
    assert_eq!(pixels, [10, 20, 30, 255, 40, 50, 60, 255]);
    let mut pixels = [0; 6];
    session.capture("main", Some(area), &mut pixels).unwrap();
    assert_eq!(pixels, [30, 20, 10, 60, 50, 40]);
    assert!(session.news(0).unwrap().is_empty());
}

#[test]
fn a_picture_read_at_once_is_waited_for() {
    let (port, _servers) = listening(Door {
        slow: Duration::from_millis(300),
        ..OPEN
    });
    let session = source(port).open().unwrap();
    let mut pixels = [9; WIDTH as usize * HEIGHT as usize * 3];
    session.capture("main", None, &mut pixels).unwrap();
    assert_eq!(pixels[..3], [3, 2, 1]);
}

#[test]
fn a_server_tells_of_its_name_locks_bell_clipboard_and_pointer() {
    let (session, mut server) = opened();
    // A pointer of 2 by 1, whose second pixel is not there; the point is its second.
    let mut pointer = [[10, 20, 30, 0], [40, 50, 60, 0]].concat();
    pointer.push(0b1000_0000);
    let mut all = update(&[
        rect(0, 0, 0, 0, -307, b"\0\0\0\x05other"),
        rect(0, 0, 0, 0, -261, &[4]),
        rect(1, 0, 2, 1, -239, &pointer),
    ]);
    all.extend([2]);
    all.extend(b"\x03\0\0\0\0\0\0\x03a\xf1o");
    server.stream.write_all(&all).unwrap();
    // The clipboard is the last of them.
    heard_of(&session, |news| news.clipboard);
    let state = session.state().unwrap();
    assert_eq!(state.name.as_deref(), Some("other"));
    let locks = state.locks.unwrap();
    assert!(locks.caps && !locks.num && !locks.scroll);
    assert_eq!(session.clipboard_text().unwrap(), "a\u{f1}o");
    let model = session.pointer_picture(&mut []).unwrap().unwrap();
    assert_eq!((model.width, model.height), (2, 1));
    assert_eq!((model.hot_x, model.hot_y), (1, 0));
    let mut picture = [9; 8];
    session.pointer_picture(&mut picture).unwrap();
    assert_eq!(picture[..4], [30, 20, 10, 255]);
    assert_eq!(picture[7], 0);

    server.stream.write_all(&[2]).unwrap();
    heard_of(&session, |news| news.bell);
}

#[test]
fn what_is_done_here_arrives_as_the_protocol_has_it() {
    let (session, server) = opened();
    let event = |kind: &str| InputModel {
        kind: kind.to_owned(),
        ..InputModel::default()
    };
    let events = vec![
        InputModel {
            x: Some(3),
            y: Some(900),
            ..event("move")
        },
        InputModel {
            button: Some("right".to_owned()),
            action: Some("press".to_owned()),
            ..event("button")
        },
        InputModel {
            dy: -1,
            ..event("scroll")
        },
        InputModel {
            button: Some("right".to_owned()),
            action: Some("release".to_owned()),
            ..event("button")
        },
        InputModel {
            keysym: Some(0xffe1),
            action: Some("press".to_owned()),
            ..event("key")
        },
        InputModel {
            key: Some("enter".to_owned()),
            ..event("key")
        },
        InputModel {
            text: Some("A\u{f1}".to_owned()),
            ..event("text")
        },
    ];
    assert_eq!(session.input(events).unwrap(), 7);
    session.set_clipboard_text("\u{f1}").unwrap();
    let far = session.set_clipboard_text("\u{4e00}").unwrap_err();
    assert_eq!(far.status, Status::GUATIAO_ERR_UNSUPPORTED);

    let expected: [&[u8]; 13] = [
        &[5, 0, 0, 3, 0, 3],
        &[5, 4, 0, 3, 0, 3],
        &[5, 12, 0, 3, 0, 3],
        &[5, 4, 0, 3, 0, 3],
        &[5, 0, 0, 3, 0, 3],
        &[4, 1, 0, 0, 0, 0, 0xff, 0xe1],
        &[4, 1, 0, 0, 0, 0, 0xff, 0x0d],
        &[4, 0, 0, 0, 0, 0, 0xff, 0x0d],
        &[4, 1, 0, 0, 0, 0, 0, b'A'],
        &[4, 0, 0, 0, 0, 0, 0, b'A'],
        &[4, 1, 0, 0, 0, 0, 0, 0xf1],
        &[4, 0, 0, 0, 0, 0, 0, 0xf1],
        &[6, 0, 0, 0, 0, 0, 0, 1, 0xf1],
    ];
    for bytes in expected {
        assert_eq!(server.heard.recv_timeout(WAIT).unwrap(), bytes);
    }
}

#[test]
fn a_session_that_only_watches_sends_nothing() {
    let (port, _servers) = listening(OPEN);
    let mut request = DesktopOpen::default();
    request.view_only = true;
    let session = source(port).open_with(request, nobody()).unwrap();
    assert_eq!(session.state().unwrap().lacks, ["input", "sound"]);
    let typed = session.input(vec![InputModel {
        kind: "move".to_owned(),
        ..InputModel::default()
    }]);
    assert_eq!(error(typed).0, Status::GUATIAO_ERR_UNSUPPORTED);
    let given = session.set_clipboard_text("a");
    assert_eq!(error(given).0, Status::GUATIAO_ERR_UNSUPPORTED);
}

#[test]
fn sound_is_sent_while_somebody_listens() {
    let (session, mut server) = opened();
    let lacks = |session: &Object<dyn DesktopSession>| session.state().unwrap().lacks;
    assert_eq!(lacks(&session), ["sound"]);
    let none = error(session.sound(SoundWanted::default()));
    assert_eq!(none.0, Status::GUATIAO_ERR_UNSUPPORTED);

    // The server says that it has sound, which begins and is stopped at once.
    let has = update(&[rect(0, 0, 0, 0, -259, &[])]);
    server.stream.write_all(&has).unwrap();
    heard_of(&session, |news| news.state);
    assert!(lacks(&session).is_empty());
    let hears = |server: &Server| server.heard.recv_timeout(WAIT).unwrap();
    // Signed samples of 16 bits, two channels, 48000 a second.
    let format = [255, 1, 0, 2, 3, 2, 0, 0, 0xbb, 0x80];
    let (start, stop) = ([255, 1, 0, 0], [255, 1, 0, 1]);
    assert_eq!(hears(&server), format);
    assert_eq!(hears(&server), start);
    assert_eq!(hears(&server), stop);

    let one = session.sound(SoundWanted::default()).unwrap();
    assert_eq!(hears(&server), format);
    assert_eq!(hears(&server), start);
    let two = session.sound(SoundWanted::default()).unwrap();
    let samples = [255, 1, 0, 2, 0, 0, 0, 4, 1, 2, 3, 4];
    server.stream.write_all(&[255, 1, 0, 1]).unwrap();
    server.stream.write_all(&samples).unwrap();
    for each in [&one, &two] {
        let heard = each.read(5000).unwrap();
        assert_eq!(heard.packets[0].data.0, [1, 2, 3, 4]);
        assert_eq!(heard.packets[0].frames, 1);
    }
    // Only the last one to leave stops it.
    drop(one);
    assert!(
        server
            .heard
            .recv_timeout(Duration::from_millis(100))
            .is_err()
    );
    drop(two);
    assert_eq!(hears(&server), stop);

    let last = session.sound(SoundWanted::default()).unwrap();
    server.stream.shutdown(std::net::Shutdown::Both).unwrap();
    assert!(last.read(5000).unwrap().ended.is_some());
    heard_of(&session, |news| news.ended.is_some());
    assert!(session.sound(SoundWanted::default()).is_err());
}

#[test]
fn a_size_is_asked_for_and_the_answer_is_told() {
    let (session, mut server) = opened();
    assert_eq!(session.resize("main", 8, 4).unwrap(), "done");
    let (status, _) = error(session.resize("main", 16, 9));
    assert_eq!(status, Status::GUATIAO_ERR_UNSUPPORTED);
    // A server that can do it says so with the screens it has: one, of 8 by 4 at the corner.
    let screen = [1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 8, 0, 4, 0, 0, 0, 0];
    let mut told = update(&[rect(0, 0, 8, 4, -308, &screen)]);
    told.push(2);
    server.stream.write_all(&told).unwrap();
    heard_of(&session, |news| news.bell);
    assert_eq!(session.resize("main", 16, 9).unwrap(), "later");
    let asked = server.heard.recv_timeout(WAIT).unwrap();
    assert_eq!(asked[..8], [251, 0, 0, 16, 0, 9, 1, 0]);
    // One screen of 16 by 9 at the corner.
    assert_eq!(asked[12..20], [0, 0, 0, 0, 0, 16, 0, 9]);

    // Refused: reason 1, the client's own wish; result 1, not allowed.
    let refused = update(&[rect(1, 1, 8, 4, -308, &screen)]);
    server.stream.write_all(&refused).unwrap();
    let news = heard_of(&session, |news| !news.notices.is_empty());
    assert_eq!(news.notices[0].code, "resize_refused");

    // And done: the new size is known, and all of it is asked for and told.
    let mut screen = screen;
    screen[13] = 16;
    screen[15] = 9;
    let done = update(&[rect(1, 0, 16, 9, -308, &screen)]);
    server.stream.write_all(&done).unwrap();
    heard_of(&session, |news| {
        news.changed
            .iter()
            .any(|each| (each.area.width, each.area.height) == (16, 9))
    });
    let mut corner = [0; 3];
    let area = bohio_api::model::RectModel {
        x: 15,
        y: 8,
        width: 1,
        height: 1,
    };
    session.capture("main", Some(area), &mut corner).unwrap();
    assert_eq!(corner, [3, 2, 1], "the picture is there when it is told");
}

#[test]
fn a_session_says_when_the_machine_is_gone_and_that_nothing_was_encrypted() {
    let (port, servers) = listening(OPEN);
    let session = source(port).open().unwrap();
    let news = heard_of(&session, |news| !news.notices.is_empty());
    assert_eq!(news.notices[0].code, "not_encrypted");
    let server = servers.recv_timeout(WAIT).unwrap();
    server.stream.shutdown(std::net::Shutdown::Both).unwrap();
    let news = heard_of(&session, |news| news.ended.is_some());
    assert_eq!(news.ended.unwrap().why, "lost");
    assert!(session.news(0).unwrap().ended.is_some());
}

fn with_password(refusals: usize) -> (u16, Receiver<Server>) {
    listening(Door {
        security: 2,
        refusals,
        ..OPEN
    })
}

#[test]
fn a_password_is_asked_for_again_after_a_wrong_one() {
    let (port, _servers) = with_password(1);
    let (asker, questions) = FakeAsker::answering("ana", |_| {
        FakeAnswer::Fills(vec![("password", "x".to_owned())])
    });
    source(port)
        .open_with(DesktopOpen::default(), asker)
        .unwrap();
    let asked = questions.asked();
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[0].kind, "password");
    assert_eq!(
        asked[0].machine.as_deref(),
        Some(&*format!("127.0.0.1:{port}"))
    );
    assert_eq!((asked[0].again, asked[1].again), (false, true));
}

fn certificates(port: u16, tls: &str, fingerprint: Option<&str>) -> Vnc {
    Vnc::try_from(VncConfig {
        tls: tls.to_owned(),
        fingerprint: fingerprint.map(str::to_owned),
        ..config(port)
    })
    .unwrap()
}

#[test]
fn a_certificate_nobody_vouches_for_is_asked_about() {
    let (port, fingerprint, _) = certified();
    let (asker, questions) = FakeAsker::answering("ana", |_| FakeAnswer::Trusts);
    let session = certificates(port, "auto", None)
        .open_with(DesktopOpen::default(), asker)
        .unwrap();
    let asked = questions.asked();
    assert_eq!(asked.len(), 1);
    let identity = asked[0].identity.as_ref().unwrap();
    assert_eq!(identity.algorithm, "x509");
    assert_eq!(identity.fingerprint, fingerprint);
    assert_eq!(
        asked[0].detail.as_deref(),
        Some("No known authority vouches for it")
    );
    let mut pixels = [9; WIDTH as usize * HEIGHT as usize * 3];
    session.capture("main", None, &mut pixels).unwrap();
    assert_eq!(pixels[..3], [3, 2, 1]);
    assert!(
        session.news(0).unwrap().notices.is_empty(),
        "it is encrypted"
    );
}

/// A web server with a certificate of its own, or none, whose WebSocket at `/screen?of=1` is a VNC server that lets everybody in.
fn on_the_web(certificate: bool) -> (u16, String) {
    fn serve<S: Read + Write>(stream: S) {
        type Shown = Result<Response, ErrorResponse>;
        let look = |request: &Request, mut answer: Response| -> Shown {
            if request.uri() != "/screen?of=1" {
                let mut none = ErrorResponse::new(None);
                *none.status_mut() = StatusCode::NOT_FOUND;
                return Err(none);
            }
            let kind = request.headers()["sec-websocket-protocol"].clone();
            assert_eq!(kind, "binary");
            answer.headers_mut().insert("sec-websocket-protocol", kind);
            Ok(answer)
        };
        let Ok(socket) = tungstenite::accept_hdr(stream, look) else {
            return;
        };
        let mut inside = Inside(socket, Vec::new());
        let greeted = (|| {
            inside.write_all(b"RFB 003.008\n")?;
            inside.read_exact(&mut [0; 12])?;
            inside.write_all(&[1, 1])?;
            inside.read_exact(&mut [0])?;
            shown_inside(&mut inside)
        })();
        drop(greeted);
    }
    let (config, fingerprint) = own_certificate();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { return };
            if certificate {
                let link = rustls::ServerConnection::new(Arc::clone(&config)).unwrap();
                serve(rustls::StreamOwned::new(link, stream));
            } else {
                serve(stream);
            }
        }
    });
    (port, fingerprint)
}

/// The bytes in a WebSocket's messages.
struct Inside<S>(tungstenite::WebSocket<S>, Vec<u8>);

impl<S: Read + Write> Read for Inside<S> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        while self.1.is_empty() {
            let message = self.0.read().map_err(std::io::Error::other)?;
            self.1 = message.into_data().to_vec();
        }
        let count = buffer.len().min(self.1.len());
        buffer[..count].copy_from_slice(&self.1[..count]);
        self.1.drain(..count);
        Ok(count)
    }
}

impl<S: Read + Write> Write for Inside<S> {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        let message = tungstenite::Message::binary(data.to_vec());
        self.0.send(message).map_err(std::io::Error::other)?;
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn through_the_web(port: u16, tls: &str, path: &str) -> Vnc {
    Vnc::try_from(VncConfig {
        tls: tls.to_owned(),
        web_path: Some(path.to_owned()),
        ..config(port)
    })
    .unwrap()
}

#[test]
fn a_screen_comes_through_a_websocket_whose_certificate_is_asked_about() {
    let (port, fingerprint) = on_the_web(true);
    let (asker, questions) = FakeAsker::answering("ana", |_| FakeAnswer::Trusts);
    let session = through_the_web(port, "auto", "/screen?of=1")
        .open_with(DesktopOpen::default(), asker)
        .unwrap();
    let asked = questions.asked();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].identity.as_ref().unwrap().fingerprint, fingerprint);
    let mut pixels = [9; WIDTH as usize * HEIGHT as usize * 3];
    session.capture("main", None, &mut pixels).unwrap();
    assert_eq!(pixels[..3], [3, 2, 1]);
    assert!(session.news(0).unwrap().notices.is_empty(), "encrypted");
    drop(session);

    let (status, words) = error(through_the_web(port, "auto", "/screen?of=1").open());
    assert_eq!(status, Status::GUATIAO_ERR_REFUSED);
    assert!(words.contains(&fingerprint), "{words}");
}

#[test]
fn a_websocket_without_encryption_says_so_and_a_wrong_path_is_told() {
    let (port, _) = on_the_web(false);
    let session = through_the_web(port, "off", "/screen?of=1").open().unwrap();
    assert_eq!(session.news(0).unwrap().notices[0].code, "not_encrypted");
    drop(session);
    let (_, words) = error(through_the_web(port, "off", "/other?ticket=abc").open());
    assert!(words.contains("404") && !words.contains("abc"), "{words}");
}

#[test]
fn a_certificate_that_is_refused_is_not_done_without() {
    let (port, fingerprint, came) = certified();
    let (status, words) = error(certificates(port, "auto", None).open());
    assert_eq!(status, Status::GUATIAO_ERR_REFUSED);
    assert!(words.contains(&fingerprint), "{words}");
    let other = format!("sha256:{}", "ab".repeat(32));
    let (status, words) = error(certificates(port, "auto", Some(&other)).open());
    assert_eq!(status, Status::GUATIAO_ERR_REFUSED);
    assert!(words.contains("not the machine"), "{words}");
    assert_eq!(came.load(Ordering::SeqCst), 2);

    certificates(port, "auto", Some(&fingerprint))
        .open()
        .unwrap();
}

/// A server whose encryption has no certificate, and that takes a VNC password without it.
fn anonymous() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            // 258: encrypted without a certificate, with a VNC password inside.
            if vencrypt(&mut stream, 258).is_ok() {
                continue;
            }
            let _ = stream.write_all(&[7; 16]);
            if read::<16>(&mut stream).is_ok() {
                let _ = shown_inside(&mut stream);
            }
        }
    });
    port
}

#[test]
fn a_server_without_a_certificate_is_opened_and_says_that_it_is_not_encrypted() {
    let port = anonymous();
    let (asker, questions) = FakeAsker::answering("ana", |_| {
        FakeAnswer::Fills(vec![("password", "x".to_owned())])
    });
    let session = certificates(port, "auto", None)
        .open_with(DesktopOpen::default(), asker)
        .unwrap();
    assert_eq!(questions.kinds(), ["password"]);
    let news = heard_of(&session, |news| !news.notices.is_empty());
    assert_eq!(news.notices[0].code, "not_encrypted");

    // The server takes one at a time.
    drop(session);
    let (status, words) = error(certificates(port, "system", None).open());
    assert_eq!(status, Status::GUATIAO_ERR_GONE);
    assert!(words.contains("anonymous"), "{words}");
}

#[test]
fn a_machine_known_by_a_key_gets_no_password_when_it_shows_none() {
    let known = format!("sha256:{}", "ab".repeat(32));
    for port in [with_password(0).0, listening(OPEN).0, anonymous()] {
        for tls in ["auto", "off"] {
            let (asker, questions) = FakeAsker::answering("ana", |_| {
                FakeAnswer::Fills(vec![("password", "x".to_owned())])
            });
            let vnc = certificates(port, tls, Some(&known));
            let (status, words) = error(vnc.open_with(DesktopOpen::default(), asker));
            assert_eq!(status, Status::GUATIAO_ERR_REFUSED);
            assert!(words.contains("showed none"), "{words}");
            assert!(questions.asked().is_empty());
        }
    }
}

#[test]
fn an_opening_gives_up_after_three_wrong_passwords() {
    let (port, _servers) = with_password(9);
    let (asker, questions) = FakeAsker::answering("ana", |_| {
        FakeAnswer::Fills(vec![("password", "secreto".to_owned())])
    });
    let (status, words) = error(source(port).open_with(DesktopOpen::default(), asker));
    assert_eq!(status, Status::GUATIAO_ERR_REFUSED);
    assert!(words.contains("refused the login: no"), "{words}");
    assert!(!words.contains("secreto"));
    assert_eq!(questions.asked().len(), 3);
}

#[test]
fn a_password_nobody_gives_is_a_refusal() {
    let (port, _servers) = with_password(0);
    let (status, words) = error(source(port).open());
    assert_eq!(status, Status::GUATIAO_ERR_REFUSED);
    assert!(words.contains("wants a password"), "{words}");
}

fn knowing(port: u16) -> Vnc {
    let mut config = config(port);
    config.password = Some(Secret::new("secreto".to_owned()));
    Vnc::try_from(config).unwrap()
}

#[test]
fn a_password_of_the_settings_lets_in_without_anybody_to_ask() {
    let (port, _servers) = with_password(0);
    knowing(port).open().unwrap();
}

#[test]
fn a_server_may_send_less_than_every_pixel_where_that_is_set() {
    let (port, servers) = listening(OPEN);
    let mut worse = config(port);
    worse.quality = Some(4);
    let _session = Vnc::try_from(worse).unwrap().open().unwrap();
    let server = servers.recv_timeout(WAIT).unwrap();
    assert_eq!(server.heard.recv_timeout(WAIT).unwrap()[0], 2);

    let mut wrong = config(port);
    wrong.quality = Some(10);
    assert!(Vnc::try_from(wrong).is_err());
}

#[test]
fn a_server_that_takes_no_account_is_left_alone_where_one_is_to_sign_in() {
    let (port, _servers) = with_password(0);
    let mut account = config(port);
    account.sign_in = "account".to_owned();
    assert!(Vnc::try_from(account).unwrap().open().is_err());
    let mut password = config(port);
    password.sign_in = "password".to_owned();
    password.password = Some(Secret::new("secreto".to_owned()));
    Vnc::try_from(password).unwrap().open().unwrap();

    let mut wrong = config(port);
    wrong.sign_in = "key".to_owned();
    assert!(Vnc::try_from(wrong).is_err());
}

#[test]
fn a_password_of_the_settings_is_tried_once() {
    let (port, _servers) = with_password(1);
    let (status, words) = error(knowing(port).open());
    assert_eq!(status, Status::GUATIAO_ERR_REFUSED);
    assert!(words.contains("refused the login"), "{words}");
    assert!(!words.contains("secreto"), "{words}");

    let (port, _servers) = with_password(1);
    let (asker, questions) = FakeAsker::answering("ana", |_| {
        FakeAnswer::Fills(vec![("password", "x".to_owned())])
    });
    let session = knowing(port).open_with(DesktopOpen::default(), asker);
    session.unwrap();
    let asked = questions.asked();
    assert_eq!(asked.len(), 1);
    assert!(asked[0].again);
}

#[test]
fn the_time_a_question_stands_does_not_count() {
    let (port, _servers) = with_password(0);
    let (asker, _) = FakeAsker::answering("ana", |_| {
        thread::sleep(Duration::from_millis(900));
        FakeAnswer::Fills(vec![("password", "x".to_owned())])
    });
    let mut config = config(port);
    config.connect_timeout = Interval::from_millis(600);
    Vnc::try_from(config)
        .unwrap()
        .open_with(DesktopOpen::default(), asker)
        .unwrap();
}

#[test]
fn a_machine_that_says_nothing_is_given_up() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut config = config(listener.local_addr().unwrap().port());
    config.connect_timeout = Interval::from_millis(300);
    let (status, words) = error(Vnc::try_from(config).unwrap().open());
    assert_eq!(status, Status::GUATIAO_ERR_GONE);
    assert!(words.contains("in time"), "{words}");
}

#[test]
fn settings_that_make_no_sense_are_refused() {
    let wrong: [fn(&mut VncConfig); 7] = [
        |config| config.host.clear(),
        |config| config.port = 0,
        |config| config.tls = "maybe".to_owned(),
        |config| config.tls = "ca".to_owned(),
        |config| config.ca_file = Some("there.pem".to_owned()),
        |config| config.fingerprint = Some("sha256:12".to_owned()),
        |config| {
            config.tls = "insecure".to_owned();
            config.fingerprint = Some(format!("sha256:{}", "ab".repeat(32)));
        },
    ];
    for change in wrong {
        let mut config = config(5900);
        change(&mut config);
        let why = Vnc::try_from(config).err().unwrap();
        assert_eq!(why.status, Status::GUATIAO_ERR_BAD_VALUE);
    }
}

/// A look at a real server, `VNC_HOST` at `VNC_PORT`, with `VNC_PASSWORD`. Its picture goes to the file `VNC_PICTURE`, as a
/// PPM. With `VNC_ECHO`, whatever is put on its clipboard has to come back with that in front.
#[test]
#[ignore = "it needs a server"]
fn a_real_server_shows_its_desktop() {
    let from = |name: &str| std::env::var(name).ok().filter(|text| !text.is_empty());
    let port = from("VNC_PORT").map_or(5900, |port| port.parse().unwrap());
    let password = from("VNC_PASSWORD").unwrap_or_default();
    let (asker, questions) = FakeAsker::answering("ana", move |question| {
        if question.identity.is_some() {
            FakeAnswer::Trusts
        } else {
            FakeAnswer::Fills(vec![("password", password.clone())])
        }
    });
    let source = Vnc::try_from(VncConfig {
        host: from("VNC_HOST").expect("VNC_HOST names it"),
        tls: "auto".to_owned(),
        ..config(port)
    });
    let session = source
        .unwrap()
        .open_with(DesktopOpen::default(), asker)
        .unwrap();
    for question in questions.asked() {
        println!("asked: {} {:?}", question.title, question.detail);
    }
    let news = heard_of(&session, |news| !news.changed.is_empty());
    println!("told: {:?}", news.notices);
    let state = session.state().unwrap();
    let (width, height) = (state.displays[0].width, state.displays[0].height);
    println!("{:?} is {width} by {height}", state.name);
    let mut pixels = vec![0; usize::try_from(width * height * 3).unwrap()];
    session.capture("main", None, &mut pixels).unwrap();
    if let Some(file) = from("VNC_PICTURE") {
        let mut all = format!("P6 {width} {height} 255\n").into_bytes();
        all.extend(&pixels);
        std::fs::write(file, all).unwrap();
    }
    if let Some(echo) = from("VNC_ECHO") {
        let text = "\u{4e00} caf\u{e9}\nnext";
        session.set_clipboard_text(text).unwrap();
        heard_of(&session, |news| news.clipboard);
        assert_eq!(session.clipboard_text().unwrap(), format!("{echo}{text}"));
    }
    println!(
        "resize: {:?}",
        session
            .resize("main", width + 8, height)
            .map_err(|why| why.message().to_string())
    );
}
