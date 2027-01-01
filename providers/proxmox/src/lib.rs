//! `bohio-proxmox`: the machines of a Proxmox VE cluster, over its API (HTTPS, port 8006).
//!
//! Four providers: `proxmox` finds the machines and containers, `proxmox-screen` shows the screen of a machine,
//! `proxmox-serial` is the terminal of a machine's serial port or of a container, and `proxmox-power` turns either on
//! and off.
//!
//! They sign in as an account, `user` being `USER@REALM` and `secret` its password, or with an API token, `user` being its name,
//! `USER@REALM!NAME`, and `secret` its value. What the settings do not name is asked for, and so is the code of an account with a
//! second factor, except by the power source, which has nobody to ask. What an account may not do is refused with the name of the right it lacks: `VM.Audit` to see machines, `VM.Console` for a screen or a
//! terminal, `VM.PowerMgmt` for power.
//!
//! A node has a certificate of the cluster's own authority. One that nobody knows is asked about before anything secret
//! is sent; without anybody to ask it is refused, unless the settings name its `fingerprint`.
//!
//! An address that discovery gives is `vnc+pve://HOST:PORT/NODE/VMID` or `serial+pve://HOST:PORT/NODE/VMID`. A console's
//! ticket is fetched when it is opened, is used once, and is in no address.

mod api;
mod asking;
mod discovery;
mod power;
mod screen;
mod serial;
mod socket;
mod trust;

use bohio_api::guatiao::library::ProviderError;
use bohio_api::guatiao::{FromValue, Schema, Secret, Status, ToValue};
use bohio_api::{Interval, unavailable};

pub use discovery::{Discovery, DiscoveryConfig};
pub use power::{Power, PowerConfig};
pub use screen::{Screen, ScreenConfig};
pub use serial::{Serial, SerialConfig};

use coqui_syshttp::stream::Dialer;
use coqui_syshttp::tls::Trust;

/// Where the cluster is, how its certificate is checked and how to sign in: what every source's settings have.
#[derive(ToValue, FromValue, Schema, Debug, Clone)]
#[map(crate = ::bohio_api::guatiao)]
pub struct Cluster {
    /// A node of the cluster, or an address that stands for all of them: a name or an address.
    #[schema(title = "Address", destination)]
    pub host: String,
    /// The port of its API. Default `8006`.
    #[map(default = 8006)]
    #[schema(title = "Port", destination)]
    pub port: u16,
    /// The account, such as `root@pam`, or the name of an API token, `USER@REALM!NAME`. Without a realm it is one of `pam`. It is
    /// asked for when it is not here.
    #[schema(title = "User name")]
    pub user: Option<String>,
    /// The account's password, or the token's value. It is asked for when it is not here.
    #[schema(title = "Password", sensitive)]
    pub secret: Option<Secret<String>>,
    /// What the certificate is checked against: `system`, the authorities this system trusts; `ca`, the ones in `ca_file`, which is
    /// where a cluster's own authority goes (`/etc/pve/pve-root-ca.pem`); `insecure`, nothing. Default `system`.
    #[map(default = "system".to_owned())]
    #[schema(title = "Certificate check", destination)]
    pub tls: String,
    /// The authorities of `tls = "ca"`: a PEM file.
    #[schema(title = "Authorities' file", destination)]
    pub ca_file: Option<String>,
    /// The certificate the node must have, as `sha256:HEX`. It is then trusted, and another one is refused.
    #[schema(title = "Fingerprint", destination)]
    pub fingerprint: Option<String>,
    /// How long one request may take, its answer included (`15s`, `500ms`; a bare number is seconds). Not zero. Default
    /// `15s`.
    #[map(default = Interval::from_secs(15))]
    #[schema(title = "Time to connect", advanced)]
    pub connect_timeout: Interval,
}

impl Cluster {
    /// The settings of a cluster at `host`, everything else as it is when left out.
    #[must_use]
    pub fn at(host: &str) -> Self {
        Self {
            host: host.to_owned(),
            port: 8006,
            user: None,
            secret: None,
            tls: "system".to_owned(),
            ca_file: None,
            fingerprint: None,
            connect_timeout: Interval::from_secs(15),
        }
    }

    fn checked(&self) -> Result<Reach, ProviderError> {
        let host = self
            .host
            .strip_prefix('[')
            .and_then(|host| host.strip_suffix(']'))
            .unwrap_or(&self.host);
        // Anything that ends the host in a URL would send the secret elsewhere.
        let odd = |c: char| c.is_whitespace() || c.is_control() || "/\\?#@%[]".contains(c);
        let six = host.contains(':') && host.parse::<std::net::Ipv6Addr>().is_err();
        if host.is_empty() || host.chars().any(odd) || six {
            return Err(refuse("host is a name or an address, without a port"));
        }
        if self.port == 0 {
            return Err(refuse("port is 0"));
        }
        if self.connect_timeout.get().is_zero() {
            return Err(refuse(
                "connect_timeout is a time above zero, such as 5s or 500ms",
            ));
        }
        if let Some(fingerprint) = &self.fingerprint {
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
        let user = self.user.as_deref().filter(|user| !user.is_empty());
        if user.is_some_and(|user| !is_user(user)) {
            return Err(refuse(
                "user is an account, such as root@pam, or the name of an API token, USER@REALM!NAME",
            ));
        }
        let secret = self
            .secret
            .clone()
            .filter(|secret| !secret.expose().is_empty());
        if secret
            .as_ref()
            .is_some_and(|secret| !is_secret(user.unwrap_or_default(), secret.expose()))
        {
            return Err(refuse(
                "secret is an account's password or the value of an API token, as it was given",
            ));
        }
        Ok(Reach {
            host: host.to_owned(),
            port: self.port,
            user: user.map(str::to_owned),
            secret,
            trust: self.trust()?,
            fingerprint: self.fingerprint.as_deref().map(str::to_ascii_lowercase),
            limit: self.connect_timeout.get(),
            dialer: trust::dialer(self.connect_timeout.get()),
        })
    }

    fn trust(&self) -> Result<Trust, ProviderError> {
        match (self.tls.as_str(), &self.ca_file) {
            ("ca", Some(file)) => trust::of_file(file),
            ("ca", None) => Err(refuse("tls = \"ca\" needs a ca_file")),
            (_, Some(_)) => Err(refuse("ca_file goes with tls = \"ca\"")),
            ("system", None) => Ok(Trust::System),
            ("insecure", None) => Ok(Trust::Disabled),
            _ => Err(refuse("tls is system, ca or insecure")),
        }
    }
}

/// Whether `user` names an API token, and not an account.
pub(crate) fn is_token(user: &str) -> bool {
    user.contains('!')
}

/// Whether somebody can sign in as `user`: an account or a token.
pub(crate) fn is_user(user: &str) -> bool {
    if is_token(user) {
        return is_token_name(user);
    }
    (1..=256).contains(&user.len()) && !user.contains(char::is_control) && !user.starts_with('@')
}

/// Whether `secret` can be what `user` signs in with.
pub(crate) fn is_secret(user: &str, secret: &str) -> bool {
    if is_token(user) {
        return is_token_value(secret);
    }
    secret.len() <= 4096 && !secret.contains(char::is_control)
}

/// `USER@REALM!NAME`, in what a header takes and a `=` does not end.
fn is_token_name(name: &str) -> bool {
    name.len() <= 256
        && name.bytes().all(|b| b.is_ascii_graphic() && b != b'=')
        && name
            .split_once('!')
            .is_some_and(|(user, token)| user.contains('@') && !token.is_empty())
}

fn is_token_value(value: &str) -> bool {
    value.len() <= 256 && value.bytes().all(|b| b.is_ascii_graphic())
}

/// A node's name, as it may stand in a path.
pub(crate) fn is_node_name(name: &str) -> bool {
    (1..=63).contains(&name.len())
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.' || b == b'_')
}

/// Which machine of the cluster a source is for.
pub(crate) fn checked_machine(node: &str, vmid: u32) -> Result<(), ProviderError> {
    if !is_node_name(node) {
        return Err(refuse("node is the name of a node of the cluster"));
    }
    if vmid == 0 {
        return Err(refuse("vmid is the number of a machine, above 0"));
    }
    Ok(())
}

/// Settings that were looked at.
#[derive(Clone)]
pub(crate) struct Reach {
    pub(crate) host: String,
    pub(crate) port: u16,
    pub(crate) user: Option<String>,
    pub(crate) secret: Option<Secret<String>>,
    pub(crate) trust: Trust,
    pub(crate) fingerprint: Option<String>,
    pub(crate) limit: std::time::Duration,
    pub(crate) dialer: Dialer,
}

impl Reach {
    /// The cluster's address, as a person reads it and as an address has it.
    pub(crate) fn machine(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }
}

pub(crate) fn refuse(message: &str) -> ProviderError {
    ProviderError::new(Status::GUATIAO_ERR_BAD_VALUE, message)
}

pub(crate) fn not_configured() -> ProviderError {
    ProviderError::new(Status::GUATIAO_ERR_NULL, "no machine is configured")
}

/// Does `work` on a runtime of its own, on a thread of its own: whoever calls may be inside a runtime already.
pub(crate) fn run<T, F>(work: impl FnOnce() -> F + Send) -> Result<T, ProviderError>
where
    T: Send,
    F: Future<Output = Result<T, ProviderError>>,
{
    let broke = || unavailable("the request broke off");
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("proxmox".to_owned())
            .spawn_scoped(scope, || runtime()?.block_on(work()))
            .map_err(|why| unavailable(&why.to_string()))?
            .join()
            .map_err(|_| broke())?
    })
}

pub(crate) fn runtime() -> Result<tokio::runtime::Runtime, ProviderError> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|why| unavailable(&why.to_string()))
}

bohio_api::guatiao::local_providers!(
    id = "bohio-proxmox",
    version = env!("CARGO_PKG_VERSION"),
    providers = [Discovery, Screen, Serial, Power]
);
