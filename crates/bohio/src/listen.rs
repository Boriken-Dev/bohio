//! Where a host accepts links: one listener per `[[listen]]` endpoint, whatever its transport.
//!
//! Each listener yields an unproven [`Channel`] (see `bohio_client::dial`); the proof, the link and the
//! engines that follow are the same for every scheme.

#![forbid(unsafe_code)]

use std::io;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use bohio_client::dial::{Endpoint, SerialOptions, web_limits};
use bohio_client::link::{Settings, socket, stream};
use coqui_peer::storage::Folder;
use coqui_peer_tls::{ClientAuth, Identity, ServerBuilder};
use coqui_transport::{Channel, Failure};
use coqui_transport_pipe::Listener as PipeListener;
use coqui_transport_web::websocket::{Frames, Listener as WebSocketListener, Pending, ServerTls};
use coqui_transport_web::webtransport::{
    Listener as WebTransportListener, Pending as WebTransportPending, ServerTls as WebTransportTls,
};

use crate::config::ListenConfig;
use crate::link::{NodeEvent, NodeEvents};
use crate::node::NodeError;

/// What the web transports are told when `origins` is unset or empty: their list is exact text, so one entry no browser can
/// send (an `Origin` is a scheme, a host and a port, or `null`) refuses every request that names an origin, while a client
/// that sends none (a program, not a page) is still served.
const NO_BROWSER_ORIGIN: &str = "bohio: no browser origin is allowed";

/// The origins a `ws`, `wss` or `webtransport` listener serves: those the entry lists, every browser's when it lists `*`
/// (the transports take an empty list for that), and no browser's when it lists none.
fn web_origins(config: &ListenConfig) -> Vec<String> {
    match config.origins.as_deref() {
        Some(listed) if listed.iter().any(|origin| origin == "*") => Vec::new(),
        Some(listed) if !listed.is_empty() => listed.to_vec(),
        _ => vec![NO_BROWSER_ORIGIN.to_owned()],
    }
}

/// How many days a certificate the host makes for WebTransport is valid when the entry says nothing:
/// a browser pinning it by hash accepts at most 14, and a day short of that leaves room for a slow clock.
const DEFAULT_CERTIFICATE_DAYS: u32 = 13;

/// How long before now a certificate the host makes starts to be valid when the entry says nothing.
const DEFAULT_BACKDATE: Duration = Duration::from_secs(3600);

/// The longest validity, in days, a browser accepts for a certificate pinned by hash (`serverCertificateHashes`).
const BROWSER_PIN_DAYS: u64 = 14;

/// Why a browser would not accept `certificate_der` pinned by its hash, or `None` when it would: the browsers'
/// rule is an ECDSA P-256 key and a validity of at most 14 days. A client that is not a browser pins any
/// certificate, so this is a report and never a refusal.
#[must_use]
pub fn browser_pin_problem(certificate_der: &[u8]) -> Option<String> {
    let Ok((_, certificate)) = x509_parser::parse_x509_certificate(certificate_der) else {
        return Some("the certificate could not be read".to_owned());
    };
    let validity = certificate.validity();
    let seconds = validity.not_after.timestamp() - validity.not_before.timestamp();
    let public_key = certificate.public_key();
    let p256 = public_key
        .algorithm
        .parameters
        .as_ref()
        .and_then(|parameters| parameters.as_oid().ok())
        .is_some_and(|curve| curve.to_id_string() == "1.2.840.10045.3.1.7");
    let ecdsa = public_key.algorithm.algorithm.to_id_string() == "1.2.840.10045.2.1";
    let mut problems = Vec::new();
    if !(ecdsa && p256) {
        problems.push("its key is not ECDSA P-256".to_owned());
    }
    if seconds > i64::try_from(BROWSER_PIN_DAYS * 24 * 3600).unwrap_or(i64::MAX) {
        problems.push(format!(
            "it is valid for {} days, more than {BROWSER_PIN_DAYS}",
            seconds / 86400
        ));
    }
    (!problems.is_empty()).then(|| problems.join(" and "))
}

/// The TLS configuration of a `wss` entry: the certificate chain and key `tls_cert` and `tls_key`
/// name. The key is read here and never logged; a client presents no certificate, because the link's
/// proof, not TLS, says who it is.
///
/// # Errors
///
/// Why the files are missing or do not hold a certificate chain with its key.
pub fn server_config(config: &ListenConfig) -> Result<Arc<rustls::ServerConfig>, String> {
    server_config_of(&server_identity(config)?)
}

/// The certificate chain and key `tls_cert` and `tls_key` name.
fn server_identity(config: &ListenConfig) -> Result<Identity, String> {
    let (Some(certificate), Some(key)) = (&config.tls_cert, &config.tls_key) else {
        return Err(format!(
            "`{}` needs tls_cert and tls_key: set them on its [[listen]] entry",
            config.endpoint
        ));
    };
    let read = |path: &Path| {
        std::fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))
    };
    let mut pem = read(certificate)?;
    pem.push('\n');
    pem.push_str(&read(key)?);
    Identity::from_pem_chain(&pem).map_err(|_| {
        format!(
            "{} and {} do not hold a certificate chain and the key of its first certificate",
            certificate.display(),
            key.display()
        )
    })
}

fn server_config_of(identity: &Identity) -> Result<Arc<rustls::ServerConfig>, String> {
    let built = ServerBuilder::new()
        .identity(identity)
        .client_auth(ClientAuth::None)
        .build()
        .map_err(|error| error.to_string())?;
    Ok(Arc::new(built.config))
}

/// The self-signed certificate a WebTransport listener makes when its entry names none: ECDSA P-256,
/// valid for the days the entry gives, so a browser can pin it by hash (`serverCertificateHashes`).
/// A new one is made when half the validity has passed; connections that follow get it, and its hash
/// is logged.
#[derive(Debug)]
pub struct MadeCertificate {
    validity: Duration,
    backdate: Duration,
    keep: Option<Keep>,
    current: Mutex<Made>,
}

/// Called with the hash of a certificate that took the place of one that was half spent.
pub type Renewed = Arc<dyn Fn(&str) + Send + Sync>;

/// The file a made certificate is kept in, and who hears of its renewal.
struct Keep {
    path: PathBuf,
    renewed: Option<Renewed>,
}

impl core::fmt::Debug for Keep {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Keep")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

/// Where the certificates the host makes are kept between runs (a directory under the data directory, owner only), and who
/// hears of a renewal. Without one, a listener makes a new certificate at every start.
#[derive(Clone)]
pub struct CertificateStore {
    dir: PathBuf,
    events: Option<Arc<dyn NodeEvents>>,
}

impl core::fmt::Debug for CertificateStore {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("CertificateStore")
            .field("dir", &self.dir)
            .finish_non_exhaustive()
    }
}

impl CertificateStore {
    /// A store in `dir`, which is made when a certificate is first kept.
    #[must_use]
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            events: None,
        }
    }

    /// Tells `events` ([`NodeEvent::CertificateRenewed`]) when a kept certificate is renewed.
    #[must_use]
    pub fn with_events(mut self, events: Arc<dyn NodeEvents>) -> Self {
        self.events = Some(events);
        self
    }

    /// The file of the certificate of `endpoint` valid for `validity`: another endpoint or another validity is another file.
    fn file(&self, endpoint: &str, validity: Duration) -> PathBuf {
        let name: String = endpoint
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        self.dir
            .join(format!("webtransport-{name}-{}s.pem", validity.as_secs()))
    }
}

#[derive(Debug)]
struct Made {
    config: Arc<rustls::ServerConfig>,
    hash: String,
    renew_at: Instant,
}

impl MadeCertificate {
    /// A certificate valid for `validity`, started `backdate` ago so a client whose clock is a little
    /// behind accepts it.
    ///
    /// # Errors
    ///
    /// Why a certificate cannot be made.
    pub fn new(validity: Duration, backdate: Duration) -> Result<Arc<Self>, String> {
        let current = Self::make(validity, backdate)?;
        Ok(Arc::new(Self {
            validity,
            backdate,
            keep: None,
            current: Mutex::new(current),
        }))
    }

    /// As [`MadeCertificate::new`], kept in `path` (owner only): a certificate already there that is less than half spent is
    /// the one used, so a restart does not change the hash a client pinned. `renewed` hears of each later renewal.
    ///
    /// # Errors
    ///
    /// Why a certificate cannot be made or kept.
    pub fn kept(
        path: &Path,
        validity: Duration,
        backdate: Duration,
        renewed: Option<Renewed>,
    ) -> Result<Arc<Self>, String> {
        let keep = Keep {
            path: path.to_owned(),
            renewed,
        };
        let current = Self::resume(&keep, validity)
            .map_or_else(|| Self::make_kept(&keep, validity, backdate), Ok)?;
        Ok(Arc::new(Self {
            validity,
            backdate,
            keep: Some(keep),
            current: Mutex::new(current),
        }))
    }

    /// The kept certificate, when there is one and it is not half spent.
    fn resume(keep: &Keep, validity: Duration) -> Option<Made> {
        let (folder, name) = Folder::of_file(&keep.path).ok()?;
        let identity = Identity::read(&folder, &name).ok()??;
        let made = std::fs::metadata(&keep.path)
            .and_then(|m| m.modified())
            .ok()?;
        let left = (made + validity / 2)
            .duration_since(SystemTime::now())
            .ok()?;
        Some(Made {
            config: server_config_of(&identity).ok()?,
            hash: identity.fingerprint().to_string(),
            renew_at: Instant::now() + left,
        })
    }

    /// A new certificate, written to the file by a rename so a crash leaves the old one or the new one whole.
    fn make_kept(keep: &Keep, validity: Duration, backdate: Duration) -> Result<Made, String> {
        let identity = Self::generate(validity, backdate)?;
        let written = |error: &dyn core::fmt::Display| {
            format!(
                "{}: the certificate cannot be kept: {error}",
                keep.path.display()
            )
        };
        let temporary = keep.path.with_extension("part");
        let _ = std::fs::remove_file(&temporary);
        let (folder, name) = Folder::of_file(&temporary).map_err(|e| written(&e))?;
        if !identity.create(&folder, &name).map_err(|e| written(&e))? {
            return Err(written(&"another program is writing it"));
        }
        std::fs::rename(&temporary, &keep.path).map_err(|e| written(&e))?;
        Ok(Made {
            config: server_config_of(&identity)?,
            hash: identity.fingerprint().to_string(),
            renew_at: Instant::now() + validity / 2,
        })
    }

    fn generate(validity: Duration, backdate: Duration) -> Result<Identity, String> {
        Identity::builder()
            .not_before(SystemTime::now() - backdate)
            .valid_for(validity)
            .generate()
            .map_err(|error| format!("a certificate cannot be made: {error}"))
    }

    fn make(validity: Duration, backdate: Duration) -> Result<Made, String> {
        let identity = Self::generate(validity, backdate)?;
        Ok(Made {
            config: server_config_of(&identity)?,
            hash: identity.fingerprint().to_string(),
            renew_at: Instant::now() + validity / 2,
        })
    }

    /// The configuration for the next connection, made anew when the certificate is half spent.
    pub fn config(&self) -> Arc<rustls::ServerConfig> {
        let mut current = self
            .current
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if Instant::now() >= current.renew_at {
            let made = match &self.keep {
                Some(keep) => Self::make_kept(keep, self.validity, self.backdate),
                None => Self::make(self.validity, self.backdate),
            };
            match made {
                Ok(made) => {
                    tracing::info!(certificate = %made.hash, "a new WebTransport certificate was made");
                    if let Some(renewed) = self.keep.as_ref().and_then(|keep| keep.renewed.as_ref())
                    {
                        renewed(&made.hash);
                    }
                    *current = made;
                }
                // The old one still serves until it expires; the next connection tries again.
                Err(error) => {
                    tracing::warn!("a new WebTransport certificate was not made: {error}")
                }
            }
        }
        Arc::clone(&current.config)
    }

    /// The SHA-256 of the certificate now in use, `sha256:` and 64 hex digits.
    pub fn hash(&self) -> String {
        self.current
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .hash
            .clone()
    }
}

/// Where a WebTransport listener's certificate comes from.
#[derive(Debug)]
pub enum Certificate {
    /// The files `tls_cert` and `tls_key` name; the hash is of the first certificate.
    Files(String),
    /// A certificate the host makes and renews.
    Made(Arc<MadeCertificate>),
}

/// A bound listener.
#[derive(Debug)]
#[non_exhaustive]
pub enum Listening {
    /// A TCP socket.
    Tcp(TcpListener),
    /// A named pipe or a Unix socket.
    Pipe(PipeListener),
    /// A WebSocket, with TLS for `wss`.
    WebSocket(WebSocketListener),
    /// WebTransport over QUIC.
    WebTransport {
        /// The listener.
        listener: WebTransportListener,
        /// Its certificate.
        certificate: Certificate,
    },
    /// A serial port: there is one peer at the other end of the line, so nothing is bound; the port
    /// is opened for each link.
    Serial {
        /// The device.
        path: String,
        /// The line settings.
        options: SerialOptions,
    },
}

/// A connection that has arrived and whose channel is not open yet.
pub enum Arrival {
    /// A channel ready for the proof.
    Ready(Box<dyn Channel>, Option<SocketAddr>),
    /// A WebSocket whose handshake has not run: it runs on the connection's own thread, so one
    /// slow peer cannot hold the others up.
    Handshake(Box<Pending>),
    /// A WebTransport session whose handshake has not run, on the connection's own thread too.
    SessionHandshake(Box<WebTransportPending>),
}

impl Arrival {
    /// The address the peer connected from, when the transport has one.
    pub fn source(&self) -> Option<SocketAddr> {
        match self {
            Self::Ready(_, source) => *source,
            Self::Handshake(pending) => Some(pending.peer_addr()),
            Self::SessionHandshake(pending) => Some(pending.peer_addr()),
        }
    }

    /// The channel and the address the peer connected from, running a pending handshake.
    ///
    /// # Errors
    ///
    /// Why the connection could not be opened.
    pub fn open(self) -> io::Result<(Box<dyn Channel>, Option<SocketAddr>)> {
        match self {
            Self::Ready(channel, source) => Ok((channel, source)),
            Self::Handshake(pending) => {
                let source = pending.peer_addr();
                let channel = pending
                    .handshake()
                    .map_err(|failure| io::Error::other(failure.to_string()))?;
                Ok((Box::new(channel), Some(source)))
            }
            Self::SessionHandshake(pending) => {
                let source = pending.peer_addr();
                let channel = pending
                    .handshake()
                    .map_err(|failure| io::Error::other(failure.to_string()))?;
                Ok((Box::new(channel), Some(source)))
            }
        }
    }
}

impl Listening {
    /// Binds the endpoint `config` names, with the settings of its scheme from its keys; and the
    /// endpoint as bound (port 0 becomes the port chosen).
    ///
    /// # Errors
    ///
    /// [`NodeError::Listen`] for an endpoint that does not parse, is not one to listen on, or cannot
    /// be bound.
    pub fn bind(config: &ListenConfig, settings: &Settings) -> Result<(Self, Endpoint), NodeError> {
        Self::bind_with(config, settings, None)
    }

    /// As [`Listening::bind`], with the certificate a `webtransport` entry makes for itself kept in `store`: a restart then
    /// serves the same certificate (the same hash) until it is half spent.
    ///
    /// # Errors
    ///
    /// As [`Listening::bind`].
    pub fn bind_with(
        config: &ListenConfig,
        settings: &Settings,
        store: Option<&CertificateStore>,
    ) -> Result<(Self, Endpoint), NodeError> {
        let fail = |reason: String| NodeError::Listen {
            endpoint: config.endpoint.clone(),
            reason,
        };
        let endpoint =
            Endpoint::parse(&config.endpoint).map_err(|error| fail(error.to_string()))?;
        match endpoint {
            Endpoint::Tcp(address) => {
                let listener = TcpListener::bind(address).map_err(|e| fail(e.to_string()))?;
                listener.set_nonblocking(true).map_err(|e| fail(e.to_string()))?;
                bohio_client::link::tune_listener(&listener, settings).map_err(|e| fail(e.to_string()))?;
                let bound = listener.local_addr().map_err(|e| fail(e.to_string()))?;
                Ok((Self::Tcp(listener), Endpoint::Tcp(bound)))
            }
            Endpoint::Pipe(name) => {
                let mut builder = PipeListener::builder().name(&name);
                if let Some(mode) = config.socket_mode {
                    builder = builder.socket_mode(mode.0);
                }
                if let Some(remote) = config.remote_clients {
                    builder = builder.remote_clients(remote);
                }
                let listener = builder.build().map_err(|e| fail(e.to_string()))?;
                Ok((Self::Pipe(listener), Endpoint::Pipe(name)))
            }
            Endpoint::WebSocket(url) => {
                let address = url
                    .socket_addrs(|| None)
                    .map_err(|e| fail(e.to_string()))?
                    .into_iter()
                    .next()
                    .ok_or_else(|| fail("the address does not resolve".to_owned()))?;
                let tls = if url.scheme() == "wss" {
                    ServerTls::Config(server_config(config).map_err(fail)?)
                } else {
                    ServerTls::Plain
                };
                let listener = WebSocketListener::builder(address, tls)
                    .limits(web_limits(settings))
                    .frames(Frames::Binary)
                    // The proof seals everything after it, so the carrier's own protection is not what the link relies on.
                    .plain_beyond_loopback(true)
                    .origins(web_origins(config))
                    .build()
                    .map_err(|e| fail(e.to_string()))?;
                let bound = listener.local_addr().map_err(|e| fail(e.to_string()))?;
                let url = Endpoint::parse(&format!("{}://{bound}", url.scheme())).map_err(|error| fail(error.to_string()))?;
                Ok((Self::WebSocket(listener), url))
            }
            Endpoint::WebTransport { url, .. } => {
                let address = url
                    .socket_addrs(|| None)
                    .map_err(|e| fail(e.to_string()))?
                    .into_iter()
                    .next()
                    .ok_or_else(|| fail("the address does not resolve".to_owned()))?;
                let (tls, certificate) = if config.tls_cert.is_some() {
                    let identity = server_identity(config).map_err(fail)?;
                    let hash = identity.fingerprint().to_string();
                    if let Some(problem) = browser_pin_problem(identity.certificate_der()) {
                        tracing::warn!(certificate = %hash, "a browser will not accept this WebTransport certificate pinned by its hash: {problem}");
                    }
                    let tls = WebTransportTls::Config(server_config_of(&identity).map_err(fail)?);
                    (tls, Certificate::Files(hash))
                } else {
                    let days = u64::from(config.tls_valid_days.unwrap_or(DEFAULT_CERTIFICATE_DAYS));
                    if days > BROWSER_PIN_DAYS {
                        tracing::warn!("the WebTransport certificate is valid for {days} days: a browser will not accept it pinned by its hash, which takes at most {BROWSER_PIN_DAYS}");
                    }
                    let validity = Duration::from_secs(days * 24 * 3600);
                    let backdate = config.tls_backdate.map_or(DEFAULT_BACKDATE, |span| span.0);
                    let made = match store {
                        Some(store) => {
                            let endpoint = config.endpoint.clone();
                            let events = store.events.clone();
                            let renewed: Option<Renewed> = events.map(|events| {
                                Arc::new(move |hash: &str| {
                                    events.event(&NodeEvent::CertificateRenewed {
                                        endpoint: endpoint.clone(),
                                        hash: hash.to_owned(),
                                    });
                                }) as Renewed
                            });
                            MadeCertificate::kept(
                                &store.file(&config.endpoint, validity),
                                validity,
                                backdate,
                                renewed,
                            )
                        }
                        None => MadeCertificate::new(validity, backdate),
                    }
                    .map_err(fail)?;
                    let renewing = Arc::clone(&made);
                    let tls = WebTransportTls::per_connection(move |_, _| renewing.config());
                    (tls, Certificate::Made(made))
                };
                let mtu = config.web_mtu().map_err(|(key, reason)| fail(format!("{key} {reason}")))?;
                let listener = WebTransportListener::builder(address, tls)
                    .limits(web_limits(settings))
                    .mtu(mtu)
                    .origins(web_origins(config))
                    .build()
                    .map_err(|e| fail(e.to_string()))?;
                let bound = listener.local_addr();
                let shown =
                    Endpoint::parse(&format!("webtransport://{bound}")).map_err(|error| fail(error.to_string()))?;
                Ok((
                    Self::WebTransport {
                        listener,
                        certificate,
                    },
                    shown,
                ))
            }
            Endpoint::Serial { path, options } => {
                let from_keys = config
                    .serial_options()
                    .map_err(|(key, reason)| fail(format!("{key}: {reason}")))?;
                let options = options.or(from_keys);
                let shown = Endpoint::Serial {
                    path: path.clone(),
                    options,
                };
                Ok((Self::Serial { path, options }, shown))
            }
            Endpoint::Command(_) => Err(fail(
                "a program is started to dial a host; to serve on standard input and output run `bohio serve --stdio`"
                    .to_owned(),
            )),
            _ => Err(fail("this build cannot listen there".to_owned())),
        }
    }

    /// The SHA-256 of the certificate a WebTransport listener presents now, which a client pins with
    /// `--cert-hash` (a browser with `serverCertificateHashes`). A listener that makes its own
    /// certificate changes it halfway through its validity.
    pub fn certificate_hash(&self) -> Option<String> {
        match self {
            Self::WebTransport { certificate, .. } => Some(match certificate {
                Certificate::Files(hash) => hash.clone(),
                Certificate::Made(made) => made.hash(),
            }),
            _ => None,
        }
    }

    /// Waits up to `wait` for a connection: `None` when none came.
    ///
    /// # Errors
    ///
    /// The listener's own failure, which ends it.
    pub fn accept(&self, wait: Duration, settings: &Settings) -> io::Result<Option<Arrival>> {
        match self {
            Self::Tcp(listener) => taken_tcp(listener.accept(), wait, settings),
            Self::Pipe(listener) => match listener.accept_timeout(Some(wait)) {
                Ok(connection) => match stream(connection, settings) {
                    Ok(channel) => Ok(Some(Arrival::Ready(Box::new(channel), None))),
                    Err(error) => {
                        tracing::debug!("a pipe connection was not taken: {error}");
                        Ok(None)
                    }
                },
                Err(coqui_transport_pipe::Error::TimedOut) => Ok(None),
                Err(coqui_transport_pipe::Error::Io(error)) => {
                    refused_accept(error, wait, settings).map(|()| None)
                }
                Err(error) => Err(error.into()),
            },
            Self::WebSocket(listener) => match listener.next(Some(wait)) {
                Ok(pending) => Ok(Some(Arrival::Handshake(Box::new(pending)))),
                Err(Failure::Timeout) => Ok(None),
                Err(failure) => {
                    // A refused source or a broken request is one connection's failure, not the listener's.
                    tracing::debug!("a WebSocket connection was not taken: {failure}");
                    thread::sleep(wait.min(settings.accept_poll));
                    Ok(None)
                }
            },
            Self::WebTransport { listener, .. } => match listener.next(Some(wait)) {
                Ok(pending) => Ok(Some(Arrival::SessionHandshake(Box::new(pending)))),
                Err(Failure::Timeout) => Ok(None),
                Err(failure) => {
                    // A refused source or a broken request is one connection's failure, not the listener's.
                    tracing::debug!("a WebTransport connection was not taken: {failure}");
                    thread::sleep(wait.min(settings.accept_poll));
                    Ok(None)
                }
            },
            Self::Serial { .. } => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "a serial line has one peer: it is served in turn, not accepted",
            )),
        }
    }
}

/// What an accept error says about the listener.
enum Accept {
    /// One connection went wrong before it was taken (aborted, reset): the next may be fine.
    Connection,
    /// The process or the machine has no descriptor, buffer or memory to take a connection with right now.
    Exhausted,
}

fn accept_fault(error: &io::Error) -> Option<Accept> {
    use io::ErrorKind::{ConnectionAborted, ConnectionReset, Interrupted, OutOfMemory, TimedOut};
    if matches!(
        error.kind(),
        ConnectionAborted | ConnectionReset | Interrupted | TimedOut
    ) {
        return Some(Accept::Connection);
    }
    if error.kind() == OutOfMemory {
        return Some(Accept::Exhausted);
    }
    // Descriptors and buffers run out: EMFILE, ENFILE, ENOBUFS (Unix) and WSAEMFILE, WSAENOBUFS (Windows), none of
    // which std maps to a kind. EPROTO is a connection that failed in the kernel's handshake.
    let raw = error.raw_os_error()?;
    #[cfg(unix)]
    {
        if [libc::EMFILE, libc::ENFILE, libc::ENOBUFS].contains(&raw) {
            return Some(Accept::Exhausted);
        }
        if raw == libc::EPROTO {
            return Some(Accept::Connection);
        }
    }
    #[cfg(windows)]
    if [10024, 10055].contains(&raw) {
        return Some(Accept::Exhausted);
    }
    let _ = raw;
    None
}

/// Takes an accept error that is not the listener's: the connection is dropped (or, with nothing to take it
/// with, the listener waits a moment) and listening goes on. An error that is the listener's own comes back.
pub(crate) fn refused_accept(
    error: io::Error,
    wait: Duration,
    settings: &Settings,
) -> io::Result<()> {
    match accept_fault(&error) {
        Some(Accept::Connection) => {
            tracing::debug!("a connection was not taken: {error}");
            thread::sleep(wait.min(settings.accept_poll));
            Ok(())
        }
        Some(Accept::Exhausted) => {
            tracing::warn!("a connection was not taken, the host is out of resources: {error}");
            thread::sleep(wait);
            Ok(())
        }
        None => Err(error),
    }
}

/// The outcome of one accept on a TCP listener: a connection whose setup fails is that connection's failure.
fn taken_tcp(
    accepted: io::Result<(TcpStream, SocketAddr)>,
    wait: Duration,
    settings: &Settings,
) -> io::Result<Option<Arrival>> {
    match accepted {
        Ok((connection, source)) => {
            match connection
                .set_nonblocking(false)
                .and_then(|()| socket(connection, settings))
            {
                Ok(channel) => Ok(Some(Arrival::Ready(Box::new(channel), Some(source)))),
                Err(error) => {
                    tracing::debug!("a TCP connection from {source} was not taken: {error}");
                    Ok(None)
                }
            }
        }
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
            thread::sleep(wait.min(settings.accept_poll));
            Ok(None)
        }
        Err(error) => refused_accept(error, wait, settings).map(|()| None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw_exhaustion() -> io::Error {
        #[cfg(unix)]
        return io::Error::from_raw_os_error(libc::EMFILE);
        #[cfg(windows)]
        return io::Error::from_raw_os_error(10024);
    }

    #[test]
    fn a_connection_that_fails_before_it_is_taken_does_not_end_the_listener() {
        let settings = Settings::default();
        let wait = Duration::from_millis(1);
        for kind in [
            io::ErrorKind::ConnectionAborted,
            io::ErrorKind::ConnectionReset,
            io::ErrorKind::Interrupted,
        ] {
            let taken = taken_tcp(Err(io::Error::from(kind)), wait, &settings);
            assert!(
                matches!(taken, Ok(None)),
                "{kind:?}: {:?}",
                taken.as_ref().map(|a| a.is_some())
            );
        }
    }

    #[test]
    fn a_host_out_of_descriptors_waits_and_keeps_listening() {
        let settings = Settings::default();
        let taken = taken_tcp(Err(raw_exhaustion()), Duration::from_millis(1), &settings);
        assert!(
            matches!(taken, Ok(None)),
            "{:?}",
            taken.as_ref().map(|a| a.is_some())
        );
    }

    #[test]
    fn an_error_of_the_listener_itself_still_ends_it() {
        let settings = Settings::default();
        let taken = taken_tcp(
            Err(io::Error::from(io::ErrorKind::InvalidInput)),
            Duration::from_millis(1),
            &settings,
        );
        assert!(taken.is_err());
    }

    #[test]
    fn a_tcp_connection_that_is_taken_is_ready_with_its_source() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let accepted = listener.accept().unwrap();
        let source = accepted.1;
        let taken = taken_tcp(Ok(accepted), Duration::from_millis(1), &Settings::default());
        match taken {
            Ok(Some(arrival)) => assert_eq!(arrival.source(), Some(source)),
            other => panic!("{:?}", other.map(|_| ())),
        }
        drop(client);
    }

    fn made_for(days: u64) -> Vec<u8> {
        Identity::builder()
            .valid_for(Duration::from_secs(days * 24 * 3600))
            .generate()
            .unwrap()
            .certificate_der()
            .to_vec()
    }

    #[test]
    fn a_certificate_a_browser_would_pin_is_not_reported() {
        assert_eq!(browser_pin_problem(&made_for(14)), None);
        assert_eq!(browser_pin_problem(&made_for(1)), None);
    }

    #[test]
    fn a_certificate_a_browser_would_not_pin_says_why_and_is_still_a_certificate() {
        let long = browser_pin_problem(&made_for(30)).expect("30 days is too long");
        assert!(
            long.contains("30 days") && !long.contains("ECDSA"),
            "{long}"
        );
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ED25519).unwrap();
        let other = rcgen::CertificateParams::new(vec!["127.0.0.1".to_owned()])
            .unwrap()
            .self_signed(&key)
            .unwrap();
        let both = browser_pin_problem(other.der()).expect("Ed25519 is not ECDSA P-256");
        assert!(both.contains("not ECDSA P-256"), "{both}");
        assert!(browser_pin_problem(b"not a certificate").is_some());
    }

    /// Binds `ws://127.0.0.1:0` with `origins`, has a client ask to upgrade (naming `origin` when given) and answers the status
    /// line the client read.
    fn upgrade_status(origins: Option<Vec<String>>, origin: Option<&str>) -> String {
        use std::io::{Read, Write};
        let entry = ListenConfig {
            endpoint: "ws://127.0.0.1:0".to_owned(),
            origins,
            ..ListenConfig::default()
        };
        let settings = Settings::default();
        let (listening, bound) = Listening::bind(&entry, &settings).expect("binds");
        let Endpoint::WebSocket(url) = bound else {
            panic!("a ws endpoint");
        };
        let address = (url.host_str().unwrap().to_owned(), url.port().unwrap());
        let origin = origin.map(str::to_owned);
        let client = thread::spawn(move || {
            let mut stream = std::net::TcpStream::connect((address.0.as_str(), address.1)).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            let mut request = format!(
                "GET / HTTP/1.1\r\nHost: {}:{}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n",
                address.0, address.1
            );
            if let Some(origin) = origin {
                request.push_str(&format!("Origin: {origin}\r\n"));
            }
            request.push_str("\r\n");
            stream.write_all(request.as_bytes()).unwrap();
            let mut seen = Vec::new();
            let mut byte = [0_u8; 1];
            while !seen.ends_with(b"\r\n") {
                if stream.read(&mut byte).unwrap_or(0) == 0 {
                    break;
                }
                seen.push(byte[0]);
            }
            String::from_utf8_lossy(&seen).trim().to_owned()
        });
        let until = Instant::now() + Duration::from_secs(10);
        let arrival = loop {
            match listening.accept(Duration::from_millis(50), &settings) {
                Ok(Some(arrival)) => break arrival,
                Ok(None) if Instant::now() < until => {}
                other => panic!("no connection arrived: {:?}", other.map(|_| ())),
            }
        };
        let _ = arrival.open();
        client.join().unwrap()
    }

    #[test]
    fn a_websocket_listener_refuses_a_browser_unless_origins_allow_it() {
        let page = "https://page.example";
        // No `origins`: a browser (it names its origin) is refused; a client that names none is served.
        assert!(upgrade_status(None, Some(page)).contains("403"));
        assert!(upgrade_status(Some(Vec::new()), Some(page)).contains("403"));
        assert!(upgrade_status(None, None).contains("101"));
        // Named origins: that one is served, another is refused.
        let listed = || Some(vec![page.to_owned()]);
        assert!(upgrade_status(listed(), Some(page)).contains("101"));
        assert!(upgrade_status(listed(), Some("https://other.example")).contains("403"));
        // `*` is the opt-out.
        let any = || Some(vec!["*".to_owned()]);
        assert!(upgrade_status(any(), Some(page)).contains("101"));
        assert!(upgrade_status(any(), None).contains("101"));
    }

    #[test]
    fn a_kept_certificate_survives_a_restart_and_is_renewed_at_half_its_validity() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("kept").join("wt.pem");
        let heard = Arc::new(Mutex::new(Vec::<String>::new()));
        let kept = || {
            let heard = Arc::clone(&heard);
            let renewed: Renewed =
                Arc::new(move |hash: &str| heard.lock().unwrap().push(hash.to_owned()));
            // Certificates count in whole seconds, so a short validity loses much of its half to that.
            MadeCertificate::kept(
                &path,
                Duration::from_secs(12),
                Duration::ZERO,
                Some(renewed),
            )
            .unwrap()
        };
        let first = kept();
        let hash = first.hash();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o077, 0, "the key is readable by others: {mode:o}");
        }
        drop(first);
        // A restart serves the same certificate.
        let again = kept();
        assert_eq!(again.hash(), hash);
        assert!(heard.lock().unwrap().is_empty());
        // Half spent: the next connection gets a new one, and the event fires.
        thread::sleep(Duration::from_millis(6300));
        let _ = again.config();
        assert_ne!(again.hash(), hash);
        assert_eq!(heard.lock().unwrap().as_slice(), [again.hash()]);
        // And a restart after that serves the renewed one.
        assert_eq!(kept().hash(), again.hash());
    }

    #[test]
    fn two_binds_over_one_store_serve_one_certificate() {
        let dir = tempfile::tempdir().unwrap();
        let entry = ListenConfig {
            endpoint: "webtransport://127.0.0.1:0".to_owned(),
            ..ListenConfig::default()
        };
        let settings = Settings::default();
        let store = CertificateStore::new(dir.path());
        let hash = |store: Option<&CertificateStore>| {
            let (listening, _) = Listening::bind_with(&entry, &settings, store).expect("binds");
            listening.certificate_hash().expect("a certificate")
        };
        assert_eq!(hash(Some(&store)), hash(Some(&store)));
        assert_ne!(hash(None), hash(None));
    }

    #[test]
    fn a_made_certificate_is_replaced_when_half_its_validity_has_passed() {
        let made = MadeCertificate::new(Duration::from_secs(4), Duration::ZERO).unwrap();
        let first = made.hash();
        assert!(first.starts_with("sha256:") && first.len() == "sha256:".len() + 64);
        // The same certificate serves until it is half spent.
        let _ = made.config();
        assert_eq!(made.hash(), first);
        thread::sleep(Duration::from_millis(2300));
        let _ = made.config();
        assert_ne!(made.hash(), first, "the certificate was not renewed");
    }
}
