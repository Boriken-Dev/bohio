//! The way to a desktop: TLS, a look at the certificate before anything secret is sent, the sign-in bound to its key,
//! and what the two sides agree on. It is tried again with what whoever opens answers.

use std::net::IpAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bohio_api::guatiao::Secret;
use bohio_api::guatiao::library::ProviderError;
use bohio_api::sign_in::Attempt;
use bohio_api::unavailable;
use coqui_syshttp::tls::{ClientCertificates, Tls};
use ironrdp_cliprdr::CliprdrClient;
use ironrdp_connector::credssp::{
    CredsspAuth, CredsspProcessGenerator, CredsspSequence, KerberosConfig,
};
use ironrdp_connector::sspi::credssp::ClientState;
use ironrdp_connector::sspi::generator::GeneratorState;
use ironrdp_connector::{
    BitmapConfig, ClientConnector, ConnectionOutcome, ConnectionResult, ConnectorError,
    ConnectorErrorKind, ConnectorResult, Credentials, DesktopSize, ServerName,
};
use ironrdp_core::WriteBuf;
use ironrdp_displaycontrol::client::DisplayControlClient;
use ironrdp_dvc::{DEFAULT_MAX_MESSAGE_SIZE, DrdynvcClient};
use ironrdp_pdu::gcc;
use ironrdp_pdu::rdp::capability_sets::{
    BitmapCodecs, CaptureFlags, Codec, CodecProperty, EntropyBits, MajorPlatformType,
    RailSupportLevel, RemoteFxContainer, RfxCaps, RfxCapset, RfxClientCapsContainer, RfxICap,
    RfxICapFlags,
};
use ironrdp_pdu::rdp::client_info::{PerformanceFlags, TimezoneInfo};
use ironrdp_rdpdr::{NoopRdpdrBackend, Rdpdr};
use ironrdp_rdpsnd::client::{Rdpsnd, RdpsndDvc};
use ironrdp_tokio::TokioFramed;
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;
use tokio_rustls::rustls::pki_types;
use x509_cert::der::Decode as _;

use crate::asking::Asking;
use crate::bounds::SignInMessage;
use crate::clipboard::{Backend, Inbox};
use crate::failure::{self, Failure};
use crate::graphics::{self, H264};
use crate::kdc::Carrier;
use crate::sound::{Ears, Handler};
use crate::{SIDES, Settings};

/// How many times one opening signs in.
const LOGINS: usize = 3;

/// What this client calls itself.
const CLIENT: &str = "bohio";

/// The longest message of a static channel but the clipboard's, and of a dynamic one while no graphics come over one.
const MESSAGE: usize = 1024 * 1024;

pub(crate) type Wire = TokioFramed<TlsStream<TcpStream>>;

/// A connection on which the desktop is served.
pub(crate) struct Connected {
    pub(crate) framed: Wire,
    pub(crate) result: ConnectionResult,
    /// Something to tell the person about how they signed in: a code and words.
    pub(crate) notice: Option<(&'static str, &'static str)>,
}

/// A connection up to the sign-in, with the server's certificate trusted.
struct Reached {
    framed: Wire,
    connector: ClientConnector,
    upgraded: ironrdp_tokio::Upgraded,
    /// The key of the certificate, which the sign-in is bound to.
    key: Vec<u8>,
}

/// Why a sign-in did not end in a desktop.
enum Stop {
    /// The account or the password was turned down.
    Password(String),
    /// The server ended the sign-in without a word, as it does for a wrong password.
    Ended(String),
    /// The account is locked, disabled or out of date.
    Account(ProviderError),
    Failed(ProviderError),
}

/// Tells the other clients of the account what the sign-in said of the password.
fn settle(attempt: Attempt<'_>, result: &Result<(), Stop>) {
    match result {
        Ok(()) => attempt.accept(),
        Err(Stop::Password(why)) => attempt.refuse(why),
        Err(Stop::Ended(why)) => attempt.doubt(why),
        Err(Stop::Account(error)) => attempt.refuse(error.message()),
        Err(Stop::Failed(_)) => {}
    }
}

/// What one opening needs on every connection it makes.
pub(crate) struct Plan {
    pub(crate) settings: Settings,
    pub(crate) machine: String,
    pub(crate) asking: Arc<Asking>,
    /// The size of the desktop that is asked for.
    pub(crate) size: (u16, u16),
    pub(crate) inbox: Inbox,
    pub(crate) ears: Ears,
    pub(crate) h264: H264,
}

/// Runs `future` until `limit`, counted from `start` without the time questions stand. `None` when it took longer.
pub(crate) async fn within<F: Future>(
    asking: &Asking,
    limit: Duration,
    start: Instant,
    future: F,
) -> Option<F::Output> {
    let mut future = std::pin::pin!(future);
    loop {
        let spent = start.elapsed().saturating_sub(asking.stood());
        let left = limit.saturating_sub(spent);
        if left.is_zero() {
            return None;
        }
        if let Ok(output) = tokio::time::timeout(left, &mut future).await {
            return Some(output);
        }
    }
}

/// Only RemoteFX beside the bitmaps every client takes: nothing else is decoded here.
fn codecs() -> BitmapCodecs {
    BitmapCodecs(vec![Codec {
        // CODEC_ID_REMOTEFX.
        id: 3,
        property: CodecProperty::RemoteFx(RemoteFxContainer::ClientContainer(
            RfxClientCapsContainer {
                capture_flags: CaptureFlags::empty(),
                caps_data: RfxCaps(RfxCapset(vec![RfxICap {
                    flags: RfxICapFlags::empty(),
                    entropy_bits: EntropyBits::Rlgr3,
                }])),
            },
        )),
    }])
}

impl Plan {
    fn broke(&self, why: &dyn std::fmt::Display) -> ProviderError {
        unavailable(&format!("{}: {why}", self.machine))
    }

    fn late(&self) -> ProviderError {
        unavailable(&format!("{} did not answer in time", self.machine))
    }

    /// Why nothing more can be tried, when it was for want of an answer or of the right server.
    fn unanswered(&self) -> ProviderError {
        let why = self.asking.refused();
        ProviderError::refused(&why.unwrap_or_else(|| format!("{}: not let in", self.machine)))
    }

    #[allow(
        deprecated,
        reason = "the settings are a whole struct, with the field that was replaced"
    )]
    fn config(&self, user: &str, password: &str) -> ironrdp_connector::Config {
        use ironrdp_connector::AudioPlaybackMode;
        ironrdp_connector::Config {
            desktop_size: DesktopSize {
                width: self.size.0,
                height: self.size.1,
            },
            monitor_layout: None,
            desktop_scale_factor: 0,
            desktop_physical_size: None,
            desktop_orientation: None,
            device_scale_factor: None,
            monitor_extended_layout: None,
            relative_mouse_input: false,
            // Network level authentication and nothing below it.
            enable_tls: false,
            enable_credssp: true,
            enable_standard_rdp_security: false,
            credentials: Credentials::UsernamePassword {
                username: user.to_owned(),
                password: password.to_owned(),
            },
            // A name that says its domain (`DOMAIN\name`, `name@domain`) is taken as it is.
            domain: self
                .settings
                .domain
                .clone()
                .filter(|_| !user.contains(['\\', '@'])),
            client_build: 0,
            client_name: CLIENT.to_owned(),
            keyboard_type: gcc::KeyboardType::IBM_ENHANCED,
            keyboard_subtype: 0,
            keyboard_functional_keys_count: 12,
            // The server chooses the layout; keys go by their place.
            keyboard_layout: 0,
            connection_type: gcc::ConnectionType::Lan,
            ime_file_name: String::new(),
            bitmap: Some(BitmapConfig {
                color_depth: 32,
                lossy_compression: false,
                codecs: codecs(),
                drawing_orders: false,
            }),
            dig_product_id: String::new(),
            client_dir: String::new(),
            alternate_shell: String::new(),
            work_dir: String::new(),
            remote_application_mode: false,
            rail_support_level: RailSupportLevel::empty(),
            platform: MajorPlatformType::WINDOWS,
            hardware_id: None,
            request_data: None,
            autologon: true,
            enable_audio_playback: self.settings.sound,
            enable_audio_capture: false,
            redirect_multiple_audio_devices: false,
            audio_playback_mode: Some(if self.settings.sound {
                AudioPlaybackMode::Client
            } else {
                AudioPlaybackMode::Disabled
            }),
            performance_flags: PerformanceFlags::default(),
            license_cache: None,
            timezone_info: TimezoneInfo::default(),
            dynamic_time_zone: None,
            compression_type: None,
            // The pointer is sent apart from the picture, and its picture is handed on.
            enable_server_pointer: true,
            pointer_software_rendering: false,
            multitransport_flags: None,
            support_dyn_vc_gfx_protocol: self.settings.graphics,
            rdp_version: gcc::RdpVersion::V5_PLUS,
        }
    }

    /// The channels are part of what is first said to the server.
    fn attach(&self, connector: &mut ClientConnector) {
        connector.attach_static_channel(CliprdrClient::new(Box::new(Backend(self.inbox.clone()))));
        // A frame of the graphics pipeline may be many times longer than anything else that comes this way.
        let longest = if self.settings.graphics {
            DEFAULT_MAX_MESSAGE_SIZE
        } else {
            MESSAGE
        };
        let mut dynamic = DrdynvcClient::new()
            .with_max_message_size(longest)
            .with_dynamic_channel(DisplayControlClient::new(|_| Ok(Vec::new())));
        if self.settings.graphics {
            dynamic = dynamic.with_dynamic_channel(graphics::client(&self.h264));
        }
        if self.settings.sound {
            let handler = || Box::new(Handler::new(self.ears.clone()));
            connector.attach_static_channel(Rdpsnd::new(handler()));
            // Windows gives sound only to a client that redirects devices, even when it has none.
            connector
                .attach_static_channel(Rdpdr::new(Box::new(NoopRdpdrBackend), CLIENT.to_owned()));
            dynamic = dynamic.with_dynamic_channel(RdpsndDvc::new(handler()));
        }
        connector.attach_static_channel(dynamic);
        connector.static_channels.set_max_message_size(MESSAGE);
    }

    async fn reach(&self, user: &str, password: &str) -> Result<Reached, ProviderError> {
        let host = self.settings.host.as_str();
        let dialled = self
            .settings
            .connect_to
            .as_ref()
            .map_or((host, self.settings.port), |(host, port)| {
                (host.as_str(), *port)
            });
        let tcp = TcpStream::connect(dialled)
            .await
            .map_err(|why| self.broke(&why))?;
        tcp.set_nodelay(true).map_err(|why| self.broke(&why))?;
        let from = tcp.local_addr().map_err(|why| self.broke(&why))?;
        let mut connector = ClientConnector::new(self.config(user, password), from);
        self.attach(&mut connector);
        let mut framed = TokioFramed::new(tcp);
        let begun = ironrdp_tokio::connect_begin(&mut framed, &mut connector)
            .await
            .map_err(|why| self.told(&why))?;
        let (tcp, early) = framed.into_inner();
        if !early.is_empty() {
            return Err(self.broke(&"it sent data before the connection was encrypted"));
        }

        let (tls, look) = Tls::builder()
            .trust(self.settings.trust.clone())
            .client_certificates(ClientCertificates::None)
            .build()
            .and_then(|tls| tls.look())
            .map_err(|why| self.broke(&why))?;
        let name = pki_types::ServerName::try_from(host.to_owned())
            .map_err(|_| self.broke(&"its name is none a certificate can have"))?;
        let stream = TlsConnector::from(tls)
            .connect(name, tcp)
            .await
            .map_err(|why| self.broke(&why))?;
        let shown = look
            .shown()
            .ok_or_else(|| self.broke(&"it showed no certificate"))?;
        let problem = shown.problem.as_ref().map(ToString::to_string);
        if !self
            .asking
            .trusts_certificate(&shown.certificate, problem.as_deref())
        {
            return Err(self.unanswered());
        }
        let certificate = x509_cert::Certificate::from_der(&shown.certificate)
            .map_err(|_| self.broke(&"its certificate cannot be read"))?;
        let key = certificate
            .tbs_certificate()
            .subject_public_key_info()
            .subject_public_key
            .as_bytes()
            .ok_or_else(|| self.broke(&"its certificate has no key"))?
            .to_vec();
        Ok(Reached {
            framed: TokioFramed::new(stream),
            upgraded: ironrdp_tokio::mark_as_upgraded(begun, &mut connector),
            connector,
            key,
        })
    }

    /// A failure that no other answer changes.
    fn told(&self, error: &ConnectorError) -> ProviderError {
        match failure::of(error) {
            Failure::Password(why) | Failure::Refused(why) | Failure::Account(why) => {
                ProviderError::refused(&format!("{}: {why}", self.machine))
            }
            Failure::Broken(why) => self.broke(&why),
        }
    }

    fn stop(&self, error: &ConnectorError) -> Stop {
        match failure::of(error) {
            Failure::Password(why) => Stop::Password(why),
            Failure::Account(_) => Stop::Account(self.told(error)),
            _ => Stop::Failed(self.told(error)),
        }
    }

    /// The CredSSP exchange. It is done here, and not by the library, to bound each message before room is made for it.
    async fn credssp(&self, reached: &mut Reached, auth: CredsspAuth) -> Result<(), Stop> {
        let Reached {
            framed,
            connector,
            key,
            ..
        } = reached;
        let server = ServerName::new(self.settings.host.clone());
        let (mut sequence, mut request) =
            CredsspSequence::init_for_connector(connector, server, key.clone(), auth)
                .map_err(|why| self.stop(&why))?;
        let mut carrier = Carrier(self.settings.kdc.as_ref());
        let mut out = WriteBuf::new();
        let mut sent = 0_u32;
        loop {
            let state = {
                let mut generator = sequence.process_ts_request(request);
                resolve(&mut generator, &mut carrier).await
            }
            .map_err(|why| self.stop(&why))?;
            out.clear();
            let written = sequence
                .handle_process_result(state, &mut out)
                .map_err(|why| self.stop(&why))?;
            // After the second message the server has what proves the password: one that ends the connection
            // there, without a word, has turned it down.
            let ended = |sent: u32, why: std::io::Error| {
                if sent >= 2 {
                    Stop::Ended(
                        "the server ended the sign-in, as it does when the password is wrong"
                            .to_owned(),
                    )
                } else {
                    Stop::Failed(self.broke(&why))
                }
            };
            if let Some(length) = written.size() {
                ironrdp_tokio::FramedWrite::write_all(framed, &out[..length])
                    .await
                    .map_err(|why| ended(sent, why))?;
                sent += 1;
            }
            let Some(hint) = sequence.next_pdu_hint() else {
                break;
            };
            // The early result of the sign-in has one size; anything else is a message that names its own.
            let fixed = matches!(hint.find_size(&[]), Ok(Some(_)));
            let message = framed
                .read_by_hint(if fixed { hint } else { &SignInMessage })
                .await
                .map_err(|why| ended(sent, why))?;
            match sequence
                .decode_server_message(&message)
                .map_err(|why| self.stop(&why))?
            {
                Some(next) => request = next,
                None => break,
            }
        }
        connector
            .complete_credssp(sequence)
            .map_err(|why| self.stop(&why))
    }

    async fn sign_in(
        &self,
        mut reached: Reached,
        attempt: Option<Attempt<'_>>,
    ) -> Result<Connected, Stop> {
        let by_address = self.settings.host.parse::<IpAddr>().is_ok();
        let auth = match &self.settings.kdc {
            // A Kerberos ticket is for a name.
            Some(center) if !by_address => {
                KerberosConfig::new_with_kdc_url(Some(center.url()), CLIENT.to_owned())
                    .map(|config| CredsspAuth::Negotiate(Some(config)))
                    .map_err(|why| self.stop(&why))?
            }
            _ => CredsspAuth::Ntlm,
        };
        if reached.connector.should_perform_credssp() {
            let result = self.credssp(&mut reached, auth).await;
            // The password is judged here; what follows is not another client's to wait for.
            if let Some(attempt) = attempt {
                settle(attempt, &result);
            }
            result?;
        }
        let Reached {
            mut framed,
            connector,
            upgraded,
            key,
        } = reached;
        let outcome = Box::pin(ironrdp_tokio::connect_finalize(
            upgraded,
            connector,
            &mut framed,
            &mut Carrier(self.settings.kdc.as_ref()),
            ServerName::new(self.settings.host.clone()),
            key,
            None,
        ))
        .await
        .map_err(|why| self.stop(&why))?;
        let ConnectionOutcome::Connected(result) = outcome else {
            return Err(Stop::Failed(self.broke(
                &"it sends this client on to another machine, which is not supported",
            )));
        };
        let size = result.desktop_size;
        let sides = 1..=*SIDES.end();
        if !sides.contains(&size.width) || !sides.contains(&size.height) {
            return Err(Stop::Failed(
                self.broke(&"it has a desktop of a size that is not taken"),
            ));
        }
        let notice = match &self.settings.kdc {
            Some(_) if by_address => Some((
                "kerberos_to_address",
                "Kerberos cannot name a machine by its address, so this sign-in used NTLM.",
            )),
            Some(_) if !result.kerberos_authenticated => Some((
                "kerberos_not_used",
                "Kerberos did not come about, so this sign-in used NTLM.",
            )),
            _ => None,
        };
        Ok(Connected {
            framed,
            result,
            notice,
        })
    }

    /// Connects and signs in, again with another answer when the account was turned down.
    pub(crate) async fn connect(&self) -> Result<Connected, ProviderError> {
        let limit = self.settings.limit;
        let start = Instant::now();
        let mut user = self.settings.user.clone();
        // With a shared password, what one client was given or asked is every client's.
        let shared = self.settings.shared.as_ref();
        let mut password: Option<Secret<String>> = self.settings.password.clone();
        let mut again: Option<String> = None;
        let mut logins = 0;
        loop {
            if let Some(why) = again.take() {
                let (name, secret) = self
                    .asking
                    .account(user.as_deref(), Some(&why))
                    .ok_or_else(|| ProviderError::refused(&format!("{}: {why}", self.machine)))?;
                (user, password) = (Some(name), Some(secret));
            }
            if let Some(shared) = shared {
                if let Some(why) = shared.refusal() {
                    return Err(ProviderError::refused(&format!("{}: {why}", self.machine)));
                }
                password = shared.get().cloned();
            }
            self.asking.begin();
            let known = password.as_ref().map(|secret| secret.expose().as_str());
            let reach = self.reach(
                user.as_deref().unwrap_or_default(),
                known.unwrap_or_default(),
            );
            let reached = within(&self.asking, limit, start, reach)
                .await
                .ok_or_else(|| self.late())??;
            if user.is_none() || password.is_none() {
                // The server has shown who it is; it does not wait while a person types.
                drop(reached);
                let (name, secret) = self
                    .asking
                    .account(user.as_deref(), None)
                    .ok_or_else(|| self.unanswered())?;
                if let Some(shared) = shared {
                    shared.set(secret.clone());
                }
                (user, password) = (Some(name), Some(secret));
                continue;
            }
            if self.asking.asked() {
                // It may have given up on this connection while the person read.
                continue;
            }
            let attempt = match shared {
                Some(shared) => Some(shared.attempt().await?),
                None => None,
            };
            let sign_in = self.sign_in(reached, attempt);
            match within(&self.asking, limit, start, sign_in)
                .await
                .ok_or_else(|| self.late())?
            {
                Ok(connected) => return Ok(connected),
                Err(Stop::Failed(error) | Stop::Account(error)) => return Err(error),
                Err(Stop::Password(why) | Stop::Ended(why)) => {
                    logins += 1;
                    // A shared password is not exchanged for another: its refusal is for good.
                    if logins == LOGINS || shared.is_some() {
                        return Err(ProviderError::refused(&format!("{}: {why}", self.machine)));
                    }
                    again = Some(why);
                }
            }
        }
    }
}

/// Runs one step of the sign-in, which stops where it needs the Kerberos server.
async fn resolve(
    generator: &mut CredsspProcessGenerator<'_>,
    carrier: &mut Carrier<'_>,
) -> ConnectorResult<ClientState> {
    let mut state = generator.start();
    loop {
        match state {
            GeneratorState::Suspended(request) => {
                let reply = ironrdp_tokio::NetworkClient::send(carrier, &request).await?;
                state = generator.resume(Ok(reply));
            }
            GeneratorState::Completed(done) => {
                return done.map_err(|why| {
                    ConnectorError::new("CredSSP", ConnectorErrorKind::Credssp(why))
                });
            }
        }
    }
}
