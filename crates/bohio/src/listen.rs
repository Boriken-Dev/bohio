//! Where a host accepts links: one [`Listener`] per `[[listen]]` entry, whatever its carrier, and those of the endpoints on this
//! machine alone.
//!
//! The listeners are [`cabuya::address`]'s; what is here is how an entry of the configuration sets one up, and what the node says of
//! what a listener tells. Each yields unproven channels; the proof, the link and the engines that follow are the same for every one.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use bohio_client::dial::{Address, Carrier, Carriers, Place, SerialOptions, sockets};
use bohio_client::link::Settings;
use cabuya::address::{ListenEvent, Listener, Listening, Origins, Told};
use coqui_peer::storage::Folder;
use rustls::pki_types::CertificateDer;
use rustls::pki_types::pem::PemObject as _;

use crate::config::ListenConfig;
use crate::link::{NodeEvent, NodeEvents};
use crate::node::NodeError;

/// The origins a `ws`, `wss` or `webtransport` listener serves: those the entry lists, every browser's when it lists `*`, and no
/// browser's when it lists none. A client that names no origin (a program, not a page) is served either way.
fn origins(config: &ListenConfig) -> Origins {
    match config.origins.as_deref() {
        Some(listed) if listed.iter().any(|origin| origin == "*") => Origins::Any,
        Some(listed) if !listed.is_empty() => Origins::These(listed.to_vec()),
        _ => Origins::None,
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

/// What every listener of a node has from its settings. A serial port that is not there yet is waited for: an adapter may be plugged
/// in after the node has started.
fn listening(settings: &Settings, told: Told) -> Listening {
    let mut listening = Listening::default();
    listening.carriers = Carriers::of(Carrier::ALL);
    listening.limits = settings.channel_limits();
    listening.sockets = sockets();
    listening.poll = settings.accept_poll;
    listening.reopen = settings.serial_reopen;
    listening.absent_line = true;
    listening.told = told;
    listening
}

/// Logs what the listener of `endpoint` tells, and hands `events` a renewed certificate.
fn told(endpoint: &str, events: Option<Arc<dyn NodeEvents>>) -> Told {
    let endpoint = endpoint.to_owned();
    Told::new(move |event| match event {
        ListenEvent::NotTaken(why) => {
            tracing::debug!(%endpoint, "a connection was not taken: {why}")
        }
        ListenEvent::OutOfResources(why) => {
            tracing::warn!(%endpoint, "a connection was not taken, the host is out of resources: {why}");
        }
        ListenEvent::CertificateRenewed(hash) => {
            tracing::info!(%endpoint, certificate = %hash, "a new WebTransport certificate was made");
            if let Some(events) = &events {
                events.event(&NodeEvent::CertificateRenewed {
                    endpoint: endpoint.clone(),
                    hash: hash.clone(),
                });
            }
        }
        // The old one still serves until it expires; the next connection tries again.
        ListenEvent::CertificateNotMade(why) => {
            tracing::warn!(%endpoint, "a new WebTransport certificate was not made: {why}");
        }
        ListenEvent::LineLost(why) => {
            tracing::info!(%endpoint, "the serial port cannot be opened, and is tried again: {why}");
        }
        other => tracing::debug!(%endpoint, "{other:?}"),
    })
}

/// Listens where `config` says, with the settings of its carrier from its keys. The address with the port it got is
/// [`Listener::address`]. A certificate a `webtransport` entry makes for itself is kept in `store`: a restart then serves the same
/// certificate (the same hash) until it is half spent.
///
/// # Errors
///
/// [`NodeError::Listen`] for an endpoint that does not parse, is not one to listen on, or cannot be bound.
pub fn bind(
    config: &ListenConfig,
    settings: &Settings,
    store: Option<&CertificateStore>,
) -> Result<Listener, NodeError> {
    let fail = |reason: String| NodeError::Listen {
        endpoint: config.endpoint.clone(),
        reason,
    };
    let address = address(config).map_err(fail)?;
    let events = store.and_then(|store| store.events.clone());
    let mut listening = listening(settings, told(&config.endpoint, events));
    listening.socket_mode = config.socket_mode.map(|mode| mode.0);
    listening.remote_clients = config.remote_clients.unwrap_or_default();
    listening.origins = origins(config);
    match (&config.tls_cert, &config.tls_key) {
        (Some(certificate), Some(key)) => {
            if address.carrier() == Carrier::WebTransport {
                warn_of_pinning(certificate);
            }
            listening.certificate = Some((certificate.clone(), key.clone()));
        }
        (None, None) if address.carrier() == Carrier::WebTransport => {
            made(config, store, &mut listening).map_err(fail)?;
        }
        (None, None) if !address.to_string().starts_with("wss:") => {}
        _ => {
            return Err(fail(format!(
                "`{}` needs tls_cert and tls_key: set them on its [[listen]] entry",
                config.endpoint
            )));
        }
    }
    listening.mtu = config
        .web_mtu()
        .map_err(|(key, reason)| fail(format!("{key} {reason}")))?;
    if address.carrier() == Carrier::Stdio {
        return Err(fail(
            "a program is started to dial a host; to serve on standard input and output run `bohio serve --stdio`".to_owned(),
        ));
    }
    Listener::bind(&address, &listening).map_err(|error| fail(error.to_string()))
}

/// The address of `config`: without a path, as a web listener serves every one, and with the settings of a serial line that the
/// entry's keys give and its query does not.
fn address(config: &ListenConfig) -> Result<Address, String> {
    let address = Address::parse(&config.endpoint).map_err(|error| error.to_string())?;
    let text = match address.place() {
        Place::WebSocket(url) | Place::WebTransport(url) => {
            if matches!(url.path(), "" | "/") && url.query().is_none() {
                return Ok(address);
            }
            tracing::warn!(endpoint = %address, "the path of a listener's endpoint is not used: it serves every path");
            let mut url = url.clone();
            url.set_path("");
            url.set_query(None);
            url.to_string()
        }
        Place::Serial { options, .. } => {
            config
                .serial_options()
                .map_err(|(key, reason)| format!("{key}: {reason}"))?;
            let mut text = config.endpoint.clone();
            for (key, value) in config.serial_settings() {
                if !is_set(options, key) {
                    text.push(if text.contains('?') { '&' } else { '?' });
                    text.push_str(&format!("{key}={value}"));
                }
            }
            text
        }
        _ => return Ok(address),
    };
    Address::parse(&text).map_err(|error| error.to_string())
}

/// Whether `options` has the setting `key`.
fn is_set(options: &SerialOptions, key: &str) -> bool {
    match key {
        "baud" => options.baud.is_some(),
        "data_bits" => options.data_bits.is_some(),
        "parity" => options.parity.is_some(),
        "stop_bits" => options.stop_bits.is_some(),
        _ => options.flow_control.is_some(),
    }
}

/// Sets up the certificate a `webtransport` listener makes for itself: ECDSA P-256, valid for the days the entry gives, so a browser
/// can pin it by its hash (`serverCertificateHashes`), and made anew when half of them have passed.
fn made(
    config: &ListenConfig,
    store: Option<&CertificateStore>,
    listening: &mut Listening,
) -> Result<(), String> {
    let days = u64::from(config.tls_valid_days.unwrap_or(DEFAULT_CERTIFICATE_DAYS));
    if days > BROWSER_PIN_DAYS {
        tracing::warn!(
            "the WebTransport certificate is valid for {days} days: a browser will not accept it pinned by its hash, which takes at most {BROWSER_PIN_DAYS}"
        );
    }
    let validity = Duration::from_secs(days * 24 * 3600);
    let backdate = config.tls_backdate.map_or(DEFAULT_BACKDATE, |span| span.0);
    listening.made.backdate = backdate;
    // The days count from the certificate's start, as a browser counts them.
    listening.made.valid_for = validity
        .checked_sub(backdate)
        .filter(|left| !left.is_zero())
        .ok_or("tls_backdate leaves nothing of tls_valid_days")?;
    if let Some(store) = store {
        let file = store.file(&config.endpoint, validity);
        let (folder, name) = Folder::of_file(&file).map_err(|error| {
            format!(
                "{}: the certificate cannot be kept: {error}",
                file.display()
            )
        })?;
        listening.made.keep = Some((Arc::new(folder), name));
    }
    Ok(())
}

/// Says when a browser would not accept the certificate in `file` pinned by its hash. A file that cannot be read is the listener's to
/// refuse.
fn warn_of_pinning(file: &Path) {
    if let Ok(certificate) = CertificateDer::from_pem_file(file)
        && let Some(problem) = browser_pin_problem(&certificate)
    {
        tracing::warn!(certificate = %file.display(), "a browser will not accept this WebTransport certificate pinned by its hash: {problem}");
    }
}

/// Listens on `endpoint`, a pipe or a socket of this machine; `what` names the endpoint for a person, and `set` says who may come.
pub(crate) fn bind_local(
    endpoint: &str,
    what: &str,
    settings: &Settings,
    set: impl FnOnce(&Address, &mut Listening) -> Result<(), String>,
) -> Result<Listener, NodeError> {
    let fail = |reason: String| NodeError::Listen {
        endpoint: endpoint.to_owned(),
        reason,
    };
    let address = local(endpoint, what).map_err(fail)?;
    let mut listening = listening(settings, told(endpoint, None));
    set(&address, &mut listening).map_err(fail)?;
    Listener::bind(&address, &listening).map_err(|error| fail(error.to_string()))
}

/// `endpoint` as the address of a pipe or a socket of this machine.
pub(crate) fn local(endpoint: &str, what: &str) -> Result<Address, String> {
    let address = Address::parse(endpoint).map_err(|error| error.to_string())?;
    if address.carrier() == Carrier::Pipe {
        Ok(address)
    } else {
        Err(format!("the {what} endpoint is a `pipe://` one"))
    }
}

#[cfg(test)]
mod tests {
    use std::thread;
    use std::time::Instant;

    use coqui_peer_tls::Identity;

    use super::*;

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
        let listener = bind(&entry, &settings, None).expect("binds");
        let Place::WebSocket(url) = listener.address().place() else {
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
            match listener.accept(Duration::from_millis(50)) {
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

    fn web_transport() -> ListenConfig {
        ListenConfig {
            endpoint: "webtransport://127.0.0.1:0".to_owned(),
            ..ListenConfig::default()
        }
    }

    #[test]
    fn two_binds_over_one_store_serve_one_certificate_with_the_validity_of_the_entry() {
        let dir = tempfile::tempdir().unwrap();
        let store = CertificateStore::new(dir.path().join("certificates"));
        let hash = |store: Option<&CertificateStore>| {
            bind(&web_transport(), &Settings::default(), store)
                .expect("binds")
                .certificate_hash()
                .expect("a certificate")
        };
        let first = hash(Some(&store));
        assert_eq!(first, hash(Some(&store)));
        assert_ne!(hash(None), hash(None));

        let days = Duration::from_secs(u64::from(DEFAULT_CERTIFICATE_DAYS) * 24 * 3600);
        let kept =
            CertificateDer::from_pem_file(store.file(&web_transport().endpoint, days)).unwrap();
        assert_eq!(coqui_peer::PeerId::of(&kept).to_string(), first);
        let (_, certificate) = x509_parser::parse_x509_certificate(&kept).unwrap();
        let validity = certificate.validity();
        assert_eq!(
            validity.not_after.timestamp() - validity.not_before.timestamp(),
            i64::try_from(days.as_secs()).unwrap()
        );
    }

    #[test]
    fn a_certificate_an_older_node_kept_keeps_its_hash() {
        let dir = tempfile::tempdir().unwrap();
        let store = CertificateStore::new(dir.path());
        let days = Duration::from_secs(u64::from(DEFAULT_CERTIFICATE_DAYS) * 24 * 3600);
        // As it was made and written before: valid for the days from an hour ago.
        let older = Identity::builder()
            .not_before(std::time::SystemTime::now() - DEFAULT_BACKDATE)
            .valid_for(days)
            .generate()
            .unwrap();
        let (folder, name) = Folder::of_file(store.file(&web_transport().endpoint, days)).unwrap();
        assert!(older.create(&folder, &name).unwrap());
        let listener = bind(&web_transport(), &Settings::default(), Some(&store)).unwrap();
        assert_eq!(
            listener.certificate_hash(),
            Some(older.fingerprint().to_string())
        );
    }

    #[test]
    fn a_certificate_that_would_be_over_when_it_is_made_is_refused() {
        let mut entry = web_transport();
        entry.tls_valid_days = Some(1);
        entry.tls_backdate = Some(crate::config::Span(Duration::from_secs(48 * 3600)));
        let error = bind(&entry, &Settings::default(), None).unwrap_err();
        assert!(error.to_string().contains("tls_backdate"), "{error}");
    }

    #[test]
    fn a_path_a_web_listener_does_not_use_does_not_keep_it_from_listening() {
        let entry = ListenConfig {
            endpoint: "ws://127.0.0.1:0/bohio".to_owned(),
            ..ListenConfig::default()
        };
        let listener = bind(&entry, &Settings::default(), None).unwrap();
        assert!(!listener.address().to_string().contains("bohio"));
    }

    #[test]
    fn a_serial_line_takes_what_its_query_leaves_out_from_the_keys() {
        let entry = ListenConfig {
            endpoint: "serial:///dev/ttyS1?baud=9600".to_owned(),
            baud: Some(300),
            parity: Some("even".to_owned()),
            ..ListenConfig::default()
        };
        let text = address(&entry).unwrap().to_string();
        assert_eq!(text, "serial:///dev/ttyS1?baud=9600&parity=even");
        let bare = ListenConfig {
            endpoint: "serial://COM3".to_owned(),
            stop_bits: Some(2),
            ..ListenConfig::default()
        };
        assert_eq!(
            address(&bare).unwrap().to_string(),
            "serial://COM3?stop_bits=2"
        );
    }

    #[test]
    fn a_serial_port_that_is_not_there_yet_does_not_keep_the_node_from_starting() {
        let entry = ListenConfig {
            endpoint: "serial://bohio-no-such-port".to_owned(),
            ..ListenConfig::default()
        };
        let listener = bind(&entry, &Settings::default(), None).unwrap();
        assert!(listener.accept(Duration::from_millis(1)).unwrap().is_none());
    }
}
