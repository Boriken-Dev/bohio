//! An RFC 2217 client: a serial console reached over Telnet, with the
//! line settings actually negotiated rather than assumed.
//!
//! # What makes this different from a raw socket
//!
//! A plain socket to a console server is a pipe. Bytes go in, bytes come
//! out, and no baud rate exists anywhere in the exchange — which is
//! honest, and is exactly why `coqui-serial`'s `tcp` transport refuses to
//! take a [`PortSettings`] at all.
//!
//! RFC 2217 (<https://www.rfc-editor.org/rfc/rfc2217.txt>) layers a
//! **Telnet option** — COM-PORT-OPTION, code 44 — on an ordinary Telnet
//! connection. The client tells the access server what baud rate, data
//! bits, parity and stop bits it wants; the server **acknowledges** each
//! one with the value it actually applied. `ser2net` in its `telnet(rfc2217)`
//! mode is the reference peer, and terminal servers from Lantronix, Digi
//! and Cisco speak it too.
//!
//! # Why this is a crate of its own
//!
//! Because RFC 2217 is the *intersection* of two protocols that otherwise
//! have nothing to say to each other.
//!
//! `IAC` byte-stuffing, `IAC SB … IAC SE` subnegotiation framing, and a
//! de-framer that survives a TCP read boundary landing anywhere are plain
//! Telnet — that is `coqui-telnet`, which does no I/O at all. What a data
//! bit, a parity mode or a stop bit *is* belongs to serial ports
//! generally — that is `coqui-serial`, which also owns [`ByteSink`] and
//! the local-device and raw-socket transports. Neither crate depends on
//! the other, and putting this code inside either one would end that:
//! a Telnet library that links a COM-port opener, or a serial library
//! that links a Telnet parser. Both arrows are backwards, so the
//! intersection gets its own crate and both arrows point *into* it.
//!
//! What lives here is the COM-PORT-OPTION half: the command table, the
//! four SET-* encoders, the NOTIFY-* decoder, the negotiation state
//! machine, and RFC 2217's own value tables — the numeric codes
//! [`DataBits`], [`Parity`] and [`StopBits`] take on this wire and no
//! other ([`data_bits_to_wire`] and friends).
//!
//! The serial vocabulary is re-exported here, so a consumer that has
//! never heard of `coqui-serial` can implement a sink and build a
//! request while naming one crate. [`FlowControl`](coqui_serial::FlowControl)
//! deliberately is **not** among them: it is the one setting this crate
//! cannot send.
//!
//! ```no_run
//! use std::sync::Arc;
//! use std::time::Duration;
//! use coqui_rfc2217::{connect, ByteSink, Parity, PortSettings, DEFAULT_PORT};
//!
//! # struct Print;
//! # impl ByteSink for Print {
//! #     fn on_bytes(&self, _: &[u8]) {}
//! #     fn on_closed(&self, _: &str) {}
//! # }
//! let wanted = PortSettings { baud: 9600, parity: Parity::Even, ..Default::default() };
//! let (session, outcome) = connect(
//!     "console.example.net",
//!     DEFAULT_PORT,
//!     &wanted.into(),
//!     Duration::from_secs(3),
//!     Arc::new(Print),
//! )?;
//!
//! // The peer's own acknowledgement, not what was asked for:
//! assert_eq!(outcome.settings.parity(), Some(Parity::Even));
//! session.write(b"\r")?;
//! session.close();
//! # Ok::<(), std::io::Error>(())
//! ```
//!
//! # What is implemented, precisely
//!
//! - The option handshake: `IAC WILL COM-PORT-OPTION` out, and `IAC DO
//!   COM-PORT-OPTION` back as the go-ahead. `IAC WONT`/`IAC DONT`, or no
//!   answer at all before the timeout, is a **failure** — [`connect`]
//!   returns an error rather than falling back to a plain byte pipe,
//!   because silently becoming an unnegotiated socket would mean a caller
//!   who asked for negotiated settings never learns they did not get them.
//! - The four core subnegotiations: SET-BAUDRATE (1), SET-DATASIZE (2),
//!   SET-PARITY (3), SET-STOPSIZE (4), each sent once the option is
//!   accepted, with the matching NOTIFY-* reply (101–104) parsed back out
//!   and recorded. The RFC requires the acknowledgement — "Each command
//!   transmitted from the client to the access server must be acknowledged
//!   once the command has been processed" — so waiting for it is
//!   conformance, not caution.
//! - Bytes the peer sends *during* negotiation (banner text, a login
//!   prompt) are buffered and handed to the sink when the reader thread
//!   starts, so nothing is dropped and nothing arrives twice.
//!
//! # What is deliberately not implemented
//!
//! SET-CONTROL (5/105 — flow control and DTR/RTS line control),
//! NOTIFY-LINESTATE (6/106) and NOTIFY-MODEMSTATE (7/107) with their
//! bitmask tables, FLOWCONTROL-SUSPEND/RESUME (8/9, 108/109),
//! SET-LINESTATE-MASK/SET-MODEMSTATE-MASK (10/11, 110/111), PURGE-DATA
//! (12/112), and SIGNATURE (0/100). A peer that sends any of them is
//! parsed and ignored, never misread as one of the four above.
//!
//! One consequence is visible in the API: [`RequestedSettings`] has no
//! flow-control field, because SET-CONTROL is what would carry it.
//!
//! # What a successful negotiation proves
//!
//! That the peer's Telnet engine accepted COM-PORT-OPTION and its NOTIFY-*
//! replies echo the requested values — i.e. the negotiation genuinely
//! happened and was genuinely acknowledged.
//!
//! **Not** that a UART on the far end was reconfigured. An access server
//! may be driving a pty, a loopback or a real device, and nothing in the
//! wire protocol distinguishes them. Treat [`NegotiationOutcome`] as the
//! peer's claim about its own configuration, which is exactly what it is.
//!
//! # Liveness: what makes it safe to drop a sink
//!
//! The session owns a reader thread that calls into the sink.
//! [`Rfc2217Session::close`] sets a stop flag and then waits for that
//! thread — but only for a bounded time, and it will return while the
//! thread is still running rather than hang forever if the socket does
//! not unblock.
//!
//! So `close()` returning is **not** a promise that no further callback
//! can arrive. A caller that frees or invalidates something the sink
//! reaches needs its own guard — typically a flag the sink checks before
//! every callback, cleared before `close()` is called. That shape is
//! deliberately the caller's, because only the caller knows what the sink
//! points at; making it this crate's would mean an unbounded join, and an
//! unbounded join here has been observed to become an unbounded hang in
//! session teardown.

#![forbid(unsafe_code)]
#![warn(missing_debug_implementations)]

mod client;
mod wire;

pub use client::{
    connect, NegotiatedSettings, NegotiationOutcome, RequestedSettings, Rfc2217Session,
    DEFAULT_PORT,
};
pub use wire::{
    data_bits_from_wire, data_bits_to_wire, parity_from_wire, parity_to_wire, stop_bits_from_wire,
    stop_bits_to_wire,
};

/// The serial vocabulary this crate encodes, re-exported from
/// `coqui-serial` so a consumer names one crate.
///
/// `FlowControl` is absent on purpose — see the crate documentation.
pub use coqui_serial::{ByteSink, DataBits, Parity, PortSettings, StopBits};
