// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What the source does about signing in, against a server on 127.0.0.1 that speaks only the two exchanges a sign-in
//! is made of (negotiate and session setup). Nothing here serves a share.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use bohio_api::guatiao::Secret;
use bohio_api::model::SourceInfo;
use bohio_api::{FilesSource, Interval};
use bohio_smb::{Smb, SmbSettings};
use smb2::msg::header::{ErrorResponse, Header};
use smb2::msg::negotiate::NegotiateResponse;
use smb2::msg::session_setup::{SessionFlags, SessionSetupRequest, SessionSetupResponse};
use smb2::pack::{Guid, Pack, ReadCursor, Unpack, WriteCursor};
use smb2::types::flags::{Capabilities, HeaderFlags, SecurityMode};
use smb2::types::status::NtStatus;
use smb2::types::{Command, Dialect, SessionId};

const PASSWORD: &str = "not-a-real-password";

/// What the server does with the message that carries the password's proof.
#[derive(Clone, Copy)]
enum Answer {
    Refuses,
    OffersGuest,
    HangsUp,
}

#[derive(Default)]
struct Counts {
    connections: AtomicUsize,
    session_setups: AtomicUsize,
    proofs: AtomicUsize,
}

struct Server {
    port: u16,
    counts: Arc<Counts>,
}

fn server(dialect: Dialect, answer: Answer) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let counts = Arc::new(Counts::default());
    let seen = Arc::clone(&counts);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            seen.connections.fetch_add(1, Ordering::SeqCst);
            let seen = Arc::clone(&seen);
            std::thread::spawn(move || serve(stream, dialect, answer, &seen));
        }
    });
    Server { port, counts }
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

fn serve(mut stream: TcpStream, dialect: Dialect, answer: Answer, counts: &Counts) {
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
                    dialect_revision: dialect,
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
                counts.session_setups.fetch_add(1, Ordering::SeqCst);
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
                counts.proofs.fetch_add(1, Ordering::SeqCst);
                match answer {
                    Answer::Refuses => send(
                        &mut stream,
                        &header,
                        NtStatus::LOGON_FAILURE,
                        &ErrorResponse {
                            error_context_count: 0,
                            error_data: Vec::new(),
                        },
                    ),
                    Answer::OffersGuest => send(
                        &mut stream,
                        &header,
                        NtStatus::SUCCESS,
                        &SessionSetupResponse {
                            session_flags: SessionFlags(SessionFlags::IS_GUEST),
                            security_buffer: Vec::new(),
                        },
                    ),
                    Answer::HangsUp => return,
                }
            }
            other => panic!("the source sent {other:?} with no session"),
        }
    }
}

fn source(server: &Server, edit: impl FnOnce(&mut SmbSettings)) -> Smb {
    let mut settings = SmbSettings::new("127.0.0.1", "media", "someone");
    settings.port = u64::from(server.port);
    settings.password = Some(Secret::new(PASSWORD.to_owned()));
    // Nothing is held back by the wait, so only the source's own memory of a refusal stops a second try.
    settings.reconnect_after = Interval::from_secs(0);
    edit(&mut settings);
    Smb::try_from(settings).unwrap()
}

fn reason(source: &Smb) -> String {
    let info: SourceInfo = source.describe().unwrap();
    assert!(!info.available, "{info:?}");
    let reason = info.reason.unwrap_or_default();
    assert!(!reason.contains(PASSWORD), "{reason}");
    reason
}

#[test]
fn a_refused_sign_in_is_sent_once_however_often_the_source_is_used() {
    let server = server(Dialect::Smb2_1, Answer::Refuses);
    let source = source(&server, |_| {});
    assert_eq!(server.counts.connections.load(Ordering::SeqCst), 0);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| reason(&source));
        }
    });
    assert!(source.open_dir("/").is_err());
    let reason = reason(&source);
    assert!(reason.contains("STATUS_LOGON_FAILURE"), "{reason}");
    assert!(reason.contains("not tried again"), "{reason}");
    assert_eq!(server.counts.connections.load(Ordering::SeqCst), 1);
    assert_eq!(server.counts.proofs.load(Ordering::SeqCst), 1);
}

#[test]
fn a_guest_session_in_place_of_the_account_is_refused_and_not_asked_for_again() {
    let server = server(Dialect::Smb2_1, Answer::OffersGuest);
    let source = source(&server, |_| {});
    let first = reason(&source);
    assert!(first.to_lowercase().contains("guest"), "{first}");
    assert!(source.open_dir("/").is_err());
    assert_eq!(reason(&source), first);
    assert_eq!(server.counts.proofs.load(Ordering::SeqCst), 1);
}

#[test]
fn a_connection_that_ends_while_signing_in_is_made_again_at_the_next_use() {
    let server = server(Dialect::Smb2_1, Answer::HangsUp);
    let source = source(&server, |_| {});
    reason(&source);
    reason(&source);
    assert_eq!(server.counts.connections.load(Ordering::SeqCst), 2);
}

#[test]
fn encryption_required_of_an_smb_2_server_signs_nothing_in() {
    let server = server(Dialect::Smb2_1, Answer::Refuses);
    let source = source(&server, |settings| settings.require_encryption = true);
    let reason = reason(&source);
    assert!(reason.contains("has no encryption"), "{reason}");
    assert_eq!(server.counts.session_setups.load(Ordering::SeqCst), 0);
}
