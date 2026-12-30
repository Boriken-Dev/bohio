// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What one source does once the machine turned its password down: servers on 127.0.0.1, an SMB one that refuses every
//! sign-in and two that only count what reaches them in the place of WinRM and RDP.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use bohio_api::guatiao::library::ProviderError;
use bohio_api::guatiao::{Map, Secret, Value};
use bohio_api::model::{ExecStart, TerminalOpen};
use bohio_api::testing::{FakeAnswer, FakeAsker};
use bohio_api::{DesktopSource, ExecSource, FilesSource, PowerSource, TerminalSource};
use bohio_nt::{Nt, NtSettings, Table};
use smb2::msg::header::{ErrorResponse, Header};
use smb2::msg::negotiate::NegotiateResponse;
use smb2::msg::session_setup::{SessionFlags, SessionSetupRequest, SessionSetupResponse};
use smb2::pack::{Guid, Pack, ReadCursor, Unpack, WriteCursor};
use smb2::types::flags::{Capabilities, HeaderFlags, SecurityMode};
use smb2::types::status::NtStatus;
use smb2::types::{Command, Dialect, SessionId};

const PASSWORD: &str = "not-a-real-password";

/// What reached a listener.
#[derive(Default)]
struct Seen {
    port: u16,
    connections: AtomicUsize,
    /// Bytes, or for the SMB server the proofs of the password.
    received: AtomicUsize,
}

fn listener(serve: fn(TcpStream, &AtomicUsize)) -> Arc<Seen> {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let seen = Arc::new(Seen {
        port: listener.local_addr().unwrap().port(),
        ..Seen::default()
    });
    let counts = Arc::clone(&seen);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            counts.connections.fetch_add(1, Ordering::SeqCst);
            let counts = Arc::clone(&counts);
            std::thread::spawn(move || serve(stream, &counts.received));
        }
    });
    seen
}

/// Takes whatever comes and answers nothing.
fn counting(mut stream: TcpStream, bytes: &AtomicUsize) {
    let mut buffer = [0; 1024];
    while let Ok(count) = stream.read(&mut buffer) {
        if count == 0 {
            break;
        }
        bytes.fetch_add(count, Ordering::SeqCst);
    }
}

/// An NTLM CHALLENGE_MESSAGE (MS-NLMP 2.2.1.2) with an empty target information list.
fn challenge() -> Vec<u8> {
    let mut message = b"NTLMSSP\0".to_vec();
    message.extend_from_slice(&2_u32.to_le_bytes());
    // Target name: none, at the end of the fixed part.
    message.extend_from_slice(&[0, 0, 0, 0, 48, 0, 0, 0]);
    // Unicode, NTLM, extended session security, target information, 128 bit, key exchange.
    message.extend_from_slice(&0x6288_8215_u32.to_le_bytes());
    message.extend_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
    message.extend_from_slice(&[0; 8]);
    message.extend_from_slice(&[4, 0, 4, 0, 48, 0, 0, 0]);
    message.extend_from_slice(&[0; 4]);
    message
}

fn send(stream: &mut TcpStream, request: &Header, status: NtStatus, body: &dyn Pack) {
    let mut header = Header::new_request(request.command);
    header.flags = HeaderFlags::new(HeaderFlags::SERVER_TO_REDIR);
    header.status = status;
    header.message_id = request.message_id;
    header.credit_charge = request.credit_charge;
    header.credits = 32;
    header.session_id = SessionId(7);
    let mut cursor = WriteCursor::new();
    header.pack(&mut cursor);
    body.pack(&mut cursor);
    let message = cursor.into_inner();
    let length = u32::try_from(message.len()).unwrap().to_be_bytes();
    let _ = stream.write_all(&length);
    let _ = stream.write_all(&message);
}

fn serve(mut stream: TcpStream, proofs: &AtomicUsize) {
    loop {
        let mut length = [0; 4];
        if stream.read_exact(&mut length).is_err() {
            return;
        }
        let mut message = vec![0; u32::from_be_bytes(length) as usize];
        if stream.read_exact(&mut message).is_err() {
            return;
        }
        let mut cursor = ReadCursor::new(&message);
        let header = Header::unpack(&mut cursor).unwrap();
        match header.command {
            Command::Negotiate => send(
                &mut stream,
                &header,
                NtStatus::SUCCESS,
                &NegotiateResponse {
                    security_mode: SecurityMode::new(SecurityMode::SIGNING_ENABLED),
                    dialect_revision: Dialect::Smb2_1,
                    server_guid: Guid::default(),
                    capabilities: Capabilities::default(),
                    max_transact_size: 65_536,
                    max_read_size: 65_536,
                    max_write_size: 65_536,
                    system_time: 0,
                    server_start_time: 0,
                    security_buffer: Vec::new(),
                    negotiate_contexts: Vec::new(),
                },
            ),
            Command::SessionSetup => {
                let request = SessionSetupRequest::unpack(&mut cursor).unwrap();
                // The NTLM message's type: 1 asks for a challenge, 3 proves the password.
                if request.security_buffer.get(8) == Some(&1) {
                    let response = SessionSetupResponse {
                        session_flags: SessionFlags(0),
                        security_buffer: challenge(),
                    };
                    send(
                        &mut stream,
                        &header,
                        NtStatus::MORE_PROCESSING_REQUIRED,
                        &response,
                    );
                    continue;
                }
                proofs.fetch_add(1, Ordering::SeqCst);
                send(
                    &mut stream,
                    &header,
                    NtStatus::LOGON_FAILURE,
                    &ErrorResponse {
                        error_context_count: 0,
                        error_data: Vec::new(),
                    },
                );
            }
            other => panic!("the source sent {other:?} with no session"),
        }
    }
}

struct Servers {
    smb: Arc<Seen>,
    winrm: Arc<Seen>,
    rdp: Arc<Seen>,
}

fn servers() -> Servers {
    Servers {
        smb: listener(serve),
        winrm: listener(counting),
        rdp: listener(counting),
    }
}

fn table<T>(pairs: &[(&str, Value)]) -> Option<Table<T>> {
    let mut keys = Map::new();
    for (key, value) in pairs {
        keys.set(key, value.clone());
    }
    Some(Table::new(keys))
}

fn settings(servers: &Servers) -> NtSettings {
    let port = |seen: &Seen| Value::from(u64::from(seen.port));
    let mut settings = NtSettings::new("127.0.0.1", "someone");
    settings.smb = table(&[
        ("port", port(&servers.smb)),
        ("share", Value::from("media")),
        // Nothing is held back by the wait, so only the memory of a refusal stops a second try.
        ("reconnect_after", Value::from("0s")),
    ]);
    settings.winrm = table(&[("port", port(&servers.winrm))]);
    settings.rdp = table(&[("port", port(&servers.rdp))]);
    settings
}

fn told<T>(result: Result<T, ProviderError>) -> String {
    let message = result.err().expect("refused").message().to_owned();
    assert!(!message.contains(PASSWORD), "{message}");
    message
}

#[test]
fn a_password_one_part_was_refused_is_not_sent_by_another() {
    let servers = servers();
    let mut settings = settings(&servers);
    settings.password = Some(Secret::new(PASSWORD.to_owned()));
    let nt = Nt::try_from(settings).unwrap();
    assert_eq!(servers.smb.connections.load(Ordering::SeqCst), 0);

    let files = FilesSource::describe(&nt).unwrap();
    assert!(!files.available, "{files:?}");
    assert_eq!(files.provider, "nt");
    assert!(files.reason.unwrap().contains("STATUS_LOGON_FAILURE"));

    for info in [
        ExecSource::describe(&nt).unwrap(),
        TerminalSource::describe(&nt).unwrap(),
        DesktopSource::describe(&nt).unwrap(),
        PowerSource::describe(&nt).unwrap(),
    ] {
        assert!(!info.available, "{info:?}");
        let reason = info.reason.unwrap();
        assert!(reason.contains("not sent again"), "{reason}");
    }
    let program = ExecStart {
        argv: vec!["whoami".to_owned()],
        ..ExecStart::default()
    };
    assert!(told(ExecSource::start(&nt, program)).contains("not sent again"));
    told(TerminalSource::open(&nt, TerminalOpen::default()));
    told(PowerSource::state(&nt));
    told(PowerSource::act(&nt, "off"));
    assert!(told(DesktopSource::open(&nt)).contains("not sent again"));
    told(FilesSource::open_dir(&nt, "/"));

    assert_eq!(servers.smb.received.load(Ordering::SeqCst), 1, "one proof");
    assert_eq!(servers.winrm.received.load(Ordering::SeqCst), 0, "no bytes");
    assert_eq!(servers.rdp.connections.load(Ordering::SeqCst), 0);
}

#[test]
fn the_owner_is_asked_once_for_every_part() {
    let servers = servers();
    let (asker, questions) = FakeAsker::answering("ana", |_| {
        FakeAnswer::Fills(vec![("password", PASSWORD.to_owned())])
    });
    let nt = Nt::attended(settings(&servers), asker).unwrap();
    // Describing asks nothing.
    assert!(FilesSource::describe(&nt).unwrap().available);
    assert!(ExecSource::describe(&nt).unwrap().available);
    assert!(questions.asked().is_empty());

    told(FilesSource::open_dir(&nt, "/"));
    told(ExecSource::start(&nt, ExecStart::default()));
    let asked = questions.asked();
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(asked[0].machine.as_deref(), Some("127.0.0.1"));
    assert_eq!(asked[0].account.as_deref(), Some("someone"));
    assert_eq!(servers.smb.received.load(Ordering::SeqCst), 1, "one proof");
    assert_eq!(servers.winrm.received.load(Ordering::SeqCst), 0, "no bytes");
}

#[test]
fn without_a_password_and_nobody_to_ask_it_is_refused_and_said() {
    let servers = servers();
    let nt = Nt::try_from(settings(&servers)).unwrap();
    for message in [
        told(FilesSource::open_dir(&nt, "/")),
        told(ExecSource::start(&nt, ExecStart::default())),
        told(TerminalSource::open(&nt, TerminalOpen::default())),
        told(DesktopSource::open(&nt)),
        told(PowerSource::state(&nt)),
    ] {
        assert!(message.contains("nobody to ask"), "{message}");
    }
    let exec = ExecSource::describe(&nt).unwrap();
    assert!(!exec.available);
    assert!(exec.reason.unwrap().contains("nobody to ask"));
    // Whoever opens a terminal or the desktop can be asked.
    let terminal = TerminalSource::describe(&nt).unwrap();
    assert!(terminal.available, "{terminal:?}");
    assert!(terminal.offers.iter().any(|word| word == "asks"));
}

#[test]
fn a_part_that_is_off_or_not_there_says_so_and_the_others_stand() {
    let servers = servers();
    let mut settings = settings(&servers);
    settings.password = Some(Secret::new(PASSWORD.to_owned()));
    settings.smb = None;
    settings.winrm = table(&[("enabled", Value::from(false))]);
    let nt = Nt::try_from(settings).unwrap();
    let files = FilesSource::describe(&nt).unwrap();
    assert!(files.reason.unwrap().contains("smb.share"));
    let power = PowerSource::describe(&nt).unwrap();
    assert!(power.reason.unwrap().contains("winrm.enabled"));
    assert!(ExecSource::start(&nt, ExecStart::default()).is_err());
    let desktop = DesktopSource::describe(&nt).unwrap();
    assert!(desktop.available, "{desktop:?}");
}
