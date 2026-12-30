// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The sign-in and the sealing against a server of this process on 127.0.0.1, which signs a client in with `sspi`'s
//! own server side.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use bohio_api::guatiao::Secret;
use bohio_api::model::ExecStart;
use bohio_api::{ExecSource, Interval};
use bohio_winrm::{Winrm, WinrmSettings};
use sspi::credssp::SspiContext;
use sspi::ntlm::NtlmConfig;
use sspi::{
    AuthIdentity, BufferType, CredentialUse, Credentials, DataRepresentation, Negotiate,
    NegotiateConfig, SecurityBuffer, SecurityStatus, ServerRequestFlags, Sspi, SspiImpl, Username,
};

const PASSWORD: &str = "the-right-one";

/// One request as the server saw it.
#[derive(Debug, Clone)]
struct Seen {
    connection: usize,
    signing: bool,
    content_type: String,
    body: Vec<u8>,
}

type Log = Arc<Mutex<Vec<Seen>>>;

/// Reads one request: its `Negotiate` token, its content type and its body.
fn request(from: &mut BufReader<TcpStream>) -> Option<(Option<Vec<u8>>, String, Vec<u8>)> {
    let (mut token, mut content_type, mut length) = (None, String::new(), None);
    loop {
        let mut line = String::new();
        if from.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(": ") {
            match name.to_ascii_lowercase().as_str() {
                "content-length" => length = value.parse().ok(),
                "content-type" => content_type = value.to_owned(),
                "authorization" => {
                    token = STANDARD.decode(value.strip_prefix("Negotiate ")?).ok();
                }
                _ => {}
            }
        }
    }
    // Windows refuses a request that does not say its length, an empty one too.
    let mut body = vec![0; length.expect("a request says its length")];
    from.read_exact(&mut body).ok()?;
    Some((token, content_type, body))
}

fn answer(to: &mut TcpStream, status: &str, token: Option<&[u8]>, body: &str) {
    let offer = match token {
        Some(token) if !token.is_empty() => {
            format!("WWW-Authenticate: Negotiate {}\r\n", STANDARD.encode(token))
        }
        _ => "WWW-Authenticate: Negotiate\r\n".to_owned(),
    };
    let _ = write!(
        to,
        "HTTP/1.1 {status}\r\n{offer}Content-Type: application/soap+xml;charset=UTF-8\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
}

/// Signs the client of one connection in, then answers whatever it sends with a body that is not sealed.
fn serve(stream: TcpStream, connection: usize, log: &Log) {
    let identity = AuthIdentity {
        username: Username::parse("ada").unwrap(),
        password: PASSWORD.to_owned().into(),
    };
    let config = NegotiateConfig::new(
        Box::new(NtlmConfig::new("server".to_owned())),
        Some("ntlm,!kerberos".to_owned()),
        "server".to_owned(),
    );
    let mut server =
        SspiContext::Negotiate(Negotiate::new_server(config, vec![identity.clone()]).unwrap());
    let mut handle = server
        .acquire_credentials_handle()
        .with_credential_use(CredentialUse::Inbound)
        .with_auth_data(&Credentials::AuthIdentity(identity))
        .execute(&mut server)
        .unwrap()
        .credentials_handle;
    let mut to = stream.try_clone().unwrap();
    let mut from = BufReader::new(stream);
    while let Some((token, content_type, body)) = request(&mut from) {
        log.lock().unwrap().push(Seen {
            connection,
            signing: token.is_some(),
            content_type,
            body,
        });
        let Some(token) = token else {
            answer(&mut to, "200 OK", None, "<Envelope/>");
            continue;
        };
        let mut input = [SecurityBuffer::new(token, BufferType::Token)];
        let mut output = [SecurityBuffer::new(Vec::new(), BufferType::Token)];
        let builder = server
            .accept_security_context()
            .with_credentials_handle(&mut handle)
            .with_context_requirements(ServerRequestFlags::empty())
            .with_target_data_representation(DataRepresentation::Native)
            .with_input(&mut input)
            .with_output(&mut output);
        // NTLM asks nothing of the network, so the call resolves where it is made.
        let accepted = server
            .accept_security_context_impl(builder)
            .and_then(|mut step| step.resolve_to_result());
        match accepted {
            Ok(accepted) if accepted.status == SecurityStatus::Ok => {
                answer(&mut to, "200 OK", Some(&output[0].buffer), "");
            }
            Ok(_) => answer(&mut to, "401 Unauthorized", Some(&output[0].buffer), ""),
            Err(_) => answer(&mut to, "401 Unauthorized", None, ""),
        }
    }
}

fn server() -> (u16, Log) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let log = Log::default();
    let seen = Arc::clone(&log);
    std::thread::spawn(move || {
        for (connection, stream) in listener.incoming().enumerate() {
            let Ok(stream) = stream else { break };
            let log = Arc::clone(&seen);
            std::thread::spawn(move || serve(stream, connection, &log));
        }
    });
    (port, log)
}

fn source(port: u16, password: &str) -> Winrm {
    let mut settings = WinrmSettings::new("127.0.0.1", "ada");
    settings.port = Some(u64::from(port));
    settings.password = Some(Secret::new(password.to_owned()));
    settings.connect_timeout = Interval::from_secs(10);
    settings.operation_timeout = Interval::from_secs(10);
    // Were a refused sign-in tried again, nothing here would hold it back.
    settings.reconnect_after = Interval::from_secs(0);
    Winrm::try_from(settings).unwrap()
}

fn program() -> ExecStart {
    ExecStart {
        argv: vec!["whoami".to_owned()],
        ..ExecStart::default()
    }
}

#[test]
fn a_refused_sign_in_is_sent_once() {
    let (port, log) = server();
    let source = source(port, "a-wrong-one");
    for _ in 0..2 {
        let info = ExecSource::describe(&source).unwrap();
        assert!(!info.available);
        let reason = info.reason.unwrap_or_default();
        assert!(reason.contains("refused the sign-in"), "{reason}");
    }
    assert!(source.start(program()).is_err());
    let seen = log.lock().unwrap().clone();
    // One sign-in: the offer and the answer to the challenge, on one connection.
    assert_eq!(seen.len(), 2, "{seen:?}");
    assert!(seen.iter().all(|seen| seen.signing && seen.connection == 0));
}

#[test]
fn every_message_is_sealed_and_an_unsealed_answer_is_refused() {
    let (port, log) = server();
    let source = source(port, PASSWORD);
    let info = ExecSource::describe(&source).unwrap();
    assert!(info.available, "{:?}", info.reason);
    let error = match source.start(program()) {
        Ok(_) => panic!("an unsealed answer was taken"),
        Err(error) => error.message().to_owned(),
    };
    assert!(error.contains("unsealed"), "{error}");
    let seen = log.lock().unwrap().clone();
    let message = seen
        .iter()
        .find(|seen| !seen.signing)
        .expect("a message was sent");
    assert!(
        message.content_type.starts_with("multipart/encrypted"),
        "{}",
        message.content_type
    );
    let plain = |needle: &[u8]| message.body.windows(needle.len()).any(|at| at == needle);
    assert!(!plain(b"Envelope"), "the request went unsealed");
    // The connection that was signed in for `describe` carried the request: one sign-in.
    assert_eq!(seen.iter().filter(|seen| seen.signing).count(), 2);
}
