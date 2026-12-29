//! The virtual console and virtual media of a Dell iDRAC9, as its web pages have them.
//!
//! ```no_run
//! use coqui_idrac_console::{Console, ConsoleEvent, Session, Trust, certificate};
//!
//! # async fn show() -> coqui_idrac_console::Result<()> {
//! let shown = certificate("idrac.example", 443, &Trust::System).await?;
//! let trust = match shown.problem {
//!     None => Trust::System,
//!     // Here a person looks at the certificate and says that it is the right one.
//!     Some(_) => Trust::Certificate(shown.certificate),
//! };
//! let web = Session::login("idrac.example", 443, "root", "secret", &trust).await?;
//! let mut console = Console::open(&web).await?;
//! let controls = console.controls();
//! while let Some(event) = console.next_event().await? {
//!     match event {
//!         ConsoleEvent::Desktop(coqui_vnc::Event::Updated(_)) => {
//!             controls.act(|desktop| println!("{:?}", desktop.picture().pixels().len()));
//!             break;
//!         }
//!         ConsoleEvent::SessionShared => break,
//!         _ => {}
//!     }
//! }
//! console.close().await?;
//! web.logout().await
//! # }
//! ```
//!
//! A controller has six consoles and one place for virtual media, and as it leaves the factory it never takes back one that
//! was left without a goodbye. [`Console::close`] and [`media::VmediaSession::close`] say it.
//!
//! Nothing here logs a token, a cookie or where the controller is.

#![forbid(unsafe_code)]

mod console;
mod error;
pub mod media;
mod socket;
mod tls;
mod vendor;
mod web;

pub use console::{Console, ConsoleEvent, Controls};
pub use coqui_vnc;
pub use error::{Error, Result};
pub use tls::{Shown, Trust, certificate};
pub use vendor::{ClientOp, ShutdownReason};
pub use web::{ReclaimReport, Session, TokenPair, decode_token};
