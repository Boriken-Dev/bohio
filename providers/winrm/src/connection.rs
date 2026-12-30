// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! One kept HTTP/1.1 connection to the server, signed in once, and every body on it sealed when it is not HTTPS.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use bytes::Bytes;
use coqui_syshttp::ProxyConnector;
use coqui_syshttp::hyper::HttpsConnector;
use coqui_syshttp::tls::{ClientCertificates, Tls, Trust};
use http_body_util::{BodyExt, Full, Limited};
use hyper::client::conn::http1::SendRequest;
use hyper::header::{
    AUTHORIZATION, CONTENT_LENGTH, CONTENT_TYPE, HOST, USER_AGENT, WWW_AUTHENTICATE,
};
use hyper::{Request, StatusCode};
use sspi::ntlm::NtlmConfig;
use sspi::{
    AuthIdentity, BufferType, ClientRequestFlags, CredentialUse, Credentials, CredentialsBuffers,
    DataRepresentation, EncryptionFlags, ErrorKind, KdcResolution, KerberosConfig, Negotiate,
    NegotiateConfig, SecurityBuffer, SecurityBufferRef, SecurityStatus, Sspi, SspiImpl, Username,
};
use tower_service::Service;

use crate::errors::Failure;
use crate::kdc::Kdc;
use crate::seal::{self, Sealed};
use crate::settings::Settings;

/// The name of this end in a sign-in.
const WORKSTATION: &str = "bohio";
const SOAP: &str = "application/soap+xml;charset=UTF-8";
/// The most exchanges a sign-in takes: SPNEGO's offer, challenge and answer, and one to spare.
const ROUNDS: usize = 4;
/// What a message is longer by once sealed and wrapped, at most.
const FRAMING: usize = 4096;

/// The way to the server, from which connections are made.
#[derive(Clone)]
pub(crate) struct Dial(HttpsConnector);

impl Dial {
    /// The system's proxy and, for HTTPS, its trust (or the pinned key).
    pub(crate) fn new(settings: &Settings) -> Result<Self, Failure> {
        let unusable =
            |why: coqui_syshttp::Error| Failure::Unreachable(format!("no way to connect: {why}"));
        let trust = match &settings.pins {
            Some(pins) => Trust::Pinned(pins.clone()),
            None => Trust::System,
        };
        let tls = Tls::builder()
            .trust(trust)
            .client_certificates(ClientCertificates::None)
            .alpn(["http/1.1"])
            .build()
            .map_err(|why| Failure::Unreachable(format!("no way to connect: {why}")))?;
        coqui_syshttp::hyper::Builder::<Full<Bytes>>::new()
            .tls(tls)
            .connector(
                ProxyConnector::builder()
                    .timeout(settings.connect_timeout)
                    .build(),
            )
            .connector_service()
            .map(Self)
            .map_err(unusable)
    }
}

/// What a server answered.
struct Reply {
    status: StatusCode,
    /// The token of a `Negotiate` challenge.
    token: Option<Vec<u8>>,
    /// Whether `Negotiate` is among the ways it offers.
    negotiate: bool,
    content_type: String,
    body: Bytes,
}

pub(crate) struct Connection {
    sender: SendRequest<Full<Bytes>>,
    /// What seals each message; `None` over HTTPS.
    seal: Option<Negotiate>,
}

/// Why a request got no answer.
pub(crate) enum Broken {
    /// The request was never sent: another connection may carry it.
    Unsent,
    Failed(Failure),
}

fn lost(settings: &Settings, why: impl std::fmt::Display) -> Failure {
    Failure::Unreachable(format!("{}: {why}", settings.authority()))
}

async fn post(
    sender: &mut SendRequest<Full<Bytes>>,
    settings: &Settings,
    authorization: Option<&[u8]>,
    content_type: &str,
    body: Vec<u8>,
) -> Result<Reply, Broken> {
    let mut request = Request::post("/wsman")
        .header(HOST, settings.authority())
        .header(USER_AGENT, "bohio-winrm")
        .header(CONTENT_TYPE, content_type)
        // Windows refuses a request that does not say its length, and hyper leaves out one of zero.
        .header(CONTENT_LENGTH, body.len());
    if let Some(token) = authorization {
        request = request.header(
            AUTHORIZATION,
            format!("Negotiate {}", STANDARD.encode(token)),
        );
    }
    let request = request
        .body(Full::new(Bytes::from(body)))
        .map_err(|why| Broken::Failed(lost(settings, why)))?;
    if sender.ready().await.is_err() {
        return Err(Broken::Unsent);
    }
    let response = sender
        .try_send_request(request)
        .await
        .map_err(|mut error| {
            if error.take_message().is_some() {
                Broken::Unsent
            } else {
                Broken::Failed(lost(settings, error.into_error()))
            }
        })?;
    let status = response.status();
    let mut token = None;
    let mut negotiate = false;
    for value in response.headers().get_all(WWW_AUTHENTICATE) {
        let Ok(value) = value.to_str() else { continue };
        let mut words = value.split_whitespace();
        if words
            .next()
            .is_some_and(|scheme| scheme.eq_ignore_ascii_case("Negotiate"))
        {
            negotiate = true;
            token = words.next().and_then(|text| STANDARD.decode(text).ok());
        }
    }
    let content_type = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let body = Limited::new(response.into_body(), settings.max_envelope + FRAMING)
        .collect()
        .await
        .map_err(|why| Broken::Failed(lost(settings, why)))?
        .to_bytes();
    Ok(Reply {
        status,
        token,
        negotiate,
        content_type,
        body,
    })
}

/// A failure of the sign-in's own steps: only what says nothing about the account is worth another try.
fn signing(settings: &Settings, error: &sspi::Error) -> Failure {
    let text = format!(
        "{}: the sign-in of {} failed: {}",
        settings.authority(),
        settings.user,
        error.description
    );
    match error.error_type {
        ErrorKind::NoAuthenticatingAuthority | ErrorKind::TimeSkew => Failure::Unreachable(text),
        ErrorKind::LogonDenied => Failure::Credentials(text),
        _ if judges_account(&error.description) => Failure::Credentials(text),
        _ => Failure::Refused(text),
    }
}

/// Whether a domain controller's words are about the password or the account. Its refusals differ in nothing else.
fn judges_account(description: &str) -> bool {
    let described = description.to_ascii_lowercase();
    [
        "pre-authentication information was invalid",
        "client not found",
        "revoked",
        "password has expired",
    ]
    .iter()
    .any(|words| described.contains(words))
}

/// The client's side of a sign-in, one step at a time.
struct SignIn<'a> {
    settings: &'a Settings,
    negotiate: Negotiate,
    credentials: Option<CredentialsBuffers>,
}

impl<'a> SignIn<'a> {
    fn new(settings: &'a Settings, password: &str) -> Result<Self, Failure> {
        let failed = |error: sspi::Error| signing(settings, &error);
        let client: Box<dyn sspi::negotiate::ProtocolConfig> = match &settings.kdc {
            Some(url) => Box::new(KerberosConfig::new(
                KdcResolution::KdcUrl(Some(url.clone())),
                WORKSTATION.to_owned(),
            )),
            None => Box::new(NtlmConfig::new(WORKSTATION.to_owned())),
        };
        let mut negotiate = Negotiate::new_client(NegotiateConfig::new(
            client,
            Some("kerberos,ntlm".to_owned()),
            WORKSTATION.to_owned(),
        ))
        .map_err(failed)?;
        let domain = Some(settings.domain.as_str()).filter(|domain| !domain.is_empty());
        let username = Username::new(&settings.user, domain)
            .or_else(|_| Username::parse(&settings.user))
            .map_err(|_| Failure::Refused("user and domain do not name an account".to_owned()))?;
        let identity = Credentials::AuthIdentity(AuthIdentity {
            username,
            password: password.to_owned().into(),
        });
        let credentials = negotiate
            .acquire_credentials_handle()
            .with_credential_use(CredentialUse::Outbound)
            .with_auth_data(&identity)
            .execute(&mut negotiate)
            .map_err(failed)?
            .credentials_handle;
        Ok(Self {
            settings,
            negotiate,
            credentials,
        })
    }

    /// The token to send after `challenge`, and whether the sign-in is complete with it.
    fn step(&mut self, challenge: Option<Vec<u8>>) -> Result<(Vec<u8>, bool), Failure> {
        let settings = self.settings;
        let failed = |error: sspi::Error| signing(settings, &error);
        let principal = settings.principal();
        let kdc = Kdc {
            limit: settings.connect_timeout,
            most: settings.max_value,
        };
        let mut output = [SecurityBuffer::new(Vec::new(), BufferType::Token)];
        let mut input = challenge.map(|token| [SecurityBuffer::new(token, BufferType::Token)]);
        let mut builder = self
            .negotiate
            .initialize_security_context()
            .with_credentials_handle(&mut self.credentials)
            .with_context_requirements(
                ClientRequestFlags::CONFIDENTIALITY
                    | ClientRequestFlags::INTEGRITY
                    | ClientRequestFlags::SEQUENCE_DETECT
                    | ClientRequestFlags::REPLAY_DETECT
                    | ClientRequestFlags::MUTUAL_AUTH
                    | ClientRequestFlags::ALLOCATE_MEMORY,
            )
            .with_target_data_representation(DataRepresentation::Native)
            .with_target_name(&principal)
            .with_output(&mut output);
        if let Some(input) = input.as_mut() {
            builder = builder.with_input(input);
        }
        let status = self
            .negotiate
            .initialize_security_context_impl(&mut builder)
            .map_err(failed)?
            .resolve_with_client(&kdc)
            .map_err(failed)?
            .status;
        if matches!(
            status,
            SecurityStatus::CompleteNeeded | SecurityStatus::CompleteAndContinue
        ) {
            self.negotiate
                .complete_auth_token(&mut output)
                .map_err(failed)?;
        }
        let done = matches!(status, SecurityStatus::Ok | SecurityStatus::CompleteNeeded);
        let [token] = output;
        Ok((token.buffer, done))
    }
}

impl Connection {
    /// Connects and signs in. Each step has the time to connect.
    pub(crate) async fn open(dial: &Dial, settings: &Settings) -> Result<Self, Failure> {
        let late = || {
            Failure::Late(format!(
                "{}: no connection and sign-in in time",
                settings.authority()
            ))
        };
        let uri: hyper::Uri = settings.url().parse().map_err(|why| lost(settings, why))?;
        let connected = async {
            let mut connector = dial.0.clone();
            std::future::poll_fn(|context| connector.poll_ready(context))
                .await
                .map_err(|why| lost(settings, why))?;
            let stream = connector
                .call(uri)
                .await
                .map_err(|why| lost(settings, why))?;
            let (sender, connection) = hyper::client::conn::http1::handshake(stream)
                .await
                .map_err(|why| lost(settings, why))?;
            // Ends when the sender is dropped, or the server closes.
            tokio::spawn(connection);
            Ok::<_, Failure>(sender)
        };
        let mut sender = tokio::time::timeout(settings.connect_timeout, connected)
            .await
            .map_err(|_| late())??;
        // Another client of the account may be signing in: the wait for it is not this sign-in's time.
        let attempt = settings
            .password
            .attempt()
            .await
            .map_err(|error| Failure::Refused(error.message().to_owned()))?;
        let seal = tokio::time::timeout(
            settings.connect_timeout,
            sign_in(&mut sender, settings, attempt.password().expose()),
        )
        .await
        .map_err(|_| late())?;
        match &seal {
            Ok(_) => attempt.accept(),
            Err(Failure::Credentials(why)) => attempt.refuse(why),
            Err(Failure::TurnedDown(why)) => attempt.doubt(why),
            Err(_) => drop(attempt),
        }
        let seal = seal?;
        Ok(Self {
            sender,
            seal: (!settings.tls).then_some(seal),
        })
    }

    pub(crate) fn usable(&self) -> bool {
        !self.sender.is_closed()
    }

    fn seal(seal: &mut Negotiate, mut data: Vec<u8>) -> Result<Vec<u8>, Failure> {
        let failed = |why: sspi::Error| {
            Failure::Protocol(format!(
                "a message could not be sealed: {}",
                why.description
            ))
        };
        let length = data.len();
        let trailer = seal.query_context_sizes().map_err(failed)?.security_trailer;
        let mut signature = vec![0; usize::try_from(trailer).unwrap_or_default()];
        let mut buffers = [
            SecurityBufferRef::token_buf(&mut signature),
            SecurityBufferRef::data_buf(&mut data),
        ];
        seal.encrypt_message(EncryptionFlags::empty(), &mut buffers)
            .map_err(failed)?;
        seal::wrap(&Sealed {
            length,
            signature: buffers[0].data(),
            data: buffers[1].data(),
        })
    }

    fn open_sealed(seal: &mut Negotiate, body: &[u8]) -> Result<Vec<u8>, Failure> {
        let sealed = seal::unwrap(body)?;
        let mut signature = sealed.signature.to_vec();
        let mut data = sealed.data.to_vec();
        let mut buffers = [
            SecurityBufferRef::token_buf(&mut signature),
            SecurityBufferRef::data_buf(&mut data),
        ];
        seal.decrypt_message(&mut buffers).map_err(|why| {
            Failure::Protocol(format!(
                "the server's answer does not open: {}",
                why.description
            ))
        })?;
        let plain = buffers[1].data().to_vec();
        if plain.len() != sealed.length {
            return Err(Failure::Protocol(
                "the server's answer is not the length it says".to_owned(),
            ));
        }
        Ok(plain)
    }

    /// Sends an envelope and reads the one that answers it, with its HTTP status.
    pub(crate) async fn exchange(
        &mut self,
        settings: &Settings,
        envelope: &[u8],
    ) -> Result<(StatusCode, Vec<u8>), Broken> {
        let (content_type, body) = match &mut self.seal {
            Some(seal) => (
                seal::content_type(),
                Self::seal(seal, envelope.to_vec()).map_err(Broken::Failed)?,
            ),
            None => (SOAP.to_owned(), envelope.to_vec()),
        };
        let reply = post(&mut self.sender, settings, None, &content_type, body).await?;
        if reply.status == StatusCode::UNAUTHORIZED {
            return Err(Broken::Failed(lost(
                settings,
                "the server no longer takes the connection's sign-in",
            )));
        }
        let plain = match &mut self.seal {
            Some(seal) if !reply.body.is_empty() => {
                if !reply
                    .content_type
                    .to_ascii_lowercase()
                    .starts_with("multipart/encrypted")
                {
                    return Err(Broken::Failed(Failure::Protocol(format!(
                        "{}: an answer came unsealed over HTTP, and is refused (status {})",
                        settings.authority(),
                        reply.status
                    ))));
                }
                Self::open_sealed(seal, &reply.body).map_err(Broken::Failed)?
            }
            _ => reply.body.to_vec(),
        };
        Ok((reply.status, plain))
    }
}

/// Signs in on a new connection: the one time the account is shown to the server on it.
async fn sign_in(
    sender: &mut SendRequest<Full<Bytes>>,
    settings: &Settings,
    password: &str,
) -> Result<Negotiate, Failure> {
    let refused = |what: &str| {
        Failure::Refused(format!(
            "{}: the server refused the sign-in of {}{what}",
            settings.authority(),
            settings.user
        ))
    };
    // A step may wait for a domain controller.
    let step = |sign_in: &mut SignIn<'_>, challenge| {
        tokio::task::block_in_place(|| sign_in.step(challenge))
    };
    let mut state = SignIn::new(settings, password)?;
    let (mut token, mut done) = step(&mut state, None)?;
    for round in 0..ROUNDS {
        let reply = post(sender, settings, Some(&token), SOAP, Vec::new())
            .await
            .map_err(|broken| match broken {
                Broken::Unsent => lost(settings, "the connection closed during the sign-in"),
                Broken::Failed(failure) => failure,
            })?;
        match reply.status {
            StatusCode::OK => {
                if !done {
                    let Some(challenge) = reply.token else {
                        return Err(Failure::Protocol(format!(
                            "{}: the server did not finish the sign-in",
                            settings.authority()
                        )));
                    };
                    done = step(&mut state, Some(challenge))?.1;
                }
                if !done {
                    return Err(Failure::Protocol(format!(
                        "{}: the sign-in did not complete",
                        settings.authority()
                    )));
                }
                return Ok(state.negotiate);
            }
            StatusCode::UNAUTHORIZED => {
                if round == 0 && !reply.negotiate {
                    return Err(Failure::Protocol(format!(
                        "{}: the server does not offer Negotiate",
                        settings.authority()
                    )));
                }
                match reply.token {
                    Some(challenge) if !done => (token, done) = step(&mut state, Some(challenge))?,
                    // What proves the password was sent, and this is the answer to it.
                    _ if done => return Err(Failure::TurnedDown(refused("").to_string())),
                    _ => return Err(refused("")),
                }
            }
            StatusCode::FORBIDDEN => return Err(refused(" (forbidden)")),
            status => {
                return Err(lost(
                    settings,
                    format!("the server answered {status} to the sign-in"),
                ));
            }
        }
    }
    Err(refused(" (it kept asking)"))
}
