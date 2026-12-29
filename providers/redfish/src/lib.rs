//! `bohio-redfish`: the servers behind a management controller (a BMC) that speaks Redfish (DMTF DSP0266), as
//! Bohío sources: the systems it manages, as discovery; the power of one of them; and its virtual media.
//!
//! Each request carries the account by itself. No session is opened on the controller, which has few to give out.
//!
//! What a controller is known by is its certificate. One that the authorities do not vouch for is asked about, before any
//! password is sent; without anybody to ask it is refused, unless the settings name its `fingerprint`. Only a search has
//! somebody to ask: power and media need the account, and that fingerprint, in their settings.
//!
//! Redfish names no protocol for a system's console. A Dell's controller has consoles that are known, so ways to open a
//! system are told for a Dell alone.

mod bmc;
mod media;
mod model;
mod power;
mod search;
mod system;
mod trust;

use std::fmt;
use std::net::Ipv6Addr;
use std::sync::Arc;
use std::time::Duration;

use bohio_api::discovery::{DiscoverySource, Search, SearchWanted};
use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::guatiao::{FromValue, Provider, Schema, Status, ToValue};
use bohio_api::model::{MediaSlot, PowerState, SourceInfo};
use bohio_api::{Asker, Interval, MediaSource, PowerSource, vocab};
use coqui_syshttp::stream::Dialer;
use coqui_syshttp::tls::Trust;

/// `[source.<name>]` of a management controller. Every key but `host` is optional.
#[derive(ToValue, FromValue, Schema, Clone, PartialEq, Eq)]
#[map(crate = ::bohio_api::guatiao)]
pub struct RedfishConfig {
    /// The controller, not the server it manages: a name or an address.
    #[schema(title = "Address", destination)]
    pub host: String,
    /// The TCP port of its Redfish service. Default `443`.
    #[map(default = 443)]
    #[schema(title = "Port", destination)]
    pub port: u16,
    /// The account. A search asks for it when it is not here; power and media need it here.
    #[schema(title = "User name")]
    pub user: Option<String>,
    /// The password of the account. As `user`.
    #[schema(title = "Password", sensitive)]
    pub password: Option<String>,
    /// What its certificate is checked against: `system`, the authorities this system trusts; `ca`, the ones in `ca_file`; `insecure`,
    /// nothing. One that does not hold is asked about: a controller comes with one of its own making. Default `system`.
    #[map(default = "system".to_owned())]
    #[schema(title = "Certificate check", destination)]
    pub tls: String,
    /// The authorities of `tls = "ca"`: a PEM file.
    #[schema(title = "Authorities' file", destination)]
    pub ca_file: Option<String>,
    /// The certificate the controller must have, as `sha256:HEX`. It is then trusted, and another one is refused.
    #[schema(title = "Fingerprint", destination)]
    pub fingerprint: Option<String>,
    /// How long one request may take (`20s`; a bare number is seconds). Not zero. Default `20s`.
    #[map(default = Interval::from_secs(20))]
    #[schema(title = "Time for an answer", advanced)]
    pub timeout: Interval,
    /// The system that power and media are for: the `Id` the controller gives it. Not needed where it manages one.
    #[schema(title = "System")]
    pub system: Option<String>,
    /// How long a search that watches waits before it asks again. Not zero. Default `30s`.
    #[map(default = Interval::from_secs(30))]
    #[schema(title = "Look again every", advanced)]
    pub every: Interval,
}

/// Says whether there is a password, never what it is.
impl fmt::Debug for RedfishConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RedfishConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("user", &self.user)
            .field("password", &self.password.as_ref().map(|_| "***"))
            .field("tls", &self.tls)
            .field("ca_file", &self.ca_file)
            .field("fingerprint", &self.fingerprint)
            .field("timeout", &self.timeout)
            .field("system", &self.system)
            .field("every", &self.every)
            .finish()
    }
}

/// The settings, checked.
pub(crate) struct Settings {
    /// Without the brackets of an IPv6 address.
    pub(crate) host: String,
    pub(crate) port: u16,
    pub(crate) user: Option<String>,
    pub(crate) password: Option<String>,
    pub(crate) trust: Trust,
    /// In lower case.
    pub(crate) fingerprint: Option<String>,
    pub(crate) limit: Duration,
    pub(crate) dialer: Dialer,
    pub(crate) system: Option<String>,
    pub(crate) every: Duration,
}

impl Settings {
    /// The host as it stands in an address.
    pub(crate) fn bracketed(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        }
    }

    /// `host:port` as a person reads it, and as answers from a store are kept by.
    pub(crate) fn machine(&self) -> String {
        format!("{}:{}", self.bracketed(), self.port)
    }

    /// The same, without the port that goes without saying.
    pub(crate) fn authority(&self) -> String {
        if self.port == 443 {
            self.bracketed()
        } else {
            self.machine()
        }
    }
}

fn refuse(message: &str) -> ProviderError {
    ProviderError::new(Status::GUATIAO_ERR_BAD_VALUE, message)
}

/// Whether `host` can stand in an address as the machine's name.
fn is_host(host: &str) -> bool {
    !host.is_empty()
        && !host
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || "/\\@?#%[]".contains(c))
        // Only an IPv6 address has colons: a port is a setting of its own.
        && (!host.contains(':') || host.parse::<Ipv6Addr>().is_ok())
}

impl TryFrom<RedfishConfig> for Settings {
    type Error = ProviderError;

    fn try_from(config: RedfishConfig) -> Result<Self, Self::Error> {
        let host = config
            .host
            .strip_prefix('[')
            .and_then(|host| host.strip_suffix(']'))
            .unwrap_or(&config.host);
        if !is_host(host) {
            return Err(refuse(
                "host is a name or an address, and nothing beside it",
            ));
        }
        if config.port == 0 {
            return Err(refuse("port is 0"));
        }
        for (name, time) in [("timeout", config.timeout), ("every", config.every)] {
            if time.get().is_zero() {
                return Err(refuse(&format!(
                    "{name} is a time above zero, such as 20s or 500ms"
                )));
            }
        }
        let user = config.user.filter(|user| !user.is_empty());
        if user.as_ref().is_some_and(|user| user.contains(':')) {
            return Err(refuse("user holds a `:`, which HTTP Basic cannot carry"));
        }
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
        Ok(Self {
            host: host.to_owned(),
            port: config.port,
            user,
            password: config.password.filter(|password| !password.is_empty()),
            trust,
            fingerprint: config.fingerprint.map(|print| print.to_ascii_lowercase()),
            limit: config.timeout.get(),
            dialer: trust::dialer(config.timeout.get()),
            system: config.system.filter(|system| !system.is_empty()),
            every: config.every.get(),
        })
    }
}

/// A management controller reached with Redfish.
#[derive(Default, Provider)]
#[provider(
    DiscoverySource,
    PowerSource,
    MediaSource,
    id = "redfish",
    name = "Redfish",
    crate = ::bohio_api::guatiao,
    config = RedfishConfig
)]
pub struct Redfish {
    settings: Option<Arc<Settings>>,
}

impl TryFrom<RedfishConfig> for Redfish {
    type Error = ProviderError;

    fn try_from(config: RedfishConfig) -> Result<Self, Self::Error> {
        Ok(Self {
            settings: Some(Arc::new(Settings::try_from(config)?)),
        })
    }
}

impl Redfish {
    fn settings(&self) -> Result<&Arc<Settings>, ProviderError> {
        self.settings.as_ref().ok_or_else(|| {
            ProviderError::new(Status::GUATIAO_ERR_NULL, "no controller is configured")
        })
    }
}

impl DiscoverySource for Redfish {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        use vocab::discovery as word;
        Ok(SourceInfo::new("redfish", &[word::WATCH, word::ASKS], &[]))
    }

    fn search(
        &self,
        wanted: SearchWanted,
        asker: Object<dyn Asker>,
    ) -> Result<Object<dyn Search>, ProviderError> {
        search::start(Arc::clone(self.settings()?), wanted.watch, asker)
    }
}

impl PowerSource for Redfish {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        Ok(power::describe(self.settings()?))
    }

    fn state(&self) -> Result<PowerState, ProviderError> {
        power::state(self.settings()?)
    }

    fn act(&self, action: &str) -> Result<PowerState, ProviderError> {
        power::act(self.settings()?, action)
    }
}

impl MediaSource for Redfish {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        Ok(media::describe(self.settings()?))
    }

    fn status(&self) -> Result<Vec<MediaSlot>, ProviderError> {
        media::status(self.settings()?)
    }

    fn insert_url(&self, slot: &str, url: &str) -> Result<MediaSlot, ProviderError> {
        media::insert(self.settings()?, slot, url)
    }

    fn eject(&self, slot: &str) -> Result<MediaSlot, ProviderError> {
        media::eject(self.settings()?, slot)
    }
}

bohio_api::guatiao::local_providers!(
    id = "bohio-redfish",
    version = env!("CARGO_PKG_VERSION"),
    providers = [Redfish]
);

#[cfg(test)]
mod tests {
    use super::*;

    /// The settings of a controller at `host` and `port`, everything else as it is by default.
    pub(crate) fn config(host: &str, port: u16) -> RedfishConfig {
        RedfishConfig {
            host: host.to_owned(),
            port,
            user: None,
            password: None,
            tls: "system".to_owned(),
            ca_file: None,
            fingerprint: None,
            timeout: Interval::from_secs(20),
            system: None,
            every: Interval::from_secs(30),
        }
    }

    #[test]
    fn the_settings_never_show_the_password() {
        let mut config = config("bmc", 443);
        config.password = Some("hunter2".to_owned());
        let shown = format!("{config:?}");
        assert!(
            !shown.contains("hunter2") && shown.contains("***"),
            "{shown}"
        );
    }

    #[test]
    fn a_controller_is_named_with_the_port_where_it_says_something() {
        let at = |host, port| {
            let settings = Settings::try_from(config(host, port)).unwrap();
            (settings.machine(), settings.authority())
        };
        assert_eq!(at("bmc", 443), ("bmc:443".into(), "bmc".into()));
        assert_eq!(at("bmc", 8443), ("bmc:8443".into(), "bmc:8443".into()));
        // An IPv6 address has colons of its own.
        assert_eq!(
            at("2001:db8::1", 443),
            ("[2001:db8::1]:443".into(), "[2001:db8::1]".into())
        );
        assert_eq!(
            at("[::1]", 8443),
            ("[::1]:8443".into(), "[::1]:8443".into())
        );
    }

    #[test]
    fn settings_that_make_no_sense_are_refused() {
        let refused = |change: &dyn Fn(&mut RedfishConfig)| {
            let mut config = config("bmc", 443);
            change(&mut config);
            let why = Redfish::try_from(config).err().unwrap();
            assert_eq!(why.status, Status::GUATIAO_ERR_BAD_VALUE);
            why.message().to_string()
        };
        for host in [
            "",
            "a b",
            "https://bmc",
            "root@bmc",
            "bmc/redfish",
            "bmc:8443",
        ] {
            refused(&|config| config.host = host.to_owned());
        }
        refused(&|config| config.port = 0);
        refused(&|config| config.tls = "off".to_owned());
        refused(&|config| config.tls = "ca".to_owned());
        refused(&|config| config.ca_file = Some("authorities.pem".to_owned()));
        refused(&|config| config.fingerprint = Some("abc".to_owned()));
        refused(&|config| config.timeout = Interval::from_secs(0));
        refused(&|config| config.every = Interval::from_secs(0));
        refused(&|config| config.user = Some("a:b".to_owned()));
    }
}
