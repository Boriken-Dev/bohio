#![doc = include_str!("../README.md")]
#![cfg_attr(docsrs, feature(doc_cfg))]
#![forbid(unsafe_code)]
#![warn(missing_docs, missing_debug_implementations)]
#![warn(
    clippy::std_instead_of_core,
    clippy::std_instead_of_alloc,
    clippy::alloc_instead_of_core
)]

extern crate alloc;

mod codec;
mod convert;
#[cfg(feature = "edit")]
#[cfg_attr(docsrs, doc(cfg(feature = "edit")))]
mod edit;
mod error;
mod formats;
mod loader;
mod paths;
mod update;

pub use codec::{Callbacks, Codec, CodecError};
#[cfg(feature = "edit")]
#[cfg_attr(docsrs, doc(cfg(feature = "edit")))]
pub use edit::Document;
pub use error::Error;
pub use formats::{DEFAULT_MAX_DEPTH, DEFAULT_MAX_SOURCE_BYTES, Detection, Formats, Options};
pub use loader::{DEFAULT_MAX_TOTAL_BYTES, Loader, Merge, MergeValues, ReplaceValues, Source};
pub use paths::{Search, default_configs, system_config_path, user_config_path};
pub use update::{DEFAULT_LOCK_WAIT, FileUpdate};

/// The documentation site's examples, compiled and run as doctests.
#[cfg(doctest)]
mod docs_site {
    #[doc = include_str!("../docs/index.md")]
    struct Index;
    #[doc = include_str!("../docs/getting-started.md")]
    struct GettingStarted;
    #[doc = include_str!("../docs/guide/formats.md")]
    struct RegisterFormats;
    #[doc = include_str!("../docs/guide/automatic-selection.md")]
    struct AutomaticSelection;
    #[doc = include_str!("../docs/guide/sources.md")]
    struct Sources;
    #[doc = include_str!("../docs/guide/paths.md")]
    struct Paths;
    #[doc = include_str!("../docs/guide/merging.md")]
    struct Merging;
    #[doc = include_str!("../docs/guide/serde.md")]
    struct SerdeTypes;
    #[cfg(feature = "edit")]
    #[doc = include_str!("../docs/guide/editing.md")]
    struct Editing;
}
