// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `[source.<name>]` of a winrm source, and what each setting means once read.

use std::time::Duration;

use bohio_api::Interval;
use bohio_api::guatiao::library::ProviderError;
use bohio_api::guatiao::{FromValue, Schema, Secret, Status, ToValue};
use coqui_syshttp::tls::Pins;
use url::Url;

/// The smallest envelope that holds a request's own XML and a piece of data.
const SMALLEST_ENVELOPE: u64 = 8192;

/// `[source.<name>]` of a winrm source: the machine, the account, and the bounds of what is done to it. `host`, `user`
/// and `password` are needed; every other key has a default.
#[derive(ToValue, FromValue, Schema, Debug, Clone)]
#[map(crate = ::bohio_api::guatiao)]
#[non_exhaustive]
pub struct WinrmSettings {
    /// The machine's name or address.
    #[schema(title = "Address", destination)]
    pub host: String,
    /// WinRM's port. 1 to 65535. Default `5985`, or `5986` with `tls`.
    #[schema(title = "Port", destination)]
    pub port: Option<u64>,
    /// Connect with HTTPS. Without it the connection is HTTP and every message is sealed by the sign-in. Default
    /// `false`.
    #[map(default = false)]
    #[schema(title = "HTTPS")]
    pub tls: bool,
    /// With `tls`, trust only a server with this public key, instead of what the system trusts: `sha256/<base64>` or
    /// `sha256:<hex>` of its SubjectPublicKeyInfo.
    #[schema(title = "Server's public key", advanced)]
    pub public_key_pin: Option<String>,
    /// The account: a name, `DOMAIN\name` or `name@domain`. The session of whoever runs the node is never used.
    #[schema(title = "User name")]
    pub user: String,
    /// The domain of the account, when `user` does not name it.
    #[schema(title = "Domain")]
    pub domain: Option<String>,
    /// Where the account's password is kept (`file:PATH` or `credential:NAME`), never the password.
    #[schema(title = "Password", sensitive)]
    pub password: Option<Secret<String>>,
    /// The domain controller Kerberos asks, `tcp://name:88` or `udp://name:88`. Left out, it is found as the system
    /// finds it (DNS on Windows and macOS, `krb5.conf` elsewhere); with none found the sign-in is NTLM.
    #[schema(title = "Domain controller", advanced)]
    pub kdc: Option<String>,
    /// The session configuration to open. Default `Microsoft.PowerShell`.
    #[map(default = "Microsoft.PowerShell".to_owned())]
    #[schema(title = "Session configuration", advanced)]
    pub configuration: String,
    /// How long connecting and each step of signing in may take (`15s`, `500ms`; a bare number is seconds). Not zero.
    /// Default `15s`.
    #[map(default = Interval::from_secs(15))]
    #[schema(title = "Time to connect", advanced)]
    pub connect_timeout: Interval,
    /// How long the server may take to answer a request, beyond what the request itself waits for. Not zero. Default
    /// `30s`.
    #[map(default = Interval::from_secs(30))]
    #[schema(title = "Time to answer", advanced)]
    pub operation_timeout: Interval,
    /// How long one wait for output lasts before it is asked again. Not zero. Default `20s`.
    #[map(default = Interval::from_secs(20))]
    #[schema(title = "Time of a wait for output", advanced)]
    pub poll_wait: Interval,
    /// How long after a failed connect the source is unavailable without trying again (`0s` tries at every use). It does
    /// not apply to a sign-in the server refused, which is never tried again. Default `5s`.
    #[map(default = Interval::from_secs(5))]
    #[schema(title = "Wait after a failed connect", advanced)]
    pub reconnect_after: Interval,
    /// How often a program that reads standard input is asked for output while nothing is being sent to it. Not zero.
    /// Default `200ms`.
    #[map(default = Interval::from_millis(200))]
    #[schema(title = "Time between looks at a program that reads input", advanced)]
    pub input_poll: Interval,
    /// How many signed-in connections are kept when nothing uses them. Default `4`.
    #[map(default = 4)]
    #[schema(title = "Idle connections kept", advanced)]
    pub idle_connections: u64,
    /// The largest message asked of or taken from the server, in bytes. At least 8192. Default `153600`.
    #[map(default = 153_600)]
    #[schema(title = "Bytes in a message", advanced)]
    pub max_envelope: u64,
    /// The largest single value taken from the server, in bytes. At least 1048576. Default `16777216`.
    #[map(default = 16_777_216)]
    #[schema(title = "Bytes in a value", advanced)]
    pub max_value: u64,
    /// The most bytes of a program's input or output carried in one piece. At least 1. Default `65536`.
    #[map(default = 65_536)]
    #[schema(title = "Bytes in a piece", advanced)]
    pub piece_bytes: u64,
    /// How many pieces wait for a reader or a writer before the other side waits. At least 1. Default `16`.
    #[map(default = 16)]
    #[schema(title = "Pieces waiting", advanced)]
    pub queue_pieces: u64,
    /// How many lines the prompt remembers; `0` none. Default `1000`.
    #[map(default = 1000)]
    #[schema(title = "Lines of history", advanced)]
    pub history_lines: u64,
    /// The most bytes of one command typed at the prompt, and of what is typed ahead of it. At least 1. Default
    /// `1048576`.
    #[map(default = 1_048_576)]
    #[schema(title = "Bytes of a typed command", advanced)]
    pub max_input: u64,
    /// Threads of the runtime that drives the connections. At least 1. Default `2`.
    #[map(default = 2)]
    #[schema(title = "Threads", advanced)]
    pub worker_threads: u64,
}

/// The settings once read and checked.
#[derive(Clone)]
pub(crate) struct Settings {
    pub host: String,
    pub port: u16,
    pub tls: bool,
    pub pins: Option<Pins>,
    pub user: String,
    pub domain: String,
    pub password: bohio_api::sign_in::SharedPassword,
    pub kdc: Option<Url>,
    pub configuration: String,
    pub connect_timeout: Duration,
    pub operation_timeout: Duration,
    pub poll_wait: Duration,
    pub reconnect_after: Duration,
    pub input_poll: Duration,
    pub idle_connections: usize,
    pub max_envelope: usize,
    pub max_value: usize,
    pub piece_bytes: usize,
    pub queue_pieces: usize,
    pub history_lines: usize,
    pub max_input: usize,
    pub worker_threads: usize,
}

impl Settings {
    /// `host:port`, as a `Host` header and an address take it.
    pub(crate) fn authority(&self) -> String {
        if self.host.contains(':') && !self.host.starts_with('[') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    /// The address of the service.
    pub(crate) fn url(&self) -> String {
        let scheme = if self.tls { "https" } else { "http" };
        format!("{scheme}://{}/wsman", self.authority())
    }

    /// The service's principal name, for Kerberos.
    pub(crate) fn principal(&self) -> String {
        format!("HTTP/{}", self.host.trim_matches(['[', ']']))
    }

    /// The resource a shell of the session configuration is.
    pub(crate) fn resource(&self) -> String {
        format!(
            "http://schemas.microsoft.com/powershell/{}",
            self.configuration
        )
    }
}

fn refuse(message: &str) -> ProviderError {
    ProviderError::new(Status::GUATIAO_ERR_BAD_VALUE, message)
}

/// The name and the domain to sign in with. `DOMAIN\name` is split. `name@domain` is a user principal name, which the
/// server resolves whole, so it is sent as written.
fn account(user: &str, domain: Option<&str>) -> Result<(String, String), ProviderError> {
    let user = user.trim();
    let domain = domain.map(str::trim).filter(|domain| !domain.is_empty());
    let (named, name) = match user.split_once('\\') {
        Some((named, name)) => (Some(named), name),
        None => (None, user),
    };
    if name.is_empty() {
        return Err(refuse(
            "user names no account: the session of whoever runs the node is never used",
        ));
    }
    if name.contains('\\')
        || user
            .chars()
            .chain(domain.unwrap_or("").chars())
            .any(char::is_control)
    {
        return Err(refuse(
            "user or domain holds a control character or a second `\\`",
        ));
    }
    match (named.filter(|named| !named.is_empty()), domain) {
        (Some(named), Some(domain)) if !named.eq_ignore_ascii_case(domain) => {
            Err(refuse("user names a domain and `domain` names another one"))
        }
        (named, domain) => Ok((
            name.to_owned(),
            domain.or(named).unwrap_or_default().to_owned(),
        )),
    }
}

fn domain_controller(text: &str) -> Result<Url, ProviderError> {
    Url::parse(text.trim())
        .ok()
        .filter(|url| matches!(url.scheme(), "tcp" | "udp") && url.host_str().is_some())
        .ok_or_else(|| refuse("kdc is not `tcp://name:88` or `udp://name:88`"))
}

impl WinrmSettings {
    /// The settings of `user` on `host`, everything else as it is when left out: for an embedder, which sets
    /// `password`, and a base for a test to change.
    #[must_use]
    pub fn new(host: &str, user: &str) -> Self {
        Self {
            host: host.to_owned(),
            port: None,
            tls: false,
            public_key_pin: None,
            user: user.to_owned(),
            domain: None,
            password: None,
            kdc: None,
            configuration: "Microsoft.PowerShell".to_owned(),
            connect_timeout: Interval::from_secs(15),
            operation_timeout: Interval::from_secs(30),
            poll_wait: Interval::from_secs(20),
            reconnect_after: Interval::from_secs(5),
            input_poll: Interval::from_millis(200),
            idle_connections: 4,
            max_envelope: 153_600,
            max_value: 16_777_216,
            piece_bytes: 65_536,
            queue_pieces: 16,
            history_lines: 1000,
            max_input: 1_048_576,
            worker_threads: 2,
        }
    }

    /// Checks every key and parses the values; nothing touches the network.
    pub(crate) fn read(
        &self,
        shared: Option<bohio_api::sign_in::SharedPassword>,
    ) -> Result<Settings, ProviderError> {
        let host = self.host.trim();
        if host.is_empty()
            || host.chars().any(|c| {
                c.is_whitespace() || c.is_control() || matches!(c, '/' | '\\' | '@' | '?' | '#')
            })
        {
            return Err(refuse(
                "host is not a machine's name or address (the port is `port`, the account `user`)",
            ));
        }
        let port = u16::try_from(self.port.unwrap_or(if self.tls { 5986 } else { 5985 }))
            .ok()
            .filter(|port| *port != 0)
            .ok_or_else(|| refuse("port is not between 1 and 65535"))?;
        let pins = match self.public_key_pin.as_deref() {
            None => None,
            Some(_) if !self.tls => {
                return Err(refuse(
                    "public_key_pin is of a certificate, so it needs `tls`",
                ));
            }
            Some(text) => Some(Pins::parse(text).map_err(|_| {
                refuse("public_key_pin is not `sha256/<base64>` or `sha256:<hex>`")
            })?),
        };
        let (user, domain) = account(&self.user, self.domain.as_deref())?;
        let password = match shared {
            Some(password) => password,
            None => bohio_api::sign_in::SharedPassword::new(Some(
                self.password
                    .clone()
                    .ok_or_else(|| refuse("password is not set"))?,
            )),
        };
        let configuration = self.configuration.trim();
        if configuration.is_empty()
            || configuration
                .chars()
                .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '?' | '#'))
        {
            return Err(refuse(
                "configuration is not the name of a session configuration",
            ));
        }
        let time = |interval: Interval, key: &str| {
            if interval.get().is_zero() {
                return Err(Interval::zero_refused(key));
            }
            Ok(interval.get())
        };
        let size = |value: u64, least: u64, key: &str| {
            usize::try_from(value)
                .ok()
                .filter(|_| value >= least)
                .ok_or_else(|| refuse(&format!("{key} is below {least} or beyond this system")))
        };
        Ok(Settings {
            host: host.to_owned(),
            port,
            tls: self.tls,
            pins,
            user,
            domain,
            password,
            kdc: self.kdc.as_deref().map(domain_controller).transpose()?,
            configuration: configuration.to_owned(),
            connect_timeout: time(self.connect_timeout, "connect_timeout")?,
            operation_timeout: time(self.operation_timeout, "operation_timeout")?,
            poll_wait: time(self.poll_wait, "poll_wait")?,
            reconnect_after: self.reconnect_after.get(),
            input_poll: time(self.input_poll, "input_poll")?,
            idle_connections: size(self.idle_connections, 0, "idle_connections")?,
            max_envelope: size(self.max_envelope, SMALLEST_ENVELOPE, "max_envelope")?,
            max_value: size(self.max_value, 1_048_576, "max_value")?,
            piece_bytes: size(self.piece_bytes, 1, "piece_bytes")?,
            queue_pieces: size(self.queue_pieces, 1, "queue_pieces")?,
            history_lines: size(self.history_lines, 0, "history_lines")?,
            max_input: size(self.max_input, 1, "max_input")?,
            worker_threads: size(self.worker_threads, 1, "worker_threads")?,
        })
    }

    /// The settings that change what is trusted or who a peer becomes, one line each.
    pub(crate) fn non_default(&self) -> Vec<String> {
        let mut found = Vec::new();
        let name = self.user.rsplit('\\').next().unwrap_or(&self.user);
        if name.eq_ignore_ascii_case("administrator") {
            found.push(format!(
                "user = {name}: every peer of this source acts as that account there"
            ));
        }
        if self.public_key_pin.is_some() {
            found.push("public_key_pin: the system's trust is not asked".to_owned());
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bohio_api::guatiao::schema::{SchemaRef, destinations_changed};

    fn settings() -> WinrmSettings {
        let mut settings = WinrmSettings::new("server.invalid", "ada");
        settings.password = Some(Secret::new("p4ss-secret".to_owned()));
        settings
    }

    fn refused(change: impl FnOnce(&mut WinrmSettings)) -> String {
        let mut settings = settings();
        change(&mut settings);
        match settings.read(None) {
            Ok(_) => panic!("accepted: {settings:?}"),
            Err(error) => error.message().to_owned(),
        }
    }

    #[test]
    fn the_port_follows_tls_unless_given() {
        assert_eq!(
            settings().read(None).unwrap().url(),
            "http://server.invalid:5985/wsman"
        );
        let mut secure = settings();
        secure.tls = true;
        assert_eq!(
            secure.read(None).unwrap().url(),
            "https://server.invalid:5986/wsman"
        );
        secure.port = Some(8443);
        assert_eq!(secure.read(None).unwrap().port, 8443);
        let mut six = settings();
        six.host = "fe80::1".to_owned();
        let read = six.read(None).unwrap();
        assert_eq!(read.authority(), "[fe80::1]:5985");
        assert_eq!(read.principal(), "HTTP/fe80::1");
        assert!(settings().non_default().is_empty());
    }

    #[test]
    fn what_means_nothing_is_refused() {
        assert!(refused(|s| s.password = None).contains("password"));
        assert!(refused(|s| s.user = String::new()).contains("user"));
        assert!(refused(|s| s.host = "http://x".to_owned()).contains("host"));
        assert!(refused(|s| s.port = Some(0)).contains("port"));
        assert!(refused(|s| s.configuration = " ".to_owned()).contains("configuration"));
        assert!(refused(|s| s.kdc = Some("dc.invalid".to_owned())).contains("kdc"));
        assert!(refused(|s| s.max_envelope = 100).contains("max_envelope"));
        assert!(refused(|s| s.poll_wait = Interval::from_secs(0)).contains("poll_wait"));
        // A pin of a key that no certificate would be shown with.
        let pin = format!("sha256:{}", "ab".repeat(32));
        assert!(refused(|s| s.public_key_pin = Some(pin.clone())).contains("tls"));
        let mut pinned = settings();
        pinned.tls = true;
        pinned.public_key_pin = Some(pin);
        assert!(pinned.read(None).unwrap().pins.is_some());
    }

    #[test]
    fn debug_output_never_holds_the_password() {
        let text = format!("{:?}", settings());
        assert!(!text.contains("p4ss-secret"), "{text}");
    }

    #[test]
    fn a_kept_password_does_not_follow_to_another_server() {
        let document = WinrmSettings::schema().unwrap();
        let mut stored = settings();
        stored.password = Some(Secret::new("credential:server".to_owned()));
        let mut submitted = stored.clone();
        submitted.password = Some(Secret::new("***".to_owned()));
        submitted.host = "other.invalid".to_owned();
        let changed = destinations_changed(
            SchemaRef::new(&document).unwrap(),
            &submitted.to_value().unwrap(),
            &stored.to_value().unwrap(),
            "***",
        )
        .unwrap();
        assert!(!changed.is_empty());
    }
}
