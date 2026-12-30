#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

use core::fmt;
use core::time::Duration;
use std::path::PathBuf;

use guacara_api::error::bad_value;
use guacara_api::guatiao::library::ProviderError;
use guacara_api::guatiao::{FromValue, Provider, Schema, ToValue, Value};
use guacara_api::{
    Answer as _, Caller, Host, Listed, Listing, LockState, Looked, Looking, Outcome, ProviderInfo,
    Read, Reading, Removing, SecretProvider, SettingUse, Vaulted, Vaulting, Writing, Written,
};
use guacara_link::{Dialer, Error, PeerId, Route, door};

/// Who to ask. Unknown keys are refused.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq, Default)]
#[map(default, deny_unknown_fields, crate = ::guacara_api::guatiao)]
pub struct RemoteSettings {
    /// Where it listens: `tcp://HOST:PORT`, `ws://`, `wss://` or `webtransport://` with a host, `serial://` with a port of this
    /// computer, or on this computer `pipe://NAME` or `pipe:///PATH`. Left out, where vaults are shared on this computer: what the
    /// variable `GUACARA_SOCK` names, or else the usual place.
    #[schema(
        title = "Address",
        annotate("x-guacara-use", SettingUse::MACHINE_ADDRESS)
    )]
    pub address: String,
    /// Its id, `sha256:...`, as pairing with it gave. Another one at that address is not asked. On this computer it can be left out:
    /// the system says that what listens there is this user's.
    #[schema(title = "Id", annotate("x-guacara-use", SettingUse::MACHINE_ID))]
    pub peer: String,
    /// The hash of the certificate it has there over `wss` or `webtransport`, `sha256:...`. Left out, the system's authorities say.
    /// Its own key is proven besides.
    #[schema(
        title = "Certificate",
        annotate("x-guacara-use", SettingUse::MACHINE_CERTIFICATE)
    )]
    pub certificate: Option<String>,
    /// The file that holds the identity to ask as, made when it is not there. Absent, `guacara/identity.pem` in the user's
    /// configuration directory, which pairing uses too, and on this computer `guacara/programs/NAME.pem` by the name of the program.
    #[schema(
        title = "This machine's identity",
        format = "new-file-path",
        annotate("x-guacara-use", SettingUse::MACHINE_IDENTITY)
    )]
    pub identity: Option<PathBuf>,
}

/// A provider whose items are another Guácara's, of another machine or shared on this computer: the ones it lets this one use,
/// each named `<instance>/<item>` as it is there.
#[derive(Provider)]
#[provider(
    SecretProvider,
    config = RemoteSettings,
    id = "remote",
    name = "Another Guácara",
    crate = ::guacara_api::guatiao
)]
pub struct Remote {
    far: Dialer,
    /// Where a lock of theirs is, in words.
    there: &'static str,
}

impl fmt::Debug for Remote {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Remote").finish_non_exhaustive()
    }
}

impl Remote {
    /// Asks the machine `far` connects to.
    #[must_use]
    pub fn over(far: Dialer) -> Self {
        Self {
            far,
            there: "locked at the other machine",
        }
    }

    /// Asks what `far` connects to on this computer.
    #[must_use]
    pub fn over_door(far: Dialer) -> Self {
        Self {
            far,
            there: "locked where it is shared from",
        }
    }

    /// A lock at the other end is not one this side can open, so it is not answered as this instance's own.
    fn there(&self, outcome: &mut Outcome, why: &mut Option<String>) {
        if *outcome == Outcome::Locked {
            *outcome = Outcome::Unavailable;
            *why = Some(match why.take() {
                Some(why) => format!("{}: {why}", self.there),
                None => self.there.to_owned(),
            });
        }
    }

    /// The answer to a change, which is asked for once: a link that ended leaves open whether it was done.
    fn changed(&self, answer: Result<Written, Error>) -> Written {
        let mut written = answer.unwrap_or_else(|error| {
            let (outcome, mut why) = unanswered(&error);
            if outcome == Outcome::Unreachable {
                why.push_str("; if the other side had the request already, it may have done it");
            }
            Written::not(outcome, why, None)
        });
        self.there(&mut written.outcome, &mut written.why);
        written
    }
}

/// Whether `address` is a door of this computer: a machine's has a name or a number before its first colon, never these words.
fn is_door(address: &str) -> bool {
    address.is_empty() || address.starts_with("pipe:") || address.starts_with("unix:")
}

impl TryFrom<RemoteSettings> for Remote {
    type Error = ProviderError;

    fn try_from(settings: RemoteSettings) -> Result<Self, ProviderError> {
        let (address, peer) = (settings.address.trim(), settings.peer.trim());
        let peer: Option<PeerId> = match peer {
            "" => None,
            peer => Some(
                peer.parse()
                    .map_err(|_| bad_value("peer: it is not an id (sha256:...)"))?,
            ),
        };
        if is_door(address) {
            let chosen = (!address.is_empty()).then(|| address.to_owned());
            if let Some(chosen) = &chosen {
                door::named(chosen).map_err(|error| bad_value(format!("address: {error}")))?;
            }
            let far = Dialer::at_door(chosen, peer, settings.identity);
            return Ok(Self::over_door(far));
        }
        let peer = peer
            .ok_or_else(|| bad_value("peer: the id of another machine is required (sha256:...)"))?;
        let route = Route::new(address).certificate(settings.certificate);
        route
            .check()
            .map_err(|error| bad_value(error.to_string()))?;
        Ok(Self::over(Dialer::to(route, peer, settings.identity)))
    }
}

/// How long the caller waits, when it said.
fn within(caller: &Caller) -> Option<Duration> {
    caller.deadline_ms.map(Duration::from_millis)
}

/// How an answer that did not come reads.
fn unanswered(error: &Error) -> (Outcome, String) {
    let outcome = match error {
        Error::Unreachable { .. } | Error::TimedOut => Outcome::Unreachable,
        Error::Refused { .. } | Error::NotProven { .. } => Outcome::Refused,
        _ => Outcome::Unavailable,
    };
    (outcome, error.to_string())
}

impl SecretProvider for Remote {
    fn describe(&self) -> Result<ProviderInfo, ProviderError> {
        let mut info = ProviderInfo::new("Another Guácara");
        info.description = Some(
            "What a paired machine, or a program of this computer that shares vaults, lets this one use"
                .to_owned(),
        );
        info.can_list = true;
        info.can_look = true;
        // Whether this side may is the other's to say, at each request.
        info.can_write = true;
        info.relays = true;
        info.can_tell_vaults = true;
        Ok(info)
    }

    fn read(&self, request: Reading, _host: &dyn Host) -> Result<Value, ProviderError> {
        let within = within(&request.caller);
        let mut read = self
            .far
            .ask(|link| link.read(request.clone(), within))
            .unwrap_or_else(|error| {
                let (outcome, why) = unanswered(&error);
                Read::not(outcome, why)
            });
        self.there(&mut read.outcome, &mut read.why);
        read.to_answer()
    }

    fn list(&self, request: Listing, _host: &dyn Host) -> Result<Listed, ProviderError> {
        let within = within(&request.caller);
        let mut listed = self
            .far
            .ask(|link| link.list(request.clone(), within))
            .unwrap_or_else(|error| {
                let (outcome, why) = unanswered(&error);
                Listed::not(outcome, why)
            });
        self.there(&mut listed.outcome, &mut listed.why);
        Ok(listed)
    }

    fn look(&self, request: Looking, _host: &dyn Host) -> Result<Looked, ProviderError> {
        let within = within(&request.caller);
        let mut looked = self
            .far
            .ask(|link| link.look(request.clone(), within))
            .unwrap_or_else(|error| {
                let (outcome, why) = unanswered(&error);
                Looked::not(outcome, why)
            });
        self.there(&mut looked.outcome, &mut looked.why);
        Ok(looked)
    }

    /// The other side's vaults, by the names its items begin with, each with what this machine may do there. A lock there is
    /// told as unavailable, since it is not one this side can open.
    fn vaults(&self, request: Vaulting, _host: &dyn Host) -> Result<Vaulted, ProviderError> {
        let within = within(&request.caller);
        let mut told = self
            .far
            .ask(|link| link.vaults(request.clone(), within))
            .unwrap_or_else(|error| {
                let (outcome, why) = unanswered(&error);
                Vaulted::not(outcome, why)
            });
        for vault in &mut told.vaults {
            if vault.state == LockState::Locked {
                vault.state = LockState::Unavailable;
            }
        }
        Ok(told)
    }

    fn write(&self, request: Writing, _host: &dyn Host) -> Result<Value, ProviderError> {
        let within = within(&request.caller);
        self.changed(self.far.ask_once(|link| link.write(request, within)))
            .to_answer()
    }

    fn remove(&self, request: Removing, _host: &dyn Host) -> Result<Written, ProviderError> {
        let within = within(&request.caller);
        Ok(self.changed(self.far.ask_once(|link| link.remove(request, within))))
    }
}
