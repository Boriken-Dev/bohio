// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `bohio-nt`: one Windows machine as one Bohío source, with one address and one account.
//!
//! Its desktop is `bohio-rdp`'s, its commands and PowerShell prompt `bohio-winrm`'s, its files `bohio-smb`'s, and its
//! power is `shutdown.exe` over the commands. Building the source never touches the network. The parts share what is
//! known of the password: once the machine turned it down, no part sends it again until the source is made anew, since
//! accounts lock. Everything the account can do there by any of them, a peer holding the source can do.

#![forbid(unsafe_code)]

mod account;
mod files;
mod power;
mod settings;

use std::sync::Arc;

use bohio_api::ask::Nobody;
use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::guatiao::{Provider, Status};
use bohio_api::model::{DesktopOpen, ExecStart, PowerState, SourceInfo, TerminalOpen};
use bohio_api::sign_in::SharedPassword;
use bohio_api::{
    Asker, DesktopSession, DesktopSource, Directory, ExecSource, FilesSource, PowerSource, Process,
    Terminal, TerminalSource, unavailable, vocab,
};
use bohio_rdp::{Rdp, RdpConfig};
use bohio_smb::Smb;
use bohio_winrm::{Winrm, WinrmSettings};

use crate::account::{Account, At, Owner, answers};
pub use crate::settings::{NtSettings, Part, Table};

/// The provider's id: `[source.<name>] provider = "nt"`.
pub const ID: &str = "nt";

struct Desktop {
    at: At,
    config: RdpConfig,
    source: Rdp,
}

struct Commands {
    at: At,
    settings: WinrmSettings,
    source: Winrm,
}

struct Shared {
    at: At,
    source: Box<dyn FilesSource>,
}

struct Machine {
    account: Account,
    /// A password was configured, so nobody is asked for one.
    configured: bool,
    rdp: Option<Desktop>,
    winrm: Option<Commands>,
    /// The files, or why there are none.
    files: Result<Shared, &'static str>,
}

/// A Windows machine: its desktop, commands, prompt, files and power.
#[derive(Default, Provider)]
#[provider(
    DesktopSource,
    ExecSource,
    TerminalSource,
    FilesSource,
    PowerSource,
    id = "nt",
    name = "Windows machine",
    crate = ::bohio_api::guatiao,
    config = NtSettings
)]
pub struct Nt {
    machine: Option<Machine>,
}

impl TryFrom<NtSettings> for Nt {
    type Error = ProviderError;

    /// Checks the settings of every part that is on; nothing touches the network.
    fn try_from(settings: NtSettings) -> Result<Self, Self::Error> {
        Self::made(&settings, None)
    }
}

impl core::fmt::Debug for Nt {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Nt")
            .field(
                "machine",
                &self.machine.as_ref().map(|machine| &machine.account.host),
            )
            .finish()
    }
}

/// An error of a part's settings, said as that part's.
fn of_part(part: &str, error: ProviderError) -> ProviderError {
    ProviderError::new(error.status, &format!("{part}: {}", error.message()))
}

impl Nt {
    fn made(
        settings: &NtSettings,
        owner: Option<Arc<Object<dyn Asker>>>,
    ) -> Result<Self, ProviderError> {
        let read = settings.read()?;
        let configured = read.password.is_some();
        let password = SharedPassword::new(read.password);
        let rdp = read
            .rdp
            .map(|config| {
                let at = At {
                    port: config.port,
                    limit: config.connect_timeout.get(),
                };
                let source = Rdp::with_password(config.clone(), password.clone())
                    .map_err(|error| of_part("rdp", error))?;
                Ok::<_, ProviderError>(Desktop { at, config, source })
            })
            .transpose()?;
        let winrm = read
            .winrm
            .map(|settings| {
                let source = Winrm::with_password(settings.clone(), password.clone())
                    .map_err(|error| of_part("winrm", error))?;
                let port = settings.port.map_or(
                    if settings.tls { 5986 } else { 5985 },
                    // The source was built, so it is a port.
                    |port| u16::try_from(port).unwrap_or_default(),
                );
                let at = At {
                    port,
                    limit: settings.connect_timeout.get(),
                };
                Ok::<_, ProviderError>(Commands {
                    at,
                    settings,
                    source,
                })
            })
            .transpose()?;
        let share = |settings: bohio_smb::SmbSettings| {
            let at = At {
                port: u16::try_from(settings.port).unwrap_or_default(),
                limit: settings.connect_timeout.get(),
            };
            let source = Smb::with_password(settings, password.clone())
                .map_err(|error| of_part("smb", error))?;
            Ok::<_, ProviderError>((at, source))
        };
        let files = match read.files {
            settings::Files::Off => Err("files are turned off (`smb.enabled`)"),
            settings::Files::Unnamed => Err("no share is named: set `smb.share` or `smb.shares`"),
            settings::Files::One(settings) => {
                let (at, source) = share(settings)?;
                Ok(Shared {
                    at,
                    source: Box::new(source),
                })
            }
            settings::Files::Several(several) => {
                let mut at = None;
                let mut shares = Vec::with_capacity(several.len());
                for (name, settings) in several {
                    let (reached, source) = share(settings)?;
                    at = Some(reached);
                    shares.push((name, source));
                }
                Ok(Shared {
                    // The same for each: they differ in their share alone.
                    at: at.ok_or_else(|| {
                        ProviderError::new(Status::GUATIAO_ERR_BAD_VALUE, "smb: no share")
                    })?,
                    source: Box::new(files::Shares::new(shares)),
                })
            }
        };
        Ok(Self {
            machine: Some(Machine {
                account: Account::new(read.host, read.user, password, owner),
                configured,
                rdp,
                winrm,
                files,
            }),
        })
    }

    /// A source that is `asker`'s: a password it was not configured with is asked of them, once, for every part, and a
    /// certificate of the desktop is theirs to judge. Whoever else opens something is asked nothing. Describing the source
    /// asks nothing.
    ///
    /// # Errors
    ///
    /// As [`Nt::try_from`].
    pub fn attended(settings: NtSettings, asker: Object<dyn Asker>) -> Result<Self, ProviderError> {
        Self::made(&settings, Some(Arc::new(asker)))
    }

    /// Why no part signs in any more: what the machine said when it turned down the source's own password.
    #[must_use]
    pub fn refusal(&self) -> Option<&str> {
        self.machine.as_ref()?.account.password.refusal()
    }

    fn machine(&self) -> Result<&Machine, ProviderError> {
        self.machine
            .as_ref()
            .ok_or_else(|| ProviderError::new(Status::GUATIAO_ERR_NULL, "no machine is configured"))
    }
}

const NO_DESKTOP: &str = "the desktop is turned off (`rdp.enabled`)";
const NO_WINRM: &str =
    "commands, the prompt and power go over WinRM, which is turned off (`winrm.enabled`)";

/// A kind of a part that is not served.
fn absent(lacks: &[&str], why: &str) -> SourceInfo {
    SourceInfo::new(ID, &[], lacks).unavailable(why)
}

impl Machine {
    fn rdp(&self) -> Result<&Desktop, ProviderError> {
        self.rdp.as_ref().ok_or_else(|| unavailable(NO_DESKTOP))
    }

    fn winrm(&self) -> Result<&Commands, ProviderError> {
        self.winrm.as_ref().ok_or_else(|| unavailable(NO_WINRM))
    }

    fn files(&self) -> Result<&Shared, ProviderError> {
        self.files.as_ref().map_err(|why| unavailable(why))
    }

    /// Whether whoever opens something is asked for a password that is not configured.
    fn asks_openers(&self) -> bool {
        !self.configured && self.account.owner.is_none()
    }

    /// `info` of a part as this source's, for what it can be told of without a password: once there is one, what the part
    /// says stands. `asks` is whether this kind brings whoever opens it, who can then be asked.
    fn described(&self, mut info: SourceInfo, at: At, asks: bool) -> SourceInfo {
        ID.clone_into(&mut info.provider);
        if self.account.password.get().is_some() {
            return match self.account.password.refusal() {
                Some(why) => info.unavailable(why),
                None => info,
            };
        }
        info.available = true;
        info.reason = None;
        if let Err(why) = self.account.reach(at) {
            return info.unavailable(&why);
        }
        let askable = match &self.account.owner {
            Some(owner) => answers(owner),
            None => asks,
        };
        if askable {
            info
        } else {
            info.unavailable(self.account.nobody().message())
        }
    }

    /// `info` with the word for asking where it belongs: offered only while whoever opens may be asked.
    fn asking(&self, mut info: SourceInfo, word: &str, offered: bool) -> SourceInfo {
        info.offers.retain(|held| held != word);
        info.lacks.retain(|held| held != word);
        if offered {
            info.offers.push(word.to_owned());
        } else {
            info.lacks.push(word.to_owned());
        }
        info
    }

    fn open_desktop(
        &self,
        request: DesktopOpen,
        asker: Object<dyn Asker>,
    ) -> Result<Object<dyn DesktopSession>, ProviderError> {
        let desktop = self.rdp()?;
        let asker = match &self.account.owner {
            Some(owner) => Owner(Arc::clone(owner)).into_object(),
            None => asker,
        };
        if self.account.password.get().is_none() && !answers(&asker) {
            return Err(self.account.nobody());
        }
        if self.asks_openers() {
            let theirs = self.account.of(&asker)?;
            return Rdp::with_password(desktop.config.clone(), theirs)?.open_with(request, asker);
        }
        desktop.source.open_with(request, asker)
    }
}

impl DesktopSource for Nt {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        use vocab::desktop as word;
        let machine = self.machine()?;
        let Some(desktop) = &machine.rdp else {
            return Ok(absent(
                &[
                    word::CAPTURE,
                    word::INPUT,
                    word::CLIPBOARD,
                    word::LOCK_DETECTION,
                    word::MULTI_DISPLAY,
                ],
                NO_DESKTOP,
            ));
        };
        let info = DesktopSource::describe(&desktop.source)?;
        let known = machine.account.password.get().is_some();
        let mut info = machine.described(info, desktop.at, true);
        // RDP signs in only to open a desktop: what is told of it is that the machine takes the connection.
        if known
            && info.available
            && let Err(why) = machine.account.reach(desktop.at)
        {
            info = info.unavailable(&why);
        }
        let asks = machine.account.owner.is_none();
        Ok(machine.asking(info, word::ASKS, asks))
    }

    fn open(&self) -> Result<Object<dyn DesktopSession>, ProviderError> {
        self.machine()?
            .open_desktop(DesktopOpen::default(), Asker::into_object(Nobody))
    }

    fn open_with(
        &self,
        request: DesktopOpen,
        asker: Object<dyn Asker>,
    ) -> Result<Object<dyn DesktopSession>, ProviderError> {
        self.machine()?.open_desktop(request, asker)
    }
}

impl ExecSource for Nt {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        use vocab::exec as word;
        let machine = self.machine()?;
        let Some(winrm) = &machine.winrm else {
            return Ok(absent(&[word::START], NO_WINRM));
        };
        let info = ExecSource::describe(&winrm.source)?;
        Ok(machine.described(info, winrm.at, false))
    }

    fn start(&self, request: ExecStart) -> Result<Object<dyn Process>, ProviderError> {
        let machine = self.machine()?;
        let winrm = machine.winrm()?;
        machine.account.ready()?;
        winrm.source.start(request)
    }
}

impl TerminalSource for Nt {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        use vocab::terminal as word;
        let machine = self.machine()?;
        let Some(winrm) = &machine.winrm else {
            return Ok(absent(&[word::READ, word::WRITE], NO_WINRM));
        };
        let info = TerminalSource::describe(&winrm.source)?;
        let asks = machine.asks_openers();
        let info = machine.described(info, winrm.at, asks);
        Ok(machine.asking(info, word::ASKS, asks))
    }

    fn open(&self, request: TerminalOpen) -> Result<Object<dyn Terminal>, ProviderError> {
        let machine = self.machine()?;
        let winrm = machine.winrm()?;
        machine.account.ready()?;
        winrm.source.open(request)
    }

    fn open_asking(
        &self,
        request: TerminalOpen,
        asker: Object<dyn Asker>,
    ) -> Result<Object<dyn Terminal>, ProviderError> {
        let machine = self.machine()?;
        let winrm = machine.winrm()?;
        if !machine.asks_openers() {
            return TerminalSource::open(self, request);
        }
        if !answers(&asker) {
            return Err(machine.account.nobody());
        }
        let theirs = machine.account.of(&asker)?;
        if theirs.get().is_none() {
            machine.account.ask(&asker, &theirs)?;
        }
        // The terminal keeps its own connection, and with it the password, for as long as it is open.
        Winrm::with_password(winrm.settings.clone(), theirs)?.open(request)
    }
}

impl FilesSource for Nt {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        use vocab::files as word;
        let machine = self.machine()?;
        match &machine.files {
            Err(why) => Ok(absent(&[word::READ, word::WRITE], why)),
            Ok(files) => {
                let info = files.source.describe()?;
                Ok(machine.described(info, files.at, false))
            }
        }
    }

    fn open_dir(&self, path: &str) -> Result<Object<dyn Directory>, ProviderError> {
        let machine = self.machine()?;
        let files = machine.files()?;
        machine.account.ready()?;
        files.source.open_dir(path)
    }

    fn rename_across(
        &self,
        from_root: &str,
        from: &str,
        to_root: &str,
        to: &str,
        overwrite: bool,
    ) -> Result<(), ProviderError> {
        let machine = self.machine()?;
        let files = machine.files()?;
        machine.account.ready()?;
        files
            .source
            .rename_across(from_root, from, to_root, to, overwrite)
    }
}

impl PowerSource for Nt {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        let machine = self.machine()?;
        let mut info = power::describe();
        if machine.winrm.is_none() {
            return Ok(info.unavailable(NO_WINRM));
        }
        let exec = ExecSource::describe(self)?;
        info.available = exec.available;
        info.reason = exec.reason;
        Ok(info)
    }

    fn state(&self) -> Result<PowerState, ProviderError> {
        let machine = self.machine()?;
        let winrm = machine.winrm()?;
        machine.account.ready()?;
        power::state(&winrm.source)
    }

    fn act(&self, action: &str) -> Result<PowerState, ProviderError> {
        let machine = self.machine()?;
        // Nobody is asked for a password for an action there is none of.
        power::arguments(action)?;
        let winrm = machine.winrm()?;
        machine.account.ready()?;
        power::act(&winrm.source, action)
    }
}

bohio_api::guatiao::local_providers!(
    id = "bohio-nt",
    version = env!("CARGO_PKG_VERSION"),
    providers = [Nt]
);
