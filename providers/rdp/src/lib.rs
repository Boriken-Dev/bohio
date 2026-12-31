//! `bohio-rdp`: the desktop of a machine that speaks RDP, the desktop of Windows, as a Bohío desktop source.
//!
//! The connection is always TLS with network level authentication (CredSSP), bound to the server's key. A Windows machine
//! signs its own certificate, so one that is not known yet is asked about, before any password is; without anybody to
//! ask it is refused, unless the settings name its `fingerprint`.
//!
//! A password that the server turned down is never tried again by itself: a wrong one may lock an account or a network
//! address. Whoever opens is asked for another, three tries in all.

mod asking;
mod bounds;
mod clipboard;
mod connect;
mod failure;
mod far;
mod graphics;
mod input;
mod kdc;
mod link;
mod screen;
mod session;
mod sound;

use bohio_api::ask::Nobody;
use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::guatiao::{FromValue, Provider, Schema, Secret, Status, ToValue};
use bohio_api::model::{DesktopOpen, SourceInfo};
use bohio_api::sign_in::SharedPassword;
use bohio_api::{Asker, DesktopSession, DesktopSource, Interval, vocab};
use coqui_syshttp::tls::Trust;

/// The smallest and the largest side of a desktop, in pixels.
const SIDES: std::ops::RangeInclusive<u16> = 200..=8192;

/// `[source.<name>]` of an RDP server. Every key but `host` is optional.
#[derive(ToValue, FromValue, Schema, Debug, Clone)]
#[map(crate = ::bohio_api::guatiao)]
#[non_exhaustive]
pub struct RdpConfig {
    /// The machine: a name or an address.
    #[schema(title = "Address", destination)]
    pub host: String,
    /// Its TCP port. Default `3389`.
    #[map(default = 3389)]
    #[schema(title = "Port", destination)]
    pub port: u16,
    /// Where to connect in place of `host` and `port` (`HOST:PORT`): a forwarded port or a relay. The machine is still
    /// called, and its certificate checked, by `host` and `port`; a Kerberos server is dialled as `kdc` says. Default none.
    #[schema(title = "Connect to", destination, advanced)]
    pub connect_to: Option<String>,
    /// The account: a name, `DOMAIN\name` or `name@domain`. Asked for when absent.
    #[schema(title = "User name")]
    pub user: Option<String>,
    /// The account's password. Asked for when absent, where somebody can be asked.
    #[schema(title = "Password", sensitive)]
    pub password: Option<Secret<String>>,
    /// The domain of the account, when `user` does not name it.
    #[schema(title = "Domain")]
    pub domain: Option<String>,
    /// How the account signs in: `ntlm` or `kerberos`, which needs `kdc`. Kerberos cannot name a machine by its address,
    /// so to an address it goes on with NTLM and says so. Default `ntlm`.
    #[map(default = "ntlm".to_owned())]
    #[schema(title = "Sign-in method", destination)]
    pub auth: String,
    /// The Kerberos key distribution center: a name or an address, with an optional port (default 88) and an optional
    /// `tcp://` or `udp://` in front.
    #[schema(title = "Kerberos server", destination)]
    pub kdc: Option<String>,
    /// What the certificate is checked against: `system`, the authorities this system trusts; `ca`, the ones in
    /// `ca_file`; `insecure`, nothing. One that does not hold is asked about. Default `system`.
    #[map(default = "system".to_owned())]
    #[schema(title = "Certificate check", destination)]
    pub tls: String,
    /// The authorities of `tls = "ca"`: a PEM file.
    #[schema(title = "Authorities' file", destination)]
    pub ca_file: Option<String>,
    /// The certificate the server must have, as `sha256:HEX`. It is then trusted, and another one is refused.
    #[schema(title = "Fingerprint", destination)]
    pub fingerprint: Option<String>,
    /// The width of the desktop in pixels, 200 to 8192; an odd one is made even. Default `1920`.
    #[map(default = 1920)]
    #[schema(title = "Width")]
    pub width: u16,
    /// The height of the desktop in pixels, 200 to 8192. Default `1080`.
    #[map(default = 1080)]
    #[schema(title = "Height")]
    pub height: u16,
    /// Whether the machine's sound is asked for. It is agreed as the connection is made. Default false.
    #[map(default)]
    #[schema(title = "Sound")]
    pub sound: bool,
    /// Whether the server may draw through the graphics pipeline channel. Turned off for one that draws wrongly with
    /// it. Default true.
    #[map(default = true)]
    #[schema(title = "Graphics pipeline", advanced)]
    pub graphics: bool,
    /// How long the connection may take, up to the first picture and without the time questions stand (`10s`, `500ms`; a
    /// bare number is seconds). Not zero. Default `30s`.
    #[map(default = Interval::from_secs(30))]
    #[schema(title = "Time to connect", advanced)]
    pub connect_timeout: Interval,
}

impl RdpConfig {
    /// The settings of a server at `host`, everything else as it is when left out.
    #[must_use]
    pub fn at(host: &str) -> Self {
        Self {
            host: host.to_owned(),
            port: 3389,
            connect_to: None,
            user: None,
            password: None,
            domain: None,
            auth: "ntlm".to_owned(),
            kdc: None,
            tls: "system".to_owned(),
            ca_file: None,
            fingerprint: None,
            width: 1920,
            height: 1080,
            sound: false,
            graphics: true,
            connect_timeout: Interval::from_secs(30),
        }
    }
}

pub(crate) fn refuse(message: &str) -> ProviderError {
    ProviderError::new(Status::GUATIAO_ERR_BAD_VALUE, message)
}

/// The settings, checked. It has no `Debug`: it holds the password.
#[derive(Clone)]
pub(crate) struct Settings {
    pub(crate) host: String,
    pub(crate) port: u16,
    /// Where it connects in place of them.
    pub(crate) connect_to: Option<(String, u16)>,
    pub(crate) user: Option<String>,
    pub(crate) password: Option<Secret<String>>,
    /// The password shared with other clients of the account, which then stands for `password`.
    pub(crate) shared: Option<SharedPassword>,
    pub(crate) domain: Option<String>,
    /// The Kerberos key distribution center, when Kerberos is to be used.
    pub(crate) kdc: Option<kdc::Center>,
    pub(crate) trust: Trust,
    /// In lower case.
    pub(crate) fingerprint: Option<String>,
    pub(crate) width: u16,
    pub(crate) height: u16,
    pub(crate) sound: bool,
    pub(crate) graphics: bool,
    pub(crate) limit: std::time::Duration,
}

impl TryFrom<RdpConfig> for Settings {
    type Error = ProviderError;

    fn try_from(config: RdpConfig) -> Result<Self, Self::Error> {
        let host = config
            .host
            .strip_prefix('[')
            .and_then(|host| host.strip_suffix(']'))
            .unwrap_or(&config.host)
            .to_owned();
        if host.is_empty() || host.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(refuse("host names no machine"));
        }
        if config.port == 0 {
            return Err(refuse("port is 0"));
        }
        if config.connect_timeout.get().is_zero() {
            return Err(refuse(
                "connect_timeout is a time above zero, such as 5s or 500ms",
            ));
        }
        if !SIDES.contains(&config.width) || !SIDES.contains(&config.height) {
            return Err(refuse("width and height are 200 to 8192 pixels"));
        }
        let kdc = match (config.auth.as_str(), config.kdc.as_deref()) {
            ("ntlm", None) => None,
            ("ntlm", Some(_)) => return Err(refuse("kdc goes with auth = \"kerberos\"")),
            ("kerberos", Some(kdc)) => Some(kdc::Center::read(kdc)?),
            ("kerberos", None) => return Err(refuse("auth = \"kerberos\" needs a kdc")),
            _ => return Err(refuse("auth is ntlm or kerberos")),
        };
        if let Some(fingerprint) = &config.fingerprint {
            let digits = fingerprint.strip_prefix("sha256:").unwrap_or_default();
            if digits.len() != 64 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(refuse("fingerprint is sha256: and 64 hexadecimal digits"));
            }
            if config.tls == "insecure" {
                return Err(refuse(
                    "with tls = \"insecure\" no fingerprint is looked at",
                ));
            }
        }
        let trust = match (config.tls.as_str(), config.ca_file.as_deref()) {
            ("ca", Some(file)) => {
                let pem = std::fs::read(file).map_err(|why| refuse(&format!("{file}: {why}")))?;
                Trust::roots_from_pem(&pem).map_err(|why| refuse(&format!("{file}: {why}")))?
            }
            ("ca", None) => return Err(refuse("tls = \"ca\" needs a ca_file")),
            (_, Some(_)) => return Err(refuse("ca_file goes with tls = \"ca\"")),
            ("system", None) => Trust::System,
            ("insecure", None) => Trust::Disabled,
            _ => return Err(refuse("tls is system, ca or insecure")),
        };
        let given = |value: Option<String>| value.filter(|value| !value.is_empty());
        Ok(Self {
            host,
            port: config.port,
            connect_to: config
                .connect_to
                .as_deref()
                .map(bohio_api::connect_to)
                .transpose()?,
            user: given(config.user),
            password: config
                .password
                .filter(|password| !password.expose().is_empty()),
            shared: None,
            domain: given(config.domain),
            kdc,
            trust,
            fingerprint: config.fingerprint.map(|print| print.to_ascii_lowercase()),
            width: config.width & !1,
            height: config.height,
            sound: config.sound,
            graphics: config.graphics,
            limit: config.connect_timeout.get(),
        })
    }
}

/// A machine reached with RDP. Each session is a connection of its own.
#[derive(Default, Provider)]
#[provider(
    DesktopSource,
    id = "rdp",
    name = "RDP",
    crate = ::bohio_api::guatiao,
    config = RdpConfig
)]
pub struct Rdp {
    settings: Option<Settings>,
}

impl TryFrom<RdpConfig> for Rdp {
    type Error = ProviderError;

    fn try_from(config: RdpConfig) -> Result<Self, Self::Error> {
        Ok(Self {
            settings: Some(config.try_into()?),
        })
    }
}

impl Rdp {
    /// A source whose password is `password`, shared with the other clients of the account: `config`'s own is not read.
    /// One that has none yet is asked for, after the machine's certificate, and set in it. One a server turned down is
    /// not sent again, by this source or by another client.
    ///
    /// # Errors
    ///
    /// As the settings conversion.
    pub fn with_password(
        mut config: RdpConfig,
        password: SharedPassword,
    ) -> Result<Self, ProviderError> {
        config.password = None;
        let mut settings = Settings::try_from(config)?;
        settings.shared = Some(password);
        Ok(Self {
            settings: Some(settings),
        })
    }
}

impl DesktopSource for Rdp {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        use vocab::desktop as word;
        Ok(SourceInfo::new(
            "rdp",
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
        let settings = self.settings.as_ref().ok_or_else(|| {
            ProviderError::new(Status::GUATIAO_ERR_NULL, "no machine is configured")
        })?;
        Ok(session::Session::open(settings, &request, asker)?.into_object())
    }
}

bohio_api::guatiao::local_providers!(
    id = "bohio-rdp",
    version = env!("CARGO_PKG_VERSION"),
    providers = [Rdp]
);

#[cfg(test)]
mod tests {
    use super::*;

    fn refused(change: impl FnOnce(&mut RdpConfig)) -> String {
        let mut config = RdpConfig::at("attic");
        change(&mut config);
        match Settings::try_from(config) {
            Ok(_) => panic!("accepted"),
            Err(why) => why.to_string(),
        }
    }

    #[test]
    fn settings_that_cannot_work_are_refused() {
        assert!(refused(|c| c.host = String::new()).contains("host"));
        assert!(refused(|c| c.port = 0).contains("port"));
        assert!(refused(|c| c.width = 100).contains("200"));
        assert!(refused(|c| c.height = 9000).contains("8192"));
        assert!(refused(|c| c.auth = "basic".to_owned()).contains("ntlm"));
        assert!(refused(|c| c.auth = "kerberos".to_owned()).contains("kdc"));
        assert!(refused(|c| c.kdc = Some("dc".to_owned())).contains("kerberos"));
        assert!(refused(|c| c.tls = "off".to_owned()).contains("tls"));
        assert!(refused(|c| c.tls = "ca".to_owned()).contains("ca_file"));
        assert!(refused(|c| c.fingerprint = Some("sha256:12".to_owned())).contains("64"));
        assert!(
            refused(|c| {
                c.fingerprint = Some(format!("sha256:{}", "a".repeat(64)));
                c.tls = "insecure".to_owned();
            })
            .contains("insecure")
        );
    }

    #[test]
    fn a_width_is_made_even() {
        let mut config = RdpConfig::at("[fe80::1]");
        config.width = 1001;
        let settings = Settings::try_from(config).unwrap();
        assert_eq!((settings.width, settings.host.as_str()), (1000, "fe80::1"));
    }

    #[test]
    fn the_settings_never_show_the_password() {
        let mut config = RdpConfig::at("attic");
        config.password = Some(Secret::new("hunter2".to_owned()));
        let shown = format!("{config:?}");
        assert!(!shown.contains("hunter2"), "{shown}");
    }
}
