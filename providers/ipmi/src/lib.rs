//! `bohio-ipmi`: a server's management controller (BMC) as a Bohío terminal source, its serial console over
//! the LAN, and as a power source for the server behind it. Both speak IPMI 2.0 over UDP.
//!
//! Signing in is RMCP+ with cipher suite 17 or 3: each side proves that it knows the password, and everything after is
//! signed and encrypted. A suite that does not sign and encrypt is not used, whoever proposes it.
//!
//! The console is the server's serial line, so it has no size, and what it shows is what the server writes there: its
//! firmware and boot loader, and the system once it is set to use that line. It is not taken from somebody who has it.
//!
//! A terminal asks whoever opens it for a user name or password that the settings lack. A power source asks nobody, so
//! its settings have both.

#![warn(
    clippy::std_instead_of_core,
    clippy::std_instead_of_alloc,
    clippy::alloc_instead_of_core
)]

extern crate alloc;

mod asking;
mod power;
mod protocol;
mod terminal;

use core::fmt;
use core::time::Duration;

use bohio_api::ask::Nobody;
use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::guatiao::{FromValue, Provider, Schema, Status, ToValue};
use bohio_api::model::{PowerState, SourceInfo, TerminalOpen};
use bohio_api::{Asker, Interval, PowerSource, Terminal, TerminalSource};

use crate::protocol::{Level, PASSWORD_BYTES, Suite, Timing, USER_BYTES};

/// The privilege a session asks for. Reading the power's state takes `user`; most controllers want `operator` for the
/// console and for switching the power.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Copy, Default, PartialEq, Eq)]
#[map(crate = ::bohio_api::guatiao, rename_all = "lowercase")]
pub enum Privilege {
    /// Reads.
    User,
    /// Uses the console and switches the power.
    #[default]
    Operator,
    /// Everything.
    Administrator,
}

/// `[source.<name>]` of a management controller. Every key but `host` is optional.
#[derive(ToValue, FromValue, Schema, Clone, PartialEq, Eq)]
#[map(crate = ::bohio_api::guatiao)]
#[non_exhaustive]
pub struct IpmiConfig {
    /// The management controller: a name or an address. It is not the server's own.
    #[schema(title = "Address", destination)]
    pub host: String,
    /// Its UDP port. Default `623`.
    #[map(default = 623)]
    #[schema(title = "Port", destination)]
    pub port: u16,
    /// The account on the controller, 16 bytes at most. Asked for when absent.
    #[schema(title = "User name")]
    pub user: Option<String>,
    /// The account's password, 20 bytes at most. Asked for when absent, where somebody can be asked.
    #[schema(title = "Password", sensitive)]
    pub password: Option<String>,
    /// The privilege asked for. Default `operator`.
    #[map(default = Privilege::Operator)]
    #[schema(title = "Privilege")]
    pub privilege: Privilege,
    /// The cipher suite: 3 (SHA-1 and AES) or 17 (SHA-256 and AES). Absent: 17, and 3 where the controller does not
    /// offer 17.
    #[schema(title = "Cipher suite", advanced)]
    pub cipher_suite: Option<u16>,
    /// How long one answer is waited for (`500ms`, `2s`; a bare number is seconds), 100ms to 30s. Default `1s`.
    #[map(default = Interval::from_secs(1))]
    #[schema(title = "Time for an answer", advanced)]
    pub timeout: Interval,
    /// How often something is sent before it is given up, 1 to 20. Default `5`.
    #[map(default = 5)]
    #[schema(title = "Attempts", advanced)]
    pub retries: u32,
    /// How often an open console asks the controller something, so that a quiet session is not dropped, 100ms to 50s.
    /// Default `15s`: a controller ends one it has heard nothing from for about a minute.
    #[map(default = Interval::from_secs(15))]
    #[schema(title = "Sign of life every", advanced)]
    pub keepalive: Interval,
}

impl IpmiConfig {
    /// The controller at `host`, with every other setting at its default.
    #[must_use]
    pub fn new(host: &str) -> Self {
        Self {
            host: host.to_owned(),
            port: 623,
            user: None,
            password: None,
            privilege: Privilege::Operator,
            cipher_suite: None,
            timeout: Interval::from_secs(1),
            retries: 5,
            keepalive: Interval::from_secs(15),
        }
    }
}

/// Shows whether there is a password, and never which.
impl fmt::Debug for IpmiConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IpmiConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("user", &self.user)
            .field("password", &self.password.as_ref().map(|_| "***"))
            .field("privilege", &self.privilege)
            .field("cipher_suite", &self.cipher_suite)
            .field("timeout", &self.timeout)
            .field("retries", &self.retries)
            .field("keepalive", &self.keepalive)
            .finish()
    }
}

pub(crate) fn refuse(message: &str) -> ProviderError {
    ProviderError::new(Status::GUATIAO_ERR_BAD_VALUE, message)
}

fn not_configured() -> ProviderError {
    ProviderError::new(
        Status::GUATIAO_ERR_NULL,
        "no management controller is configured",
    )
}

/// Refuses a user name that the protocol cannot carry whole.
pub(crate) fn whole_user(user: &str) -> Result<(), ProviderError> {
    if user.len() > USER_BYTES {
        return Err(refuse(&format!(
            "IPMI takes a user name of {USER_BYTES} bytes at most, and this one is longer"
        )));
    }
    Ok(())
}

/// Refuses a password that the protocol cannot carry whole: one cut short would be another password.
pub(crate) fn whole_password(password: &str) -> Result<(), ProviderError> {
    if password.len() > PASSWORD_BYTES {
        return Err(refuse(&format!(
            "IPMI takes a password of {PASSWORD_BYTES} bytes at most, and this one is longer. It is not cut short: give \
             the account a shorter one"
        )));
    }
    Ok(())
}

/// The settings, checked. It has no `Debug`: it holds the password.
pub(crate) struct Controller {
    pub(crate) host: String,
    pub(crate) port: u16,
    pub(crate) user: Option<String>,
    pub(crate) password: Option<String>,
    pub(crate) level: Level,
    pub(crate) suite: Option<Suite>,
    pub(crate) timing: Timing,
    pub(crate) keepalive: Duration,
}

impl Controller {
    /// The controller as it is named to a person.
    pub(crate) fn name(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }
}

/// `time` when it is within `from` and `to`.
fn between(
    name: &str,
    time: Interval,
    from: Duration,
    to: Duration,
) -> Result<Duration, ProviderError> {
    let time = time.get();
    if time < from || time > to {
        return Err(refuse(&format!(
            "{name} is a time from {}ms to {}s",
            from.as_millis(),
            to.as_secs()
        )));
    }
    Ok(time)
}

impl TryFrom<IpmiConfig> for Controller {
    type Error = ProviderError;

    fn try_from(config: IpmiConfig) -> Result<Self, Self::Error> {
        if config.host.is_empty() {
            return Err(refuse("host names no management controller"));
        }
        if config.port == 0 {
            return Err(refuse("port is 0"));
        }
        config.user.as_deref().map_or(Ok(()), whole_user)?;
        config.password.as_deref().map_or(Ok(()), whole_password)?;
        let suite = match config.cipher_suite {
            None => None,
            Some(number) => Some(Suite::from_number(number).ok_or_else(|| {
                refuse(&format!(
                    "cipher suite {number} is not used: only 3 and 17, which sign and encrypt. Suite 0 takes any \
                     password"
                ))
            })?),
        };
        if !(1..=20).contains(&config.retries) {
            return Err(refuse("retries is from 1 to 20"));
        }
        let short = Duration::from_millis(100);
        let timeout = between("timeout", config.timeout, short, Duration::from_secs(30))?;
        let keepalive = between(
            "keepalive",
            config.keepalive,
            short,
            Duration::from_secs(50),
        )?;
        Ok(Self {
            host: config.host,
            port: config.port,
            user: config.user,
            password: config.password,
            level: match config.privilege {
                Privilege::User => Level::User,
                Privilege::Operator => Level::Operator,
                Privilege::Administrator => Level::Administrator,
            },
            suite,
            timing: Timing {
                timeout,
                sends: config.retries,
            },
            keepalive,
        })
    }
}

/// A server's management controller. Each terminal, and each question about the power, is a session of its own.
#[derive(Default, Provider)]
#[provider(
    TerminalSource,
    PowerSource,
    id = "ipmi",
    name = "ipmi",
    crate = ::bohio_api::guatiao,
    config = IpmiConfig
)]
pub struct Ipmi {
    config: Option<Controller>,
}

impl Ipmi {
    fn controller(&self) -> Result<&Controller, ProviderError> {
        self.config.as_ref().ok_or_else(not_configured)
    }
}

impl TryFrom<IpmiConfig> for Ipmi {
    type Error = ProviderError;

    fn try_from(config: IpmiConfig) -> Result<Self, Self::Error> {
        Ok(Self {
            config: Some(config.try_into()?),
        })
    }
}

impl TerminalSource for Ipmi {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        Ok(terminal::describe())
    }

    fn open(&self, request: TerminalOpen) -> Result<Object<dyn Terminal>, ProviderError> {
        self.open_asking(request, Asker::into_object(Nobody))
    }

    fn open_asking(
        &self,
        request: TerminalOpen,
        asker: Object<dyn Asker>,
    ) -> Result<Object<dyn Terminal>, ProviderError> {
        terminal::open(self.controller()?, &request, &asker)
    }
}

impl PowerSource for Ipmi {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        Ok(power::describe())
    }

    fn state(&self) -> Result<PowerState, ProviderError> {
        power::state(self.controller()?)
    }

    fn act(&self, action: &str) -> Result<PowerState, ProviderError> {
        power::act(self.controller()?, action)
    }
}

bohio_api::guatiao::local_providers!(
    id = "bohio-ipmi",
    version = env!("CARGO_PKG_VERSION"),
    providers = [Ipmi]
);
