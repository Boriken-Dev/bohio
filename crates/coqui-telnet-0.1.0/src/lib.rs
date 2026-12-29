//! Telnet's wire format and its option negotiation, as a library.
//!
//! Telnet (RFC 854, STD 8) is two separate things bolted together, and
//! this crate keeps them separate:
//!
//! - a **framing layer** — `IAC` (0xFF) escapes an in-band command out of
//!   an otherwise transparent byte stream, so a literal 0xFF in the data
//!   must be doubled, and `IAC SB ... IAC SE` carries an option's own
//!   sub-language. [`Decoder`] turns raw socket bytes back into
//!   [`Event`]s; [`escape`], [`escape_nvt`], [`negotiation`] and
//!   [`subnegotiation`] build the bytes to send.
//! - an **option negotiation layer** — `WILL`/`WONT`/`DO`/`DONT`, one
//!   independent two-sided switch per option code. [`Negotiator`] is the
//!   RFC 1143 state machine for it.
//!
//! Nothing here does I/O, spawns a thread, or knows what the byte stream
//! is for. That is deliberate: Telnet is the substrate under several
//! unrelated things — an interactive login session, RFC 2217 serial
//! console control, a MUD, an SMTP debugging session — and the only part
//! they share is exactly what is in this crate.
//!
//! ```
//! use coqui_telnet::{cmd, opt, Decoder, Event, Negotiator};
//!
//! let mut decoder = Decoder::new();
//! let mut negotiator = Negotiator::new();
//! negotiator.accept_remote(opt::SUPPRESS_GO_AHEAD);
//!
//! // The peer offers to suppress GO-AHEAD, with a banner behind it.
//! let mut reply = Vec::new();
//! for event in decoder.feed(&[cmd::IAC, cmd::WILL, opt::SUPPRESS_GO_AHEAD, b'h', b'i']) {
//!     if let Event::Negotiation { command, option } = event {
//!         let _ = negotiator.receive(command, option, &mut reply);
//!     }
//! }
//! assert_eq!(reply, vec![cmd::IAC, cmd::DO, opt::SUPPRESS_GO_AHEAD]);
//! assert!(negotiator.remote_enabled(opt::SUPPRESS_GO_AHEAD));
//! ```
//!
//! # Why refusing correctly matters more than it looks
//!
//! RFC 854's negotiation rules exist to stop two peers looping forever,
//! and the one obligation a minimal client cannot skip is answering. An
//! option request that is **ignored** leaves the requester waiting: some
//! servers wait for the answer before printing a login prompt, so an
//! unanswered `DO TERMINAL-TYPE` looks exactly like a dead connection.
//! [`Negotiator`] answers every request exactly once — `WONT`/`DONT` for
//! anything it has not been told to accept — and stays silent on the
//! *confirmations*, which is the other half of the rule and the half that
//! causes infinite loops when it is got wrong.
//!
//! # What this crate does NOT do
//!
//! - **No I/O and no session.** Bytes in, bytes out; the caller owns the
//!   socket, the reader thread and the retry policy.
//! - **No option semantics beyond the switch.** [`Negotiator`] tracks
//!   whether `TERMINAL-TYPE` is enabled; what to *send* inside its
//!   subnegotiation is the caller's, because that differs per option and
//!   the caller is the only one that knows the answer.
//! - **No `LINEMODE`.** RFC 1184 is a protocol of its own with its own
//!   subnegotiation grammar; refusing it (which is what a `Negotiator`
//!   that was never told to accept it does) leaves the server doing the
//!   line discipline, which is what a character-at-a-time client wants.
//! - **No encryption, and no pretence of any.** Telnet has none. RFC
//!   4248's own security considerations put it plainly: the user's
//!   identity, their password and then the whole session are "exposed
//!   without any protection". A caller building an interactive client on
//!   this crate owes its user a warning that says so.

#![forbid(unsafe_code)]
#![warn(missing_debug_implementations)]

mod codec;
mod negotiate;

pub use codec::{escape, escape_into, escape_nvt, negotiation, subnegotiation, Decoder, Event};
pub use negotiate::{Change, Negotiator, Side};

/// Telnet commands — the byte after an `IAC`. RFC 854 section "Telnet
/// Command Structure", values 240..=255.
pub mod cmd {
    /// End of a subnegotiation.
    pub const SE: u8 = 240;
    /// No operation.
    pub const NOP: u8 = 241;
    /// Data Mark: the synch point, sent with TCP urgent data.
    pub const DM: u8 = 242;
    /// Break.
    pub const BRK: u8 = 243;
    /// Interrupt Process.
    pub const IP: u8 = 244;
    /// Abort Output.
    pub const AO: u8 = 245;
    /// Are You There.
    pub const AYT: u8 = 246;
    /// Erase Character.
    pub const EC: u8 = 247;
    /// Erase Line.
    pub const EL: u8 = 248;
    /// Go Ahead.
    pub const GA: u8 = 249;
    /// Begin a subnegotiation for the option that follows.
    pub const SB: u8 = 250;
    /// "I will use this option" — an offer, or the confirmation of a `DO`.
    pub const WILL: u8 = 251;
    /// "I will not use this option" — a refusal, or a request to disable.
    pub const WONT: u8 = 252;
    /// "Please use this option" — a request, or the confirmation of a
    /// `WILL`.
    pub const DO: u8 = 253;
    /// "Please do not use this option."
    pub const DONT: u8 = 254;
    /// Interpret As Command. A literal 0xFF in the data stream is sent as
    /// `IAC IAC`.
    pub const IAC: u8 = 255;
}

/// Telnet option codes, from IANA's Telnet Options registry. Only the
/// ones this crate's users have needed are named; any `u8` is a valid
/// option code and every function here takes one.
pub mod opt {
    /// RFC 856 — 8-bit clean transmission in the direction negotiated.
    pub const BINARY: u8 = 0;
    /// RFC 857 — the side that has this enabled echoes what it receives.
    pub const ECHO: u8 = 1;
    /// RFC 858 — no more GO-AHEADs. With `ECHO`, this is what turns a
    /// half-duplex line-at-a-time session into a character-at-a-time one.
    pub const SUPPRESS_GO_AHEAD: u8 = 3;
    /// RFC 859.
    pub const STATUS: u8 = 5;
    /// RFC 860.
    pub const TIMING_MARK: u8 = 6;
    /// RFC 1091 — the terminal type, exchanged by subnegotiation.
    pub const TERMINAL_TYPE: u8 = 24;
    /// RFC 885.
    pub const END_OF_RECORD: u8 = 25;
    /// RFC 1073 — Negotiate About Window Size.
    pub const NAWS: u8 = 31;
    /// RFC 1079.
    pub const TERMINAL_SPEED: u8 = 32;
    /// RFC 1372.
    pub const REMOTE_FLOW_CONTROL: u8 = 33;
    /// RFC 1184.
    pub const LINEMODE: u8 = 34;
    /// RFC 1572.
    pub const NEW_ENVIRON: u8 = 39;
    /// RFC 2217 — the COM port control option, Telnet's serial-console
    /// extension.
    pub const COM_PORT_OPTION: u8 = 44;

    /// The `IS` sub-command, shared by `TERMINAL-TYPE` (RFC 1091) and the
    /// environment options: "here is my value".
    pub const IS: u8 = 0;
    /// The `SEND` sub-command: "tell me your value".
    pub const SEND: u8 = 1;

    /// The registered name of an option code, for logs and diagnostics.
    ///
    /// `None` for anything not named above — deliberately, so a caller
    /// prints the number rather than a guess. An option code with no name
    /// is a fact worth showing, since it is usually how a peer's private
    /// extension first becomes visible.
    pub fn name(option: u8) -> Option<&'static str> {
        Some(match option {
            BINARY => "BINARY",
            ECHO => "ECHO",
            SUPPRESS_GO_AHEAD => "SUPPRESS-GO-AHEAD",
            STATUS => "STATUS",
            TIMING_MARK => "TIMING-MARK",
            TERMINAL_TYPE => "TERMINAL-TYPE",
            END_OF_RECORD => "END-OF-RECORD",
            NAWS => "NAWS",
            TERMINAL_SPEED => "TERMINAL-SPEED",
            REMOTE_FLOW_CONTROL => "REMOTE-FLOW-CONTROL",
            LINEMODE => "LINEMODE",
            NEW_ENVIRON => "NEW-ENVIRON",
            COM_PORT_OPTION => "COM-PORT-OPTION",
            _ => return None,
        })
    }
}
