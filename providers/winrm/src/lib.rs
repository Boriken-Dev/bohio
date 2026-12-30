// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `bohio-winrm`: a Windows machine reached over WinRM (PowerShell remoting) as Bohío sources, with nothing installed
//! on it.
//!
//! It serves the machine's processes (a program with its arguments, folder, environment and streams as bytes) and a
//! PowerShell prompt. The connection is HTTP with every message sealed by the sign-in (NTLM or Kerberos), or HTTPS;
//! an unsealed message is never sent or taken over HTTP. Building the source never touches the network. A sign-in the
//! server refuses is sent once and never again by the source, since accounts lock. Everything the account can do
//! through PowerShell there, a peer holding the source can do.

#![forbid(unsafe_code)]

mod client;
mod connection;
mod editor;
mod errors;
mod exec;
mod host;
mod kdc;
mod link;
mod observe;
mod quote;
mod seal;
mod session;
mod settings;
mod shell;
mod soap;
mod terminal;

use std::sync::Arc;

use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::guatiao::{Provider, Status};
use bohio_api::model::{ExecStart, SourceInfo, TerminalOpen};
use bohio_api::{ExecSource, Process, Terminal, TerminalSource};

pub use crate::settings::WinrmSettings;

/// The provider's id: `[source.<name>] provider = "winrm"`.
pub const ID: &str = "winrm";

/// Commands and a PowerShell prompt on a Windows machine over WinRM. WinRM holds output that keeps coming with pauses
/// under about half a second until a pause or a full reply. Programs that draw the screen do not work at the prompt.
#[derive(Default, Provider)]
#[provider(
    ExecSource,
    TerminalSource,
    id = "winrm",
    name = "winrm",
    crate = ::bohio_api::guatiao,
    config = WinrmSettings
)]
pub struct Winrm {
    link: Option<Arc<link::Link>>,
}

impl TryFrom<WinrmSettings> for Winrm {
    type Error = ProviderError;

    /// Checks the settings and starts the runtime; nothing touches the network.
    fn try_from(settings: WinrmSettings) -> Result<Self, Self::Error> {
        Self::make(settings, None)
    }
}

impl Winrm {
    /// Builds a source using a password shared with other clients for this account.
    ///
    /// # Errors
    /// As in the settings conversion. No password is read and no network connection is made.
    pub fn with_password(
        settings: WinrmSettings,
        password: bohio_api::sign_in::SharedPassword,
    ) -> Result<Self, ProviderError> {
        Self::make(settings, Some(password))
    }

    fn make(
        settings: WinrmSettings,
        password: Option<bohio_api::sign_in::SharedPassword>,
    ) -> Result<Self, ProviderError> {
        let read = settings.read(password)?;
        for line in settings.non_default() {
            tracing::warn!("non-default: winrm source {}: {line}", read.url());
        }
        Ok(Self {
            link: Some(link::Link::new(read)?),
        })
    }
}

impl core::fmt::Debug for Winrm {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Winrm")
            .field(
                "server",
                &self.link.as_ref().map(|link| link.client.settings.url()),
            )
            .finish()
    }
}

impl Winrm {
    fn link(&self) -> Result<&Arc<link::Link>, ProviderError> {
        self.link
            .as_ref()
            .ok_or_else(|| ProviderError::new(Status::GUATIAO_ERR_NULL, "no server is configured"))
    }

    /// `info`, unavailable with the reason when the server cannot be reached and signed in to.
    fn checked(&self, info: SourceInfo) -> Result<SourceInfo, ProviderError> {
        let link = self.link()?;
        // A check with no password would be kept as a refusal of the sign-in.
        if link.client.settings.password.get().is_none() {
            return Ok(info.unavailable("no password was given yet"));
        }
        Ok(match link.block_on(link.client.check()) {
            Ok(()) => info,
            Err(failure) => info.unavailable(&failure.to_string()),
        })
    }
}

impl ExecSource for Winrm {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        self.checked(exec::describe())
    }

    fn start(&self, request: ExecStart) -> Result<Object<dyn Process>, ProviderError> {
        Ok(exec::start(self.link()?, &request)?.into_object())
    }
}

impl TerminalSource for Winrm {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        self.checked(terminal::describe())
    }

    fn open(&self, request: TerminalOpen) -> Result<Object<dyn Terminal>, ProviderError> {
        Ok(terminal::open(self.link()?, &request)?.into_object())
    }
}

bohio_api::guatiao::local_providers!(
    id = "bohio-winrm",
    version = env!("CARGO_PKG_VERSION"),
    providers = [Winrm]
);
