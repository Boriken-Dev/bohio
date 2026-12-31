//! The core of the Bohío app.
//!
//! [`BohioApp`] opens sessions, each a terminal or the desktop of a Bohío node, or a terminal of a
//! machine without Bohío that this program reaches itself, and keeps what happens in all of them in
//! one bounded queue. An app opens, reads the queue with a wait, and acts on a session by its number; nothing here
//! calls the app back.
//!
//! [`BohioApp::search`] looks for machines, and tells what it finds in the same queue.
//!
//! [`BohioApp::check`] looks whether the machines of kept connections answer, and tells it there too.
//!
//! [`BohioApp::collection`] is what the person keeps: the connections to open, and what was opened.
//!
//! [`BohioApp::vaults`] are the vaults their passwords are kept in.
//!
//! An app in another language reaches the same through guatiao: [`CoreProvider`] serves the kinds of [`kinds`].

#![forbid(unsafe_code)]

mod address;
mod app;
mod behind;
mod clip;
mod desktop;
mod gate;
mod hands;
mod here;
pub mod kinds;
mod link;
mod local;
mod made;
pub mod model;
mod provider;
mod questions;
mod queue;
mod reach;
mod relay;
mod saved;
mod search;
mod sound;
mod terminal;
mod vault;
mod video;

pub use app::{BohioApp, Error, Session};
pub use behind::GatewayOptions;
pub use provider::CoreProvider;
pub use saved::{Carrier, NodeOptions, forms, request_of};
pub use vault::{VaultError, Vaults};

/// The protocols this program opens itself, and what looks for machines.
#[must_use]
pub fn protocols() -> model::Protocols {
    here::protocols()
}

/// The port a machine of `scheme` is usually at; `None` where no address has one.
#[must_use]
pub fn usual_port(scheme: &str) -> Option<u16> {
    here::usual_port(scheme)
}

/// A connection, not kept yet, that opens what `request` does.
///
/// # Errors
///
/// [`Error::BadRequest`] when its address does not read.
pub fn connection_of(request: &model::Open) -> Result<bohio_app_collection::Connection, Error> {
    saved::connection(request).map_err(Error::BadRequest)
}

/// What an address a person typed shows when nothing else is said: a screen for a protocol whose machines show one, and
/// a terminal for any other, a node too.
#[must_use]
pub fn usual_surface(address: &str) -> model::Surface {
    here::usual(&address::own_scheme(address).unwrap_or_default())
}

/// Whether the machine `address` names gives a terminal.
#[must_use]
pub fn has_a_terminal(address: &str) -> bool {
    address::own_scheme(address).is_none_or(|scheme| here::has_a_terminal(&scheme))
}
