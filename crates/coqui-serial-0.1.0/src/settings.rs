//! The line settings a serial port has.
//!
//! One vocabulary, several consumers, each wanting it in a different form.
//! A local device wants these as `serialport`'s own enums — the one
//! encoding that lives here, because it is what this crate's own
//! [`crate::device`] passes to the operating system. A plain socket wants
//! them not at all. A protocol that carries settings over a network wants
//! its own numeric codes, and those belong to that protocol rather than
//! here: RFC 2217's value tables belong to an RFC 2217 client, which
//! encodes these types without this crate having to know that a Telnet
//! option exists.
//!
//! The enums carry **every** value real serial framing defines, not only
//! the ones a given caller offers its users or a given transport can
//! carry. `Parity::Mark`/`Space` and `StopBits::OnePointFive` are genuine
//! framings that `serialport` has no variant for and RFC 2217 does encode;
//! a caller whose own configuration surface stops at none/odd/even simply
//! never constructs them, and that is the caller's scope decision rather
//! than this crate's.

/// Bits per character.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DataBits {
    Five,
    Six,
    Seven,
    #[default]
    Eight,
}

/// The parity bit's meaning, if there is one.
///
/// `Mark` and `Space` hold the bit at 1 and 0 respectively rather than
/// computing it — rare, but real, and RFC 2217 gives both a code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Parity {
    #[default]
    None,
    Odd,
    Even,
    Mark,
    Space,
}

/// Stop bits. `OnePointFive` is a genuine UART framing, used at 5 data
/// bits on some hardware, and RFC 2217 encodes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StopBits {
    #[default]
    One,
    Two,
    OnePointFive,
}

/// Who is allowed to stop whom from sending.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FlowControl {
    #[default]
    None,
    /// XON/XOFF, in band.
    Software,
    /// RTS/CTS, out of band.
    Hardware,
}

/// Everything needed to open a line, as one value.
///
/// A transport that cannot honour a field says so rather than pretending:
/// [`crate::tcp`] takes no settings at all, because a TCP socket has no
/// line discipline for any of this to act on. An RFC 2217 client takes a
/// request of its own with four of these five fields, `flow_control` being
/// the one it cannot send.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PortSettings {
    pub baud: u32,
    pub data_bits: DataBits,
    pub parity: Parity,
    pub stop_bits: StopBits,
    pub flow_control: FlowControl,
}

impl Default for PortSettings {
    /// 115200 8N1, no flow control — the modern console-server default,
    /// and what an unconfigured `ser2net`, U-Boot or Linux `console=`
    /// line most often expects.
    fn default() -> Self {
        Self {
            baud: 115_200,
            data_bits: DataBits::default(),
            parity: Parity::default(),
            stop_bits: StopBits::default(),
            flow_control: FlowControl::default(),
        }
    }
}

// --- the local-device mapping ------------------------------------------------

#[cfg(feature = "serial")]
impl From<DataBits> for serialport::DataBits {
    fn from(value: DataBits) -> Self {
        match value {
            DataBits::Five => serialport::DataBits::Five,
            DataBits::Six => serialport::DataBits::Six,
            DataBits::Seven => serialport::DataBits::Seven,
            DataBits::Eight => serialport::DataBits::Eight,
        }
    }
}

#[cfg(feature = "serial")]
impl From<Parity> for serialport::Parity {
    /// `Mark` and `Space` have no `serialport` equivalent — the crate's
    /// enum has three variants — so they map to `None`. That is a real
    /// loss and it is named here rather than hidden: a caller that needs
    /// mark/space parity on a *local* port cannot get it through this
    /// path, whereas over RFC 2217 it can, because the RFC has codes for
    /// both.
    fn from(value: Parity) -> Self {
        match value {
            Parity::Odd => serialport::Parity::Odd,
            Parity::Even => serialport::Parity::Even,
            Parity::None | Parity::Mark | Parity::Space => serialport::Parity::None,
        }
    }
}

#[cfg(feature = "serial")]
impl From<StopBits> for serialport::StopBits {
    /// Same shape of loss as parity: `serialport` has no 1.5-stop-bit
    /// variant, so that maps to one.
    fn from(value: StopBits) -> Self {
        match value {
            StopBits::Two => serialport::StopBits::Two,
            StopBits::One | StopBits::OnePointFive => serialport::StopBits::One,
        }
    }
}

#[cfg(feature = "serial")]
impl From<FlowControl> for serialport::FlowControl {
    fn from(value: FlowControl) -> Self {
        match value {
            FlowControl::None => serialport::FlowControl::None,
            FlowControl::Software => serialport::FlowControl::Software,
            FlowControl::Hardware => serialport::FlowControl::Hardware,
        }
    }
}
