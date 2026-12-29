//! What the Bohío app keeps.
//!
//! A [`Collection`] is a store of [`Connection`]s, [`Host`]s, [`Folder`]s, [`Profile`]s and [`Source`]s, of what was
//! opened, of the machines the person trusts, and of the apps they share with ([`Guest`], [`Share`]). [`Shelf`] is all of it read at once, and says what a connection opens with once everything it inherits is
//! applied ([`Shelf::connection`]). [`import`] reads the one file earlier versions kept, and [`others`] what other
//! tools keep.
//!
//! No password is in a record: a record holds references, which a store of secrets resolves.

#![forbid(unsafe_code)]

mod form;
pub mod import;
pub mod others;
mod record;
mod resolve;
mod setup;
mod store;
mod typed;
mod vault_file;

pub use form::RecordForm;
pub use record::{
    Choices, Connection, Folder, Guest, Host, Kind, Leftover, Match, Opening, Profile, Record,
    Share, Source, Trusted,
};
pub use resolve::{Layer, Resolved, Stated};
pub use setup::{Error as SetupError, Setup, VaultTable};
pub use store::{Collection, Contents, Error, Kept, Shared, Shelf};
pub use typed::{Typed, fragment, fragment_of, may_be_shown, options_of, settings_of};
pub use vault_file::{NotToml, VaultChangeError, VaultFiles};

/// A new id for a record.
#[must_use]
pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}
