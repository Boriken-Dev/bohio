//! Serial lines behind a server in the test's own process. What crosses is compared with the bytes RFC 2217 gives, not with
//! what the provider's own libraries write.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread;
use std::time::{Duration, Instant};

use bohio_api::guatiao::Status;
use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::model::{ProgramSpec, TerminalOpen};
use bohio_api::{Interval, Terminal, TerminalSource};
use bohio_telnet::{Rfc2217, Rfc2217Config, SerialTcp, SerialTcpConfig};

/// WILL line settings, WILL and DO eight bits, WILL and DO go-ahead suppressed.
const OFFERS: &[u8] = &[
    255, 251, 44, 255, 251, 0, 255, 253, 0, 255, 251, 3, 255, 253, 3,
];

/// 9600 baud, 7 bits, even, 2 stop bits, RTS/CTS.
const ASKED: &[u8] = &[
    255, 250, 44, 1, 0, 0, 0x25, 0x80, 255, 240, // baud rate
    255, 250, 44, 2, 7, 255, 240, // data bits
    255, 250, 44, 3, 3, 255, 240, // parity
    255, 250, 44, 4, 2, 255, 240, // stop bits
    255, 250, 44, 5, 3, 255, 240, // flow control
];

/// The server has it all as it was asked for.
const AGREED: &[u8] = &[
    255, 250, 44, 101, 0, 0, 0x25, 0x80, 255, 240, //
    255, 250, 44, 102, 7, 255, 240, //
    255, 250, 44, 103, 3, 255, 240, //
    255, 250, 44, 104, 2, 255, 240, //
    255, 250, 44, 105, 3, 255, 240,
];

/// DO line settings.
const DO: &[u8] = &[255, 253, 44];

fn config(port: u16) -> Rfc2217Config {
    Rfc2217Config {
        host: "127.0.0.1".to_owned(),
        port,
        connect_to: None,
        baud_rate: 9600,
        data_bits: 7,
        parity: "even".to_owned(),
        stop_bits: 2,
        flow_control: "hardware".to_owned(),
        settle_timeout: Interval::from_secs(10),
        connect_timeout: Interval::from_secs(5),
        write_stall: Interval::from_secs(5),
    }
}

type Opened = Result<Object<dyn Terminal>, ProviderError>;

/// Opens a line whose server does as `serve` says, once it has heard what it is offered.
fn opened(
    change: impl FnOnce(&mut Rfc2217Config),
    serve: impl FnOnce(&mut TcpStream) + Send + 'static,
) -> (Opened, TcpStream) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut config = config(listener.local_addr().unwrap().port());
    change(&mut config);
    let server = thread::spawn(move || {
        let (mut server, _) = listener.accept().unwrap();
        let limit = Some(Duration::from_secs(10));
        server.set_read_timeout(limit).unwrap();
        expect(&mut server, OFFERS);
        serve(&mut server);
        server
    });
    let source = Rfc2217::try_from(config).unwrap();
    let terminal = source.open(TerminalOpen::default());
    (terminal, server.join().unwrap())
}

/// The next bytes the server hears are `bytes`.
#[track_caller]
fn expect(server: &mut TcpStream, bytes: &[u8]) {
    let mut heard = vec![0; bytes.len()];
    server.read_exact(&mut heard).unwrap();
    assert_eq!(heard, bytes);
}

fn printed(terminal: &Object<dyn Terminal>, count: usize) -> Vec<u8> {
    let end = Instant::now() + Duration::from_secs(10);
    let mut all = Vec::new();
    let mut buffer = [0; 64];
    while all.len() < count && Instant::now() < end {
        let taken = terminal.read(&mut buffer, 100).unwrap();
        let taken = usize::try_from(taken).expect("it goes on");
        all.extend_from_slice(&buffer[..taken]);
    }
    all
}

/// What the person is told now.
fn told(terminal: &Object<dyn Terminal>) -> Vec<String> {
    let notices = terminal.notices().unwrap();
    notices.into_iter().map(|notice| notice.text).collect()
}

#[test]
fn a_server_is_asked_for_the_line_and_every_byte_is_sent_as_it_is() {
    let (terminal, mut server) = opened(
        |_| {},
        |server| {
            server.write_all(DO).unwrap();
            expect(server, ASKED);
            // What the line prints meanwhile is kept, and an answer may come in two pieces.
            server.write_all(b"boot ").unwrap();
            let (first, rest) = AGREED.split_at(12);
            server.write_all(first).unwrap();
            thread::sleep(Duration::from_millis(50));
            server.write_all(rest).unwrap();
            server.write_all(b"a\xff\xffb").unwrap();
        },
    );
    let terminal = terminal.unwrap();
    assert_eq!(printed(&terminal, 8), b"boot a\xffb");
    assert_eq!(told(&terminal), [""; 0]);
    // No zero after a Return, which a line would take for a byte of its own.
    terminal.write(b"ls\r\xff\n").unwrap();
    expect(&mut server, b"ls\r\xff\xff\n");
    let size = terminal.resize(80, 24).unwrap_err();
    assert_eq!(size.status, Status::GUATIAO_ERR_UNSUPPORTED);
}

#[test]
fn a_line_that_is_set_in_another_way_opens_and_says_so_once() {
    let (terminal, mut server) = opened(
        |_| {},
        |server| {
            server.write_all(DO).unwrap();
            expect(server, ASKED);
            server.write_all(AGREED).unwrap();
            // Then it finds that it cannot: 115200 baud, no parity.
            let other = [
                255, 250, 44, 101, 0, 1, 0xC2, 0, 255, 240, 255, 250, 44, 103, 1, 255, 240, b'x',
            ];
            server.write_all(&other).unwrap();
        },
    );
    let terminal = terminal.unwrap();
    assert_eq!(printed(&terminal, 1), b"x");
    let words = told(&terminal);
    assert_eq!(words.len(), 1, "{words:?}");
    assert!(
        words[0]
            .ends_with("has the line with baud_rate 115200 and not 9600, parity none and not even"),
        "{words:?}"
    );
    assert_eq!(told(&terminal), [""; 0]);
    // The line's own state is no setting: carrier detect is on.
    server
        .write_all(&[255, 250, 44, 107, 128, 255, 240, b'y'])
        .unwrap();
    assert_eq!(printed(&terminal, 1), b"y");
    assert_eq!(told(&terminal), [""; 0]);
}

#[test]
fn a_server_that_answers_for_part_of_it_is_waited_for_and_then_opened() {
    let start = Instant::now();
    let (terminal, _server) = opened(
        |config| config.settle_timeout = Interval::from_millis(400),
        |server| {
            server.write_all(DO).unwrap();
            expect(server, ASKED);
            // Everything but the flow control.
            server.write_all(&AGREED[..AGREED.len() - 7]).unwrap();
        },
    );
    assert!(start.elapsed() >= Duration::from_millis(300));
    let words = told(&terminal.unwrap());
    assert_eq!(words.len(), 1, "{words:?}");
    assert!(words[0].ends_with("does not say how it set flow_control"));

    // It is not waited for when none was asked for.
    let start = Instant::now();
    let (terminal, _server) = opened(
        |config| config.flow_control = "none".to_owned(),
        |server| {
            server.write_all(DO).unwrap();
            let last = ASKED.len() - 3;
            expect(server, &ASKED[..last]);
            expect(server, &[1, 255, 240]);
            server.write_all(&AGREED[..AGREED.len() - 7]).unwrap();
        },
    );
    assert_eq!(told(&terminal.unwrap()), [""; 0]);
    assert!(start.elapsed() < Duration::from_secs(5));
}

#[test]
fn a_server_that_takes_no_settings_is_refused() {
    let start = Instant::now();
    // DONT line settings.
    let (refused, _server) = opened(|_| {}, |server| server.write_all(&[255, 254, 44]).unwrap());
    let why = refused.err().unwrap();
    assert_eq!(why.status, Status::GUATIAO_ERR_UNSUPPORTED);
    assert!(why.message().contains("RFC 2217"), "{why}");
    assert!(start.elapsed() < Duration::from_secs(5));

    // One that passes the bytes on hears no question.
    let (silent, _server) = opened(
        |config| config.settle_timeout = Interval::from_millis(300),
        |server| server.write_all(b"login: ").unwrap(),
    );
    let why = silent.err().unwrap();
    assert_eq!(why.status, Status::GUATIAO_ERR_UNSUPPORTED);

    let (gone, server) = opened(
        |_| {},
        |server| {
            server.write_all(b"Port already in use\x07\r\n").unwrap();
            server.shutdown(std::net::Shutdown::Both).unwrap();
        },
    );
    drop(server);
    let why = gone.err().unwrap();
    assert_eq!(why.status, Status::GUATIAO_ERR_GONE);
    assert!(
        why.message().ends_with("It says: Port already in use"),
        "{why}"
    );
}

#[test]
fn a_raw_line_passes_every_byte_and_nothing_else() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let source = SerialTcp::try_from(SerialTcpConfig {
        host: "127.0.0.1".to_owned(),
        port: listener.local_addr().unwrap().port(),
        connect_to: None,
        connect_timeout: Interval::from_secs(5),
        write_stall: Interval::from_secs(5),
    })
    .unwrap();
    let terminal = source.open(TerminalOpen::default()).unwrap();
    let (mut server, _) = listener.accept().unwrap();
    server
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let all: Vec<u8> = (0..=255).collect();
    terminal.write(&all).unwrap();
    expect(&mut server, &all);
    // DO echo, as telnet has it, is three bytes of the line here.
    server.write_all(&[255, 253, 1, 255, 255, 13]).unwrap();
    assert_eq!(printed(&terminal, 6), [255, 253, 1, 255, 255, 13]);
    assert_eq!(told(&terminal), [""; 0]);
    drop(server);
    assert_eq!(terminal.read(&mut [0; 8], 5_000).unwrap(), -1);
}

#[test]
fn what_a_line_cannot_have_is_refused_by_name() {
    let refused = |change: fn(&mut Rfc2217Config)| {
        let mut config = config(2217);
        change(&mut config);
        let refused = Rfc2217::try_from(config).err().unwrap();
        refused.message().to_string()
    };
    assert!(refused(|config| config.host.clear()).contains("host"));
    assert!(refused(|config| config.baud_rate = 0).contains("baud_rate"));
    assert!(refused(|config| config.data_bits = 9).contains("data_bits"));
    assert!(refused(|config| config.parity = "odder".to_owned()).contains("parity"));
    assert!(refused(|config| config.stop_bits = 3).contains("stop_bits"));
    assert!(refused(|config| config.flow_control = "some".to_owned()).contains("flow_control"));
    assert!(refused(|config| config.settle_timeout = Interval::from_secs(0)).contains("settle"));
    let program = TerminalOpen {
        program: Some(ProgramSpec::default()),
        ..TerminalOpen::default()
    };
    let source = Rfc2217::try_from(config(2217)).unwrap();
    let why = source.open(program).err().unwrap();
    assert_eq!(why.status, Status::GUATIAO_ERR_BAD_VALUE);
}
