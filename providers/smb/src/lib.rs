// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `bohio-smb`: a share of an SMB 2 or 3 server (Windows, Samba, a NAS) as a Bohío files source.
//!
//! One source is one connection to one share, signed in as one account. Every message is signed, and a guest or
//! anonymous session offered in place of the account is refused. Building the source never touches the network. A
//! sign-in the server refuses is not tried again by the source, since accounts lock. Everything the account can do on
//! the share, a peer holding the source can do.

#![forbid(unsafe_code)]

mod errors;
mod files;
mod link;
mod paths;
mod settings;
mod wire;

use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::guatiao::{Provider, Status};
use bohio_api::model::SourceInfo;
use bohio_api::{Directory, FilesSource};

pub use crate::settings::SmbSettings;

/// The provider's id: `[source.<name>] provider = "smb"`.
pub const ID: &str = "smb";

/// A share of an SMB server.
#[derive(Default, Provider)]
#[provider(
    FilesSource,
    id = "smb",
    name = "smb",
    crate = ::bohio_api::guatiao,
    config = SmbSettings
)]
pub struct Smb {
    share: Option<files::Share>,
}

impl TryFrom<SmbSettings> for Smb {
    type Error = ProviderError;

    /// Checks the settings and starts the runtime; nothing touches the network.
    fn try_from(settings: SmbSettings) -> Result<Self, Self::Error> {
        Self::make(settings, None)
    }
}

impl Smb {
    /// Builds a source using a password shared with other clients for this account.
    ///
    /// # Errors
    /// As in the settings conversion. No password is read and no network connection is made.
    pub fn with_password(
        settings: SmbSettings,
        password: bohio_api::sign_in::SharedPassword,
    ) -> Result<Self, ProviderError> {
        Self::make(settings, Some(password))
    }

    fn make(
        settings: SmbSettings,
        password: Option<bohio_api::sign_in::SharedPassword>,
    ) -> Result<Self, ProviderError> {
        let read = settings.read(password)?;
        for line in settings.non_default() {
            tracing::warn!("non-default: smb source {}: {line}", read.target());
        }
        Ok(Self {
            share: Some(files::Share(link::Link::new(read)?)),
        })
    }
}

impl core::fmt::Debug for Smb {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Smb")
            .field(
                "share",
                &self.share.as_ref().map(|share| share.0.settings.target()),
            )
            .finish()
    }
}

impl Smb {
    fn share(&self) -> Result<&files::Share, ProviderError> {
        self.share
            .as_ref()
            .ok_or_else(|| ProviderError::new(Status::GUATIAO_ERR_NULL, "no share is configured"))
    }
}

impl FilesSource for Smb {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        Ok(self.share()?.describe())
    }

    fn open_dir(&self, path: &str) -> Result<Object<dyn Directory>, ProviderError> {
        FilesSource::open_dir(self.share()?, path)
    }

    fn rename_across(
        &self,
        from_root: &str,
        from: &str,
        to_root: &str,
        to: &str,
        overwrite: bool,
    ) -> Result<(), ProviderError> {
        FilesSource::rename_across(self.share()?, from_root, from, to_root, to, overwrite)
    }
}

bohio_api::guatiao::local_providers!(
    id = "bohio-smb",
    version = env!("CARGO_PKG_VERSION"),
    providers = [Smb]
);
