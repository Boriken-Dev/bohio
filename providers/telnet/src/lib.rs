//! `bohio-telnet`: a machine that speaks telnet, and a serial line behind a server on the network, as Bohío terminal
//! sources.
//!
//! Nothing of telnet is encrypted, and nothing proves who the other side is: what is typed, a password too, can be
//! read and changed on the way. There is no login either: the machine asks in the terminal.
//!
//! The far end is asked to echo and to suppress go-ahead, and is told the terminal's type and size when it wants them.
//! Every other option is refused.

mod line;
mod session;

pub use line::{Rfc2217, Rfc2217Config, SerialTcp, SerialTcpConfig};

use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::guatiao::{FromValue, Provider, Schema, Status, ToValue};
use bohio_api::model::{SourceInfo, TerminalOpen};
use bohio_api::{Interval, Terminal, TerminalSource, vocab};

use crate::session::{Kind, Session};

/// `[source.<name>]` of a telnet machine. Every key but `host` is optional.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::bohio_api::guatiao)]
pub struct TelnetConfig {
    /// The machine: a name or an address.
    #[schema(title = "Address")]
    pub host: String,
    /// Its TCP port. Default `23`.
    #[map(default = 23)]
    #[schema(title = "Port")]
    pub port: u16,
    /// Where to connect in place of `host` and `port` (`HOST:PORT`): a forwarded port or a relay. Default none.
    #[schema(title = "Connect to", advanced)]
    pub connect_to: Option<String>,
    /// Ask for all eight bits both ways. A Return is then sent as it is, without the byte telnet puts behind it.
    #[map(default = false)]
    #[schema(title = "All eight bits", advanced)]
    pub binary: bool,
    /// How long to wait for the connection (`10s`, `500ms`; a bare number is seconds). Not zero. Default `10s`.
    #[map(default = Interval::from_secs(10))]
    #[schema(title = "Time to connect", advanced)]
    pub connect_timeout: Interval,
    /// How long the machine may take nothing of what is typed before the connection is given up. Not zero. Default `5s`.
    #[map(default = Interval::from_secs(5))]
    #[schema(title = "Time to take what is typed", advanced)]
    pub write_stall: Interval,
}

pub(crate) fn refuse(message: &str) -> ProviderError {
    ProviderError::new(Status::GUATIAO_ERR_BAD_VALUE, message)
}

pub(crate) fn not_configured() -> ProviderError {
    ProviderError::new(Status::GUATIAO_ERR_NULL, "no machine is configured")
}

/// Where a machine is, and how long it may take.
pub(crate) struct Reach {
    pub(crate) host: String,
    pub(crate) port: u16,
    /// Where it connects: `connect_to`, or `host` and `port`.
    pub(crate) dialled: (String, u16),
    pub(crate) connect_timeout: Interval,
    pub(crate) write_stall: Interval,
}

impl Reach {
    fn new(
        host: &str,
        port: u16,
        connect_to: Option<&str>,
        connect_timeout: Interval,
        write_stall: Interval,
    ) -> Result<Self, ProviderError> {
        if host.is_empty() {
            return Err(refuse("host names no machine"));
        }
        if port == 0 {
            return Err(refuse("port is 0"));
        }
        for (name, time) in [
            ("connect_timeout", connect_timeout),
            ("write_stall", write_stall),
        ] {
            if time.get().is_zero() {
                return Err(refuse(&format!(
                    "{name} is a time above zero, such as 5s or 500ms"
                )));
            }
        }
        let dialled = match connect_to {
            Some(text) => bohio_api::connect_to(text)?,
            None => (host.to_owned(), port),
        };
        Ok(Self {
            host: host.to_owned(),
            port,
            dialled,
            connect_timeout,
            write_stall,
        })
    }
}

/// A machine reached with telnet. Each terminal is a connection of its own.
#[derive(Default, Provider)]
#[provider(
    TerminalSource,
    id = "telnet",
    name = "telnet",
    crate = ::bohio_api::guatiao,
    config = TelnetConfig
)]
pub struct Telnet {
    /// The machine, and whether all eight bits are asked for.
    config: Option<(Reach, bool)>,
}

impl TryFrom<TelnetConfig> for Telnet {
    type Error = ProviderError;

    fn try_from(config: TelnetConfig) -> Result<Self, Self::Error> {
        let reach = Reach::new(
            &config.host,
            config.port,
            config.connect_to.as_deref(),
            config.connect_timeout,
            config.write_stall,
        )?;
        Ok(Self {
            config: Some((reach, config.binary)),
        })
    }
}

impl TerminalSource for Telnet {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        Ok(SourceInfo::new(
            "telnet",
            &[
                vocab::terminal::READ,
                vocab::terminal::WRITE,
                vocab::terminal::RESIZE,
            ],
            &[
                vocab::terminal::SIGNALS,
                vocab::terminal::EXIT_STATUS,
                vocab::terminal::PROGRAMS,
                vocab::terminal::BREAK,
            ],
        ))
    }

    fn open(&self, request: TerminalOpen) -> Result<Object<dyn Terminal>, ProviderError> {
        let (reach, binary) = self.config.as_ref().ok_or_else(not_configured)?;
        if request.program.is_some() {
            return Err(refuse("telnet starts no program: the machine decides"));
        }
        let kind = Kind::Terminal { binary: *binary };
        Ok(Session::open(reach, kind, &request)?.into_object())
    }
}

bohio_api::guatiao::local_providers!(
    id = "bohio-telnet",
    version = env!("CARGO_PKG_VERSION"),
    providers = [Telnet, Rfc2217, SerialTcp]
);
