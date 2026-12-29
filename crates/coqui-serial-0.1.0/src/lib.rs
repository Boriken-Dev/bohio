//! A serial console, wherever it actually is.
//!
//! The same terminal byte stream reaches a machine two ways here, and only
//! the first involves a wire with a UART on it:
//!
//! | module | what it opens | feature |
//! |---|---|---|
//! | `device` | a local `COM*` / `/dev/tty*` port | `serial` |
//! | [`tcp`] | a raw socket to a console server | `tcp` (default) |
//! | [`testing`] | an echo server and a socket-pair "cable" to prove `tcp` against | none |
//!
//! `device` is a code span and `tcp` a link on purpose: `device` exists
//! only under the non-default `serial` feature, so an intra-doc link to it
//! does not resolve in a default-features `cargo doc` and fails the build
//! under `-D rustdoc::broken_intra_doc_links`. The asymmetry in the table
//! is the feature column restated.
//!
//! Both deliver bytes the same way — a background reader thread calling
//! [`ByteSink`] — so the code above them does not branch on which one it
//! got. Both take, or decline to take, the same [`PortSettings`], so a
//! baud rate is spelled once no matter where the port is.
//!
//! A third way exists and is deliberately not here: a socket that first
//! *negotiates* the line settings with the far end is RFC 2217, which is
//! Telnet plus one option code. Such a client is its own crate, built on
//! this one — same [`PortSettings`], same [`ByteSink`], same bounded
//! close — and on a Telnet library, and it exists separately because it
//! needs both and neither of those two needs the other. See
//! "What this crate is not" below.
//!
//! ```
//! use coqui_serial::{ByteSink, DataBits, Parity, PortSettings, StopBits};
//!
//! struct Print;
//! impl ByteSink for Print {
//!     fn on_bytes(&self, data: &[u8]) { print!("{}", String::from_utf8_lossy(data)); }
//!     fn on_closed(&self, reason: &str) { eprintln!("closed: {reason}"); }
//! }
//!
//! // 9600 7E1 — spelled once, whichever module opens the port.
//! let settings = PortSettings {
//!     baud: 9600,
//!     data_bits: DataBits::Seven,
//!     parity: Parity::Even,
//!     ..Default::default()
//! };
//! // Whatever is not named keeps the console-server default, 115200 8N1:
//! assert_eq!(settings.stop_bits, StopBits::One);
//! ```
//!
//! Each module's own documentation opens a port with it.
//!
//! # What each transport can and cannot establish
//!
//! Being explicit about this is the whole reason the two are separate
//! modules rather than one with a mode flag.
//!
//! - `device` genuinely applies every setting: the operating system
//!   programs a real UART.
//! - [`tcp`] applies **none** of them, and takes none. A socket has no
//!   line discipline; there is nothing for a baud rate to act on. Carrying
//!   settings here and quietly dropping them is the specific dishonesty
//!   this crate refuses.
//!
//! # Liveness: what makes it safe to drop a sink
//!
//! Every session here owns a reader thread that calls into the sink. Each
//! `close()` sets a stop flag and then waits for that thread — but only
//! for a bounded time, and it will return while the thread is still
//! running rather than hang forever if the underlying handle does not
//! unblock.
//!
//! So `close()` returning is **not** a promise that no further callback
//! can arrive. A caller that frees or invalidates something the sink
//! reaches needs its own guard — typically a flag the sink checks before
//! every callback, cleared before `close()` is called. That shape is
//! deliberately the caller's, because only the caller knows what the sink
//! points at; making it this crate's would mean an unbounded join, and an
//! unbounded join here has been observed to become an unbounded hang in
//! session teardown.
//!
//! # What this crate is not
//!
//! **No network protocol.** [`tcp`] opens a socket and carries bytes; it
//! speaks nothing. Anything that *negotiates* over that socket — RFC 2217
//! being the one that exists — is a protocol layered on top, and lives in
//! its own crate with its own dependencies. This one deliberately has none
//! but `serialport`, and that only behind a feature.
//!
//! That boundary is also where the wire encodings went. [`DataBits`],
//! [`Parity`] and [`StopBits`] name what a serial line *is*; the numeric
//! codes one of those types takes inside a particular protocol's
//! subnegotiation belong to that protocol, not to the vocabulary. So an
//! RFC 2217 client encodes these types and this crate encodes only the one
//! mapping it genuinely owns: `serialport`'s enums, for the port it opens
//! itself.
//!
//! **No configuration format and no URI parsing.** How a user spelled
//! `even` before it became a [`Parity`] is the caller's business.

#![forbid(unsafe_code)]
#![warn(missing_debug_implementations)]

mod join;
mod settings;

#[cfg(feature = "serial")]
pub mod device;
#[cfg(feature = "tcp")]
pub mod tcp;
pub mod testing;

pub use join::join_with_timeout;
pub use settings::{DataBits, FlowControl, Parity, PortSettings, StopBits};

/// Where a session's bytes go.
///
/// Implemented by the caller, called from a reader thread the session
/// owns — so `on_bytes` runs on a thread the caller did not create, and
/// must not block for long or the port's own buffer is what fills up.
///
/// `on_closed` fires at most once, when the far end goes away or the read
/// fails. A session the caller closes deliberately does **not** get an
/// `on_closed`: it already knows.
pub trait ByteSink: Send + Sync {
    fn on_bytes(&self, data: &[u8]);
    fn on_closed(&self, reason: &str);
}

#[cfg(feature = "ws")]
pub mod ws;
