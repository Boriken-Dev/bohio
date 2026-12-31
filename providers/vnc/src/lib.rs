//! `bohio-vnc`: a machine that speaks VNC (RFB, RFC 6143), and the console of a Dell server, which is VNC inside, as
//! Bohío desktop sources.
//!
//! A login is the strongest both sides know. Most servers encrypt nothing but the password, if that: a session that can be
//! read on the way says so in a notice, `not_encrypted`.
//!
//! What a server is known by is its RSA key or its certificate. One that is not known yet is asked about, before any
//! password is; without anybody to ask it is refused, unless the settings name its `fingerprint`.

mod asking;
mod far;
mod idrac;
mod over;
mod plain;
mod screen;
mod session;
mod sound;
mod web;

pub use idrac::{Idrac, IdracConfig};
pub use over::open_over;
pub use web::Bytestream;

use bohio_api::ask::Nobody;
use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::guatiao::{FromValue, Provider, Schema, Secret, Status, ToValue};
use bohio_api::model::{DesktopOpen, SourceInfo};
use bohio_api::{Asker, DesktopSession, DesktopSource, Interval, vocab};
use coqui_syshttp::tls::Trust;

/// `[source.<name>]` of a VNC server. Every key but `host` is optional.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::bohio_api::guatiao)]
pub struct VncConfig {
    /// The machine: a name or an address.
    #[schema(title = "Address")]
    pub host: String,
    /// Its TCP port. Default `5900`.
    #[map(default = 5900)]
    #[schema(title = "Port")]
    pub port: u16,
    /// Where to connect in place of `host` and `port` (`HOST:PORT`): a forwarded port or a relay. The machine is still
    /// called, and its key or certificate checked, by `host` and `port`. Default none.
    #[schema(title = "Connect to", advanced)]
    pub connect_to: Option<String>,
    /// The path of the WebSocket that carries the screen, such as `/websockify`, where a web server or a gateway offers it that
    /// way. It is encrypted unless `tls` is `off`. Default none.
    #[schema(title = "Path of its WebSocket", advanced)]
    pub web_path: Option<String>,
    /// The account, for a server that has accounts. It is asked for when it is needed and not here.
    #[schema(title = "User name")]
    pub user: Option<String>,
    /// The password. It is asked for when it is not here, when the server wants an account that `user` does not name, and when it
    /// was refused.
    #[schema(title = "Password", sensitive)]
    pub password: Option<Secret<String>>,
    /// Whether the connection is encrypted with a certificate, and what that is checked against: `auto`, the
    /// authorities this system trusts, and not encrypted that way where the server has no certificate; `system`, the same authorities, and
    /// nothing else where the server offers this encryption; `ca`, the ones in `ca_file`; `insecure`, nothing; `off`.
    /// Default `auto`.
    #[map(default = "auto".to_owned())]
    #[schema(title = "Encryption")]
    pub tls: String,
    /// The authorities of `tls = "ca"`: a PEM file.
    #[schema(title = "Authorities' file")]
    pub ca_file: Option<String>,
    /// The key or certificate the server must have, as `sha256:HEX`. It is then trusted, and another one is refused, as is
    /// a server that shows none.
    #[schema(title = "Fingerprint")]
    pub fingerprint: Option<String>,
    /// Whether others who watch the same desktop stay. Default true.
    #[map(default = true)]
    #[schema(title = "Others may stay")]
    pub shared: bool,
    /// What to sign in with where the server takes several: `any`, whatever is best protected; `password`, the server's own
    /// password; `account`, a user name and a password. macOS shows the desktop at its screen to the first and a user's own
    /// to the second. Default `any`.
    #[map(default = "any".to_owned())]
    #[schema(title = "Sign in with", advanced)]
    pub sign_in: String,
    /// Whether the user name and the password may go to a server that takes them only without encryption, where anybody on
    /// the way can read them. Default false.
    #[map(default)]
    #[schema(title = "Login may go unprotected", advanced)]
    pub exposed_login: bool,
    /// How good a picture the server may send as JPEG, for a slow connection: from 0, the smallest, to 9. Every pixel is
    /// exact without it.
    #[schema(title = "Picture quality", advanced)]
    pub quality: Option<u8>,
    /// How long the connection may take, up to the first picture and without the time questions stand (`10s`, `500ms`; a
    /// bare number is seconds). Not zero. Default `15s`.
    #[map(default = Interval::from_secs(15))]
    #[schema(title = "Time to connect", advanced)]
    pub connect_timeout: Interval,
}

pub(crate) fn refuse(message: &str) -> ProviderError {
    ProviderError::new(Status::GUATIAO_ERR_BAD_VALUE, message)
}

pub(crate) fn not_configured() -> ProviderError {
    ProviderError::new(Status::GUATIAO_ERR_NULL, "no machine is configured")
}

/// The authorities that the settings name in a word.
pub(crate) fn authorities(tls: &str) -> Option<Trust> {
    match tls {
        "system" => Some(Trust::System),
        "insecure" => Some(Trust::Disabled),
        _ => None,
    }
}

/// The settings both sources have.
pub(crate) struct Place<'a> {
    pub(crate) host: &'a str,
    pub(crate) port: u16,
    pub(crate) limit: Interval,
    pub(crate) tls: &'a str,
    pub(crate) ca_file: Option<&'a str>,
    pub(crate) fingerprint: Option<&'a str>,
}

impl Place<'_> {
    /// Checks them, and answers the authorities of `ca_file` when they are what counts.
    pub(crate) fn checked(&self) -> Result<Option<Trust>, ProviderError> {
        if self.host.is_empty() {
            return Err(refuse("host names no machine"));
        }
        if self.port == 0 {
            return Err(refuse("port is 0"));
        }
        if self.limit.get().is_zero() {
            return Err(refuse(
                "connect_timeout is a time above zero, such as 5s or 500ms",
            ));
        }
        if let Some(fingerprint) = self.fingerprint {
            let digits = fingerprint.strip_prefix("sha256:").unwrap_or_default();
            if digits.len() != 64 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(refuse("fingerprint is sha256: and 64 hexadecimal digits"));
            }
            if self.tls == "insecure" {
                return Err(refuse(
                    "with tls = \"insecure\" no fingerprint is looked at",
                ));
            }
        }
        match (self.tls, self.ca_file) {
            ("ca", Some(file)) => {
                let pem = std::fs::read(file).map_err(|why| refuse(&format!("{file}: {why}")))?;
                let trust = Trust::roots_from_pem(&pem);
                Ok(Some(
                    trust.map_err(|why| refuse(&format!("{file}: {why}")))?,
                ))
            }
            ("ca", None) => Err(refuse("tls = \"ca\" needs a ca_file")),
            (_, Some(_)) => Err(refuse("ca_file goes with tls = \"ca\"")),
            (_, None) => Ok(None),
        }
    }
}

/// How a VNC server's certificate is checked.
#[derive(Clone)]
pub(crate) enum Tls {
    /// Against the system's authorities, and `Off` for a server that has no certificate.
    Auto,
    Off,
    Against(Trust),
}

/// A machine reached with VNC. Each session is a connection of its own.
#[derive(Default, Provider)]
#[provider(
    DesktopSource,
    id = "vnc",
    name = "VNC",
    crate = ::bohio_api::guatiao,
    config = VncConfig
)]
pub struct Vnc {
    config: Option<(VncConfig, Tls)>,
}

impl TryFrom<VncConfig> for Vnc {
    type Error = ProviderError;

    fn try_from(config: VncConfig) -> Result<Self, Self::Error> {
        let own = Place {
            host: &config.host,
            port: config.port,
            limit: config.connect_timeout,
            tls: &config.tls,
            ca_file: config.ca_file.as_deref(),
            fingerprint: config.fingerprint.as_deref(),
        }
        .checked()?;
        plain::sign_in(&config.sign_in)?;
        if config.quality.is_some_and(|quality| quality > 9) {
            return Err(refuse("quality is from 0 to 9"));
        }
        if let Some(text) = &config.connect_to {
            bohio_api::connect_to(text)?;
        }
        if let Some(path) = &config.web_path {
            web::request(&session::machine_at(&config.host, config.port), path)?;
        }
        let tls = match (config.tls.as_str(), own) {
            (_, Some(own)) => Tls::Against(own),
            ("auto", _) => Tls::Auto,
            ("off", _) => Tls::Off,
            (other, _) => Tls::Against(
                authorities(other)
                    .ok_or_else(|| refuse("tls is auto, off, system, ca or insecure"))?,
            ),
        };
        Ok(Self {
            config: Some((config, tls)),
        })
    }
}

impl DesktopSource for Vnc {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        use vocab::desktop as word;
        Ok(SourceInfo::new(
            "vnc",
            &[
                word::CAPTURE,
                word::INPUT,
                word::CLIPBOARD,
                word::NEWS,
                word::POINTER_PICTURE,
                word::RESIZE,
                word::REFRESH,
                word::ASKS,
                word::SOUND,
            ],
            &[word::LOCK_DETECTION, word::MULTI_DISPLAY],
        ))
    }

    fn open(&self) -> Result<Object<dyn DesktopSession>, ProviderError> {
        self.open_with(DesktopOpen::default(), Asker::into_object(Nobody))
    }

    fn open_with(
        &self,
        request: DesktopOpen,
        asker: Object<dyn Asker>,
    ) -> Result<Object<dyn DesktopSession>, ProviderError> {
        let (config, tls) = self.config.as_ref().ok_or_else(not_configured)?;
        Ok(plain::Plan::open(config, tls, &request, asker)?.into_object())
    }
}

bohio_api::guatiao::local_providers!(
    id = "bohio-vnc",
    version = env!("CARGO_PKG_VERSION"),
    providers = [Vnc, Idrac]
);
