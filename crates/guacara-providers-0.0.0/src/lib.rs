//! The providers that ship built into Guácara's own programs, each behind its feature. The library links none: a host
//! hands [`all`] to `guacara::Builder::libraries`, or leaves this crate out and links or loads its own.

#![cfg_attr(docsrs, feature(doc_cfg))]

use guacara_api::guatiao::library::Host;
use guacara_api::guatiao::library::kind::LibraryParts;

/// A linked library's name in a report, and the function that says what providers it has.
pub type Linked = (&'static str, fn(Host) -> Option<LibraryParts>);

/// Every provider built in, in the order a person is offered them: the first needs no account and no other program.
#[must_use]
pub fn all() -> Vec<Linked> {
    vec![
        #[cfg(feature = "file")]
        ("guacara-file", file::library),
        #[cfg(feature = "system")]
        ("guacara-system", system::library),
        #[cfg(feature = "bitwarden")]
        ("guacara-bitwarden", bitwarden::library),
        #[cfg(feature = "remote")]
        ("guacara-remote", remote::library),
        #[cfg(feature = "memory")]
        ("guacara-memory", memory::library),
    ]
}

#[cfg(feature = "file")]
mod file {
    guacara_api::guatiao::local_providers!(
        id = "guacara-secrets-file",
        version = ::core::env!("CARGO_PKG_VERSION"),
        providers = [guacara_secrets_file::FileStore],
    );
}

#[cfg(feature = "system")]
mod system {
    guacara_api::guatiao::local_providers!(
        id = "guacara-secrets-system",
        version = ::core::env!("CARGO_PKG_VERSION"),
        providers = [guacara_secrets_system::System],
    );
}

#[cfg(feature = "bitwarden")]
mod bitwarden {
    guacara_api::guatiao::local_providers!(
        id = "guacara-secrets-bitwarden",
        version = ::core::env!("CARGO_PKG_VERSION"),
        providers = [guacara_secrets_bitwarden::Bitwarden],
    );
}

#[cfg(feature = "remote")]
mod remote {
    guacara_api::guatiao::local_providers!(
        id = "guacara-secrets-remote",
        version = ::core::env!("CARGO_PKG_VERSION"),
        providers = [guacara_secrets_remote::Remote],
    );
}

#[cfg(feature = "memory")]
mod memory {
    guacara_api::guatiao::local_providers!(
        id = "guacara-secrets-memory",
        version = ::core::env!("CARGO_PKG_VERSION"),
        providers = [guacara_secrets_memory::Memory],
    );
}
