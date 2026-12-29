// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

#![doc = include_str!("../README.md")]
#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(docsrs, feature(doc_cfg))]

extern crate alloc;
#[cfg(feature = "std")]
extern crate std;

pub mod connection;
pub mod dialect;
mod error;
mod percent;
#[cfg(feature = "guatiao")]
#[cfg_attr(docsrs, doc(cfg(feature = "guatiao")))]
pub mod schema;
mod split;
pub mod uri;

pub use connection::ConnectionString;
pub use dialect::{Dialect, Resolver, Standard};
pub use error::{ComponentError, Error, LocalError, Problem};
pub use split::scheme_of;
pub use uri::Uri;
