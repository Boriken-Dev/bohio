//! A serial byte stream over a WebSocket: the transport, and a trait for
//! a vendor dialect to plug into.
//!
//! Many appliances expose a serial console over a WebSocket rather than
//! over a socket you can `connect` to -- Proxmox VE's `termproxy`,
//! TrueNAS's webshell, ttyd, GateOne, and a range of BMC/IPMI web
//! consoles. The transport is the same every time: a `wss://` upgrade, a
//! reader loop, and binary frames carrying terminal bytes. What differs
//! is a thin dialect on top: whether there is a second, stream-level
//! login after the upgrade, whether outbound data is framed, and whether
//! resize and keepalive exist at all.
//!
//! This crate is the part that does not differ, plus a [`Dialect`] trait
//! for the part that does.
//!
//! ```no_run
//! use std::sync::Arc;
//! use coqui_serial::ws::{connect, Raw, WsParams};
//! use coqui_serial::ByteSink;
//!
//! struct Print;
//! impl ByteSink for Print {
//!     fn on_bytes(&self, data: &[u8]) { print!("{}", String::from_utf8_lossy(data)); }
//!     fn on_closed(&self, reason: &str) { eprintln!("closed: {reason}"); }
//! }
//!
//! let params = WsParams { path: "/socket".into(), ..WsParams::default() };
//! let session = connect("example.net", 443, &params, Arc::new(Raw), Arc::new(Print))?;
//! session.write(b"\n")?;
//! session.close();
//! # Ok::<(), std::io::Error>(())
//! ```
//!
//! # Writing a dialect
//!
//! Implement [`Dialect`]. Every method has a default that is correct for
//! a raw byte pipe, so a dialect writes only what it actually changes --
//! and [`Raw`] itself implements the trait with an **empty body**, which
//! is the property the trait is shaped around rather than a coincidence.
//! Proxmox's dialect, the one this was derived from, needs four of the
//! five methods; a dialect that only authenticates needs one.
//!
//! # `wss://` only
//!
//! There is no plaintext `ws://` support, and that is a deliberate
//! narrowing rather than an omission. A serial console carries a login
//! prompt and whatever is typed at it, and the endpoints this exists for
//! are HTTPS-only in practice. Adding plaintext would mean shipping a
//! code path nothing here has exercised, on the one connection type where
//! the consequence of getting it wrong is a password on the wire.
//!
//! # What this crate does NOT do
//!
//! - **No reconnection.** A closed session is closed; the caller decides
//!   whether to open another. Reconnecting under a caller that is
//!   tracking session state produces two disagreeing ideas of "connected".
//! - **No terminal emulation.** Bytes in, bytes out. Interpreting escape
//!   sequences belongs to whatever renders them.
//! - **No credential storage.** [`WsParams::authorization`] is sent
//!   verbatim and never retained beyond the connection attempt.

#![warn(missing_debug_implementations)]

// **`ByteSink` is NOT redeclared here.** It used to be: this transport
// lived in its own crate (`batey-serial-ws`) and declared a trait
// character-identical to `coqui_serial::ByteSink` -- same name, same
// supertraits, same two methods. Anything using both then had to
// implement both and forward one to the other, which `batey-serial` did.
//
// That adapter was the whole cost of the duplication, and folding the
// transport in here deletes it: three transports, one vocabulary, one
// sink.
mod dialect;
mod encode;
mod session;
mod tls;

pub use dialect::{Dialect, Handshake, Raw};
pub use session::{WsParams, WsSession, connect};
pub use tls::{TrustMode, parse_trust_mode};
