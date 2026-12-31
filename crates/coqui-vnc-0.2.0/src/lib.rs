//! VNC for clients: the RFB protocol from the first byte to the last, without input or output of its own.
//!
//! - [`Login`] agrees on the security, asks the program who logs in, and leads to a [`Connection`].
//! - [`Connection`] is a [`Session`] with its encryption. Bytes go in, and out come [`Event`]s, bytes to send, and the
//!   desktop's [`Picture`].
//! - [`Client`] runs both on a stream of Tokio's (feature `tokio`, on by default).
//!
//! What a server can do beyond pictures, keys and pointer is asked for in [`Options`] and told in [`Event::Supports`]:
//! clipboards with text, formatted text and pictures, sound, other sizes and several screens, pointer pictures, the state of
//! the lock keys, power. An [`Extension`] adds what this crate does not know.
//!
//! What a server sends is never trusted: sizes are bounded before memory is taken, and nothing it sends can make this crate
//! panic.

#![forbid(unsafe_code)]
#![warn(missing_docs)]
#![warn(clippy::std_instead_of_core, clippy::std_instead_of_alloc)]

extern crate alloc;

/// Builds the example of the README.
#[cfg(all(doctest, feature = "tokio"))]
#[doc = include_str!("../README.md")]
struct Readme;

#[cfg(feature = "tokio")]
mod client;
mod clipboard;
mod connection;
mod decode;
mod error;
mod event;
mod extension;
#[cfg(test)]
mod golden;
mod input;
mod login;
mod number;
mod options;
mod picture;
mod pixel;
mod session;
mod sound;
mod wire;

#[cfg(feature = "tokio")]
pub use client::{Answer, Client, Controls, Host};
pub use clipboard::{Clipboard, ClipboardItem, Formats};
pub use connection::Connection;
pub use decode::{Cursor, Encoding};
pub use error::Error;
pub use event::{Event, Feature, Lamps, ResizeAnswer, Screen, Video};
pub use extension::{Exchange, Extension};
pub use input::{Buttons, Key, Power};
pub use login::{Credentials, Login, LoginOptions, Question, SignIn, Tls, Trust};
pub use options::Options;
pub use picture::{Picture, Rect};
pub use pixel::PixelFormat;
pub use session::{Desktop, Session};
pub use sound::{Sample, Sound, SoundFormat};
pub use wire::{Reader, Stop};
