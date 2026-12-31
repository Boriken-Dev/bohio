//! The provider against a machine in the test's own process. What crosses is compared with the bytes the RFCs give, not
//! with what the provider's own library writes.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use bohio_api::guatiao::Status;
use bohio_api::guatiao::library::Object;
use bohio_api::model::{EnvVar, ProgramSpec, TerminalOpen};
use bohio_api::{Interval, Terminal, TerminalSource};
use bohio_telnet::{Telnet, TelnetConfig};

/// WILL and DO go-ahead suppressed, DO echo, WILL terminal type, WILL size.
const OFFERS: &[u8] = &[
    255, 251, 3, 255, 253, 3, 255, 253, 1, 255, 251, 24, 255, 251, 31,
];

fn config(port: u16) -> TelnetConfig {
    TelnetConfig {
        host: "127.0.0.1".to_owned(),
        port,
        connect_to: None,
        binary: false,
        connect_timeout: Interval::from_secs(5),
        write_stall: Interval::from_secs(5),
    }
}

/// A terminal, and the machine's end of its connection.
fn opened_with(
    change: impl FnOnce(&mut TelnetConfig),
    request: TerminalOpen,
) -> (Object<dyn Terminal>, TcpStream) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut config = config(listener.local_addr().unwrap().port());
    change(&mut config);
    let source = Telnet::try_from(config).unwrap();
    let terminal = source.open(request).unwrap();
    let (mut machine, _) = listener.accept().unwrap();
    machine
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    expect(&mut machine, OFFERS);
    (terminal, machine)
}

fn opened() -> (Object<dyn Terminal>, TcpStream) {
    opened_with(|_| {}, TerminalOpen::default())
}

/// The next bytes the machine hears are `bytes`.
#[track_caller]
fn expect(machine: &mut TcpStream, bytes: &[u8]) {
    let mut heard = vec![0; bytes.len()];
    machine.read_exact(&mut heard).unwrap();
    assert_eq!(heard, bytes);
}

/// Reads until `count` bytes are there.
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

#[test]
fn connect_to_is_dialled_in_place_of_the_machine() {
    let elsewhere = |config: &mut TelnetConfig| {
        config.connect_to = Some(format!("127.0.0.1:{}", config.port));
        config.host = "machine.invalid".to_owned();
    };
    let (_terminal, _machine) = opened_with(elsewhere, TerminalOpen::default());
}

#[test]
fn the_type_and_the_size_are_told_when_the_machine_asks() {
    let request = TerminalOpen {
        env: vec![EnvVar {
            name: "TERM".to_owned(),
            value: Some("vt220".to_owned()),
        }],
        cols: 80,
        rows: 24,
        ..TerminalOpen::default()
    };
    let (terminal, mut machine) = opened_with(|_| {}, request);
    let early = terminal.resize(90, 30).unwrap_err();
    assert_eq!(early.status, Status::GUATIAO_ERR_UNSUPPORTED);

    // DO terminal type; SB terminal type SEND; DO size, cut inside the last.
    machine
        .write_all(&[255, 253, 24, 255, 250, 24, 1, 255, 240, 255])
        .unwrap();
    machine.write_all(&[253, 31]).unwrap();
    machine.write_all(b"login: ").unwrap();
    assert_eq!(printed(&terminal, 7), b"login: ");
    expect(&mut machine, b"\xff\xfa\x18\x00vt220\xff\xf0");
    // The size it was not ready for before.
    expect(&mut machine, &[255, 250, 31, 0, 90, 0, 30, 255, 240]);
    // A 255 in a size is doubled, as everywhere.
    terminal.resize(255, 50).unwrap();
    expect(&mut machine, &[255, 250, 31, 0, 255, 255, 0, 50, 255, 240]);
}

#[test]
fn an_option_nobody_has_is_refused_and_an_echo_can_stop_and_start() {
    let (terminal, mut machine) = opened();
    // DO line mode, WILL terminal speed; WILL echo confirms, WONT echo stops it, WILL starts it again.
    machine
        .write_all(&[
            255, 253, 34, 255, 251, 32, 255, 251, 1, 255, 252, 1, 255, 251, 1, b'x',
        ])
        .unwrap();
    assert_eq!(printed(&terminal, 1), b"x");
    expect(&mut machine, &[255, 252, 34, 255, 254, 32]);
    expect(&mut machine, &[255, 254, 1, 255, 253, 1]);
}

#[test]
fn a_return_and_a_255_are_sent_as_telnet_has_them() {
    let (terminal, mut machine) = opened();
    assert_eq!(terminal.write(b"ls\r\xff").unwrap(), 4);
    expect(&mut machine, b"ls\r\0\xff\xff");
    // A doubled one is one again when it arrives.
    machine.write_all(b"a\xff\xffb").unwrap();
    assert_eq!(printed(&terminal, 3), b"a\xffb");
}

#[test]
fn with_eight_bits_agreed_a_return_is_sent_as_it_is() {
    let (terminal, mut machine) =
        opened_with(|config| config.binary = true, TerminalOpen::default());
    expect(&mut machine, &[255, 251, 0, 255, 253, 0]);
    // Not before the machine agrees.
    terminal.write(b"\r").unwrap();
    expect(&mut machine, b"\r\0");
    machine.write_all(&[255, 253, 0, b'y']).unwrap();
    assert_eq!(printed(&terminal, 1), b"y");
    terminal.write(b"\rz").unwrap();
    expect(&mut machine, b"\rz");
}

#[test]
fn what_was_printed_last_is_read_before_the_end() {
    let (terminal, mut machine) = opened();
    machine.write_all(b"bye").unwrap();
    drop(machine);
    assert_eq!(printed(&terminal, 3), b"bye");
    let mut buffer = [0; 8];
    assert_eq!(terminal.read(&mut buffer, 5_000).unwrap(), -1);
    assert_eq!(terminal.read(&mut buffer, 5_000).unwrap(), -1);
}

#[test]
fn a_quiet_machine_is_waited_for_as_long_as_was_said() {
    let (terminal, _machine) = opened();
    let start = Instant::now();
    assert_eq!(terminal.read(&mut [0; 8], 250).unwrap(), 0);
    assert!(start.elapsed() >= Duration::from_millis(200));
    assert_eq!(terminal.read(&mut [0; 8], 0).unwrap(), 0);
}

#[test]
fn letting_go_ends_a_read_that_waits_and_the_connection() {
    let (terminal, mut machine) = opened();
    let terminal = Arc::new(terminal);
    let reader = thread::spawn({
        let terminal = Arc::clone(&terminal);
        move || terminal.read(&mut [0; 8], 60_000).unwrap()
    });
    thread::sleep(Duration::from_millis(200));
    let start = Instant::now();
    terminal.kill().unwrap();
    assert_eq!(reader.join().unwrap(), -1);
    assert!(start.elapsed() < Duration::from_secs(5));
    assert_eq!(
        terminal.write(b"x").unwrap_err().status,
        Status::GUATIAO_ERR_GONE
    );
    assert_eq!(machine.read(&mut [0; 8]).unwrap(), 0);
}

#[test]
fn a_machine_that_takes_nothing_is_given_up() {
    let (terminal, _machine) = opened_with(
        |config| config.write_stall = Interval::from_millis(300),
        TerminalOpen::default(),
    );
    let much = vec![b'x'; 1 << 20];
    let why = (0..64)
        .find_map(|_| terminal.write(&much).err())
        .expect("it does not take all");
    assert_eq!(why.status, Status::GUATIAO_ERR_GONE);
    assert!(why.message().contains("takes nothing"), "{why}");
    assert_eq!(terminal.read(&mut [0; 8], 1_000).unwrap(), -1);
}

#[test]
fn what_cannot_be_opened_says_why() {
    // A port that was free a moment ago.
    let free = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = free.local_addr().unwrap().port();
    drop(free);
    let source = Telnet::try_from(config(port)).unwrap();
    let nobody = source.open(TerminalOpen::default()).err().unwrap();
    assert_eq!(nobody.status, Status::GUATIAO_ERR_GONE);
    assert!(nobody.message().contains(&port.to_string()), "{nobody}");
    let program = TerminalOpen {
        program: Some(ProgramSpec::default()),
        ..TerminalOpen::default()
    };
    let refused = source.open(program).err().unwrap();
    assert_eq!(refused.status, Status::GUATIAO_ERR_BAD_VALUE);

    let refused = |change: fn(&mut TelnetConfig)| {
        let mut config = config(23);
        change(&mut config);
        let refused = Telnet::try_from(config).err().unwrap();
        refused.message().to_string()
    };
    assert!(refused(|config| config.host.clear()).contains("host"));
    assert!(refused(|config| config.port = 0).contains("port"));
    assert!(refused(|config| config.connect_timeout = Interval::from_secs(0)).contains("connect"));
    assert!(refused(|config| config.write_stall = Interval::from_secs(0)).contains("write_stall"));
}
