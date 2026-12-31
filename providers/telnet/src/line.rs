//! Serial lines behind a server on the network: one that takes the line's settings (RFC 2217), and one that passes the bytes
//! on and has the settings itself.

use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::guatiao::{FromValue, Provider, Schema, ToValue};
use bohio_api::model::{SourceInfo, TerminalOpen};
use bohio_api::{Interval, Terminal, TerminalSource, vocab};
use coqui_rfc2217::{DataBits, NegotiatedSettings, Parity, StopBits};
use coqui_telnet::opt;

use crate::session::{Kind, Session};
use crate::{Reach, not_configured, refuse};

/// `[source.<name>]` of a serial line whose server takes its settings. Every key but `host` is optional.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::bohio_api::guatiao)]
pub struct Rfc2217Config {
    /// The server: a name or an address.
    #[schema(title = "Address")]
    pub host: String,
    /// Its TCP port. Default `2217`.
    #[map(default = 2217)]
    #[schema(title = "Port")]
    pub port: u16,
    /// Where to connect in place of `host` and `port` (`HOST:PORT`): a forwarded port or a relay. Default none.
    #[schema(title = "Connect to", advanced)]
    pub connect_to: Option<String>,
    /// Bits a second. Above 0. Default `115200`.
    #[map(default = 115_200)]
    #[schema(title = "Speed")]
    pub baud_rate: u32,
    /// Data bits, 5 to 8. Default `8`.
    #[map(default = 8)]
    #[schema(title = "Data bits")]
    pub data_bits: u8,
    /// `none`, `odd` or `even`. Default `none`.
    #[map(default = String::from("none"))]
    #[schema(title = "Parity")]
    pub parity: String,
    /// `1` or `2`. Default `1`.
    #[map(default = 1)]
    #[schema(title = "Stop bits")]
    pub stop_bits: u8,
    /// `none`, `software` (XON/XOFF) or `hardware` (RTS/CTS). Default `none`.
    #[map(default = String::from("none"))]
    #[schema(title = "Flow control")]
    pub flow_control: String,
    /// How long to wait for the server to say how it set the line (`3s`, `500ms`; a bare number is seconds). The line is
    /// opened whatever it says, and what differs is told. Not zero. Default `3s`.
    #[map(default = Interval::from_secs(3))]
    #[schema(title = "Time to set the line", advanced)]
    pub settle_timeout: Interval,
    /// How long to wait for the connection. Not zero. Default `10s`.
    #[map(default = Interval::from_secs(10))]
    #[schema(title = "Time to connect", advanced)]
    pub connect_timeout: Interval,
    /// How long the server may take nothing of what is typed before the connection is given up. Not zero. Default `5s`.
    #[map(default = Interval::from_secs(5))]
    #[schema(title = "Time to take what is typed", advanced)]
    pub write_stall: Interval,
}

/// `[source.<name>]` of a serial line whose server passes the bytes on. The line's settings are the server's.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::bohio_api::guatiao)]
pub struct SerialTcpConfig {
    /// The server: a name or an address.
    #[schema(title = "Address")]
    pub host: String,
    /// Its TCP port. Default `7003`.
    #[map(default = 7003)]
    #[schema(title = "Port")]
    pub port: u16,
    /// Where to connect in place of `host` and `port` (`HOST:PORT`): a forwarded port or a relay. Default none.
    #[schema(title = "Connect to", advanced)]
    pub connect_to: Option<String>,
    /// How long to wait for the connection (`10s`, `500ms`; a bare number is seconds). Not zero. Default `10s`.
    #[map(default = Interval::from_secs(10))]
    #[schema(title = "Time to connect", advanced)]
    pub connect_timeout: Interval,
    /// How long the server may take nothing of what is typed before the connection is given up. Not zero. Default `5s`.
    #[map(default = Interval::from_secs(5))]
    #[schema(title = "Time to take what is typed", advanced)]
    pub write_stall: Interval,
}

/// The commands of RFC 2217 that set the line. The server answers each with 100 added.
const SET_BAUD_RATE: u8 = 1;
const SET_DATA_BITS: u8 = 2;
const SET_PARITY: u8 = 3;
const SET_STOP_BITS: u8 = 4;
const SET_CONTROL: u8 = 5;
const ANSWERED: u8 = 100;
/// No flow control, as [`SET_CONTROL`] has it.
const NO_FLOW: u8 = 1;

/// A line's settings, as they were asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Line {
    baud: u32,
    data: DataBits,
    parity: Parity,
    stop: StopBits,
    /// As `SET_CONTROL` has it: 1 none, 2 XON/XOFF, 3 hardware.
    flow: u8,
}

/// What the server said it set.
#[derive(Debug, Default)]
pub(crate) struct Told {
    line: NegotiatedSettings,
    flow: Option<u8>,
}

impl Line {
    fn new(config: &Rfc2217Config) -> Result<Self, ProviderError> {
        if config.baud_rate == 0 {
            return Err(refuse("baud_rate is 0"));
        }
        Ok(Self {
            baud: config.baud_rate,
            data: match config.data_bits {
                5 => DataBits::Five,
                6 => DataBits::Six,
                7 => DataBits::Seven,
                8 => DataBits::Eight,
                _ => return Err(refuse("data_bits is 5, 6, 7 or 8")),
            },
            parity: match config.parity.as_str() {
                "none" => Parity::None,
                "odd" => Parity::Odd,
                "even" => Parity::Even,
                _ => return Err(refuse("parity is none, odd or even")),
            },
            stop: match config.stop_bits {
                1 => StopBits::One,
                2 => StopBits::Two,
                _ => return Err(refuse("stop_bits is 1 or 2")),
            },
            flow: match config.flow_control.as_str() {
                "none" => NO_FLOW,
                "software" => 2,
                "hardware" => 3,
                _ => return Err(refuse("flow_control is none, software or hardware")),
            },
        })
    }

    /// The bytes that ask the server for these settings.
    pub(crate) fn asked(&self) -> Vec<u8> {
        let mut baud = vec![SET_BAUD_RATE];
        baud.extend(self.baud.to_be_bytes());
        [
            baud,
            vec![SET_DATA_BITS, coqui_rfc2217::data_bits_to_wire(self.data)],
            vec![SET_PARITY, coqui_rfc2217::parity_to_wire(self.parity)],
            vec![SET_STOP_BITS, coqui_rfc2217::stop_bits_to_wire(self.stop)],
            vec![SET_CONTROL, self.flow],
        ]
        .iter()
        .flat_map(|body| coqui_telnet::subnegotiation(opt::COM_PORT_OPTION, body))
        .collect()
    }

    /// What the server has instead of these settings, for a person; `None` when nothing it said differs.
    pub(crate) fn differs(&self, told: &Told) -> Option<String> {
        let line = &told.line;
        let pairs = [
            ("baud_rate", u64::from(self.baud), line.baud.map(u64::from)),
            (
                "data_bits",
                coqui_rfc2217::data_bits_to_wire(self.data).into(),
                line.data_bits.map(u64::from),
            ),
        ];
        let mut other: Vec<_> = pairs
            .iter()
            .filter_map(|(name, asked, has)| {
                let has = has.filter(|has| has != asked)?;
                Some(format!("{name} {has} and not {asked}"))
            })
            .collect();
        let named = |name: &str, asked: u8, has: Option<u8>, names: &[&str]| {
            let word = |code: u8| {
                let known = usize::from(code)
                    .checked_sub(1)
                    .and_then(|at| names.get(at));
                known.map_or_else(|| format!("{code} (unknown)"), |word| (*word).to_owned())
            };
            let has = has.filter(|has| *has != asked)?;
            Some(format!("{name} {} and not {}", word(has), word(asked)))
        };
        let parities = ["none", "odd", "even", "mark", "space"];
        let flows = ["none", "software", "hardware"];
        other.extend(named(
            "parity",
            coqui_rfc2217::parity_to_wire(self.parity),
            line.parity,
            &parities,
        ));
        other.extend(named(
            "stop_bits",
            coqui_rfc2217::stop_bits_to_wire(self.stop),
            line.stop_bits,
            &["1", "2", "1.5"],
        ));
        other.extend(named("flow_control", self.flow, told.flow, &flows));
        (!other.is_empty()).then(|| other.join(", "))
    }

    /// The settings the server has not answered for. Some servers say nothing about flow control, which matters only when
    /// some was asked for.
    pub(crate) fn open_ones(&self, told: &Told) -> Vec<&'static str> {
        let line = &told.line;
        [
            ("baud_rate", line.baud.is_none()),
            ("data_bits", line.data_bits.is_none()),
            ("parity", line.parity.is_none()),
            ("stop_bits", line.stop_bits.is_none()),
            ("flow_control", told.flow.is_none() && self.flow != NO_FLOW),
        ]
        .into_iter()
        .filter_map(|(name, open)| open.then_some(name))
        .collect()
    }
}

impl Told {
    /// Takes in an answer of the server's.
    pub(crate) fn take(&mut self, body: &[u8]) {
        let Some((command, value)) = body.split_first() else {
            return;
        };
        let first = value.first().copied();
        match command.checked_sub(ANSWERED) {
            Some(SET_BAUD_RATE) => {
                self.line.baud = value.first_chunk().map(|bytes| u32::from_be_bytes(*bytes));
            }
            Some(SET_DATA_BITS) => self.line.data_bits = first,
            Some(SET_PARITY) => self.line.parity = first,
            Some(SET_STOP_BITS) => self.line.stop_bits = first,
            // The command has other uses, a break and the lines DTR and RTS, with values above these.
            Some(SET_CONTROL) => self.flow = first.filter(|value| (1..=3).contains(value)),
            _ => {}
        }
    }
}

fn a_line(kind: &str) -> SourceInfo {
    SourceInfo::new(
        kind,
        &[vocab::terminal::READ, vocab::terminal::WRITE],
        &[
            vocab::terminal::RESIZE,
            vocab::terminal::SIGNALS,
            vocab::terminal::EXIT_STATUS,
            vocab::terminal::PROGRAMS,
            vocab::terminal::BREAK,
        ],
    )
}

fn no_program(request: &TerminalOpen) -> Result<(), ProviderError> {
    match request.program {
        Some(_) => Err(refuse("a serial line starts no program")),
        None => Ok(()),
    }
}

/// A serial line behind a server that takes its settings. Each terminal is a connection of its own; most servers let one in
/// at a time.
#[derive(Default, Provider)]
#[provider(
    TerminalSource,
    id = "rfc2217",
    name = "serial line on the network (RFC 2217)",
    crate = ::bohio_api::guatiao,
    config = Rfc2217Config
)]
pub struct Rfc2217 {
    config: Option<(Reach, Line, Interval)>,
}

impl TryFrom<Rfc2217Config> for Rfc2217 {
    type Error = ProviderError;

    fn try_from(config: Rfc2217Config) -> Result<Self, Self::Error> {
        let line = Line::new(&config)?;
        if config.settle_timeout.get().is_zero() {
            return Err(refuse(
                "settle_timeout is a time above zero, such as 3s or 500ms",
            ));
        }
        let reach = Reach::new(
            &config.host,
            config.port,
            config.connect_to.as_deref(),
            config.connect_timeout,
            config.write_stall,
        )?;
        Ok(Self {
            config: Some((reach, line, config.settle_timeout)),
        })
    }
}

impl TerminalSource for Rfc2217 {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        Ok(a_line("rfc2217"))
    }

    fn open(&self, request: TerminalOpen) -> Result<Object<dyn Terminal>, ProviderError> {
        let (reach, line, settle) = self.config.as_ref().ok_or_else(not_configured)?;
        no_program(&request)?;
        let session = Session::open(reach, Kind::Line(*line), &request)?;
        session.settle(settle.get())?;
        Ok(session.into_object())
    }
}

/// A serial line behind a server that passes its bytes on. Each terminal is a connection of its own.
#[derive(Default, Provider)]
#[provider(
    TerminalSource,
    id = "serial-tcp",
    name = "serial line on the network (raw)",
    crate = ::bohio_api::guatiao,
    config = SerialTcpConfig
)]
pub struct SerialTcp {
    config: Option<Reach>,
}

impl TryFrom<SerialTcpConfig> for SerialTcp {
    type Error = ProviderError;

    fn try_from(config: SerialTcpConfig) -> Result<Self, Self::Error> {
        Ok(Self {
            config: Some(Reach::new(
                &config.host,
                config.port,
                config.connect_to.as_deref(),
                config.connect_timeout,
                config.write_stall,
            )?),
        })
    }
}

impl TerminalSource for SerialTcp {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        Ok(a_line("serial-tcp"))
    }

    fn open(&self, request: TerminalOpen) -> Result<Object<dyn Terminal>, ProviderError> {
        let reach = self.config.as_ref().ok_or_else(not_configured)?;
        no_program(&request)?;
        Ok(Session::open(reach, Kind::Raw, &request)?.into_object())
    }
}
