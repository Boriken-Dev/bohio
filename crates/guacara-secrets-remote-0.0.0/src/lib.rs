#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

use core::fmt;
use core::time::Duration;
use std::path::PathBuf;

use guacara_api::error::{bad_value, unsupported};
use guacara_api::guatiao::library::ProviderError;
use guacara_api::guatiao::{FromValue, Provider, Schema, ToValue, Value};
use guacara_api::{
    Answer as _, Caller, Held, Holding, Host, Listed, Listing, LockState, Looked, Looking, Outcome,
    ProviderInfo, Read, Reading, Removing, SecretProvider, SettingUse, Vaulted, Vaulting, Watched,
    Watching, Writing, Written,
};
use guacara_link::{Asks, Error, PeerId, WATCHED_AT_ONCE};
#[cfg(not(target_family = "wasm"))]
use guacara_link::{Dialer, Route, door};

/// Who to ask. Unknown keys are refused.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq, Default)]
#[map(default, deny_unknown_fields, crate = ::guacara_api::guatiao)]
pub struct RemoteSettings {
    /// Where it listens: `tcp://HOST:PORT`, `ws://`, `wss://` or `webtransport://` with a host, `serial://` with a port of this
    /// computer, or on this computer `pipe://NAME` or `pipe:///PATH`. Left out, where vaults are shared on this computer: what the
    /// variable `GUACARA_SOCK` names, or else the usual place.
    #[cfg_attr(
        target_family = "wasm",
        schema(description = "Where it listens, as ws://HOST:PORT or wss://HOST/PATH.")
    )]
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
    #[cfg(not(target_family = "wasm"))]
    far: Dialer,
    #[cfg(target_family = "wasm")]
    far: Carried,
    /// Where a lock of theirs is, in words.
    there: &'static str,
}

impl fmt::Debug for Remote {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Remote").finish_non_exhaustive()
    }
}

/// The machine the host is asked to take each message to.
#[cfg(target_family = "wasm")]
struct Carried {
    address: String,
    peer: PeerId,
    certificate: Option<String>,
}

#[cfg(target_family = "wasm")]
impl Remote {
    fn carrier<'a>(&'a self, host: &'a dyn Host) -> guacara_link::Carrier<'a> {
        guacara_link::Carrier {
            host,
            address: &self.far.address,
            peer: self.far.peer,
            certificate: self.far.certificate.as_deref(),
        }
    }

    fn ask<T>(
        &self,
        host: &dyn Host,
        ask: impl Fn(&dyn Asks) -> Result<T, Error>,
    ) -> Result<T, Error> {
        ask(&self.carrier(host))
    }

    fn ask_once<T>(
        &self,
        host: &dyn Host,
        ask: impl FnOnce(&dyn Asks) -> Result<T, Error>,
    ) -> Result<T, Error> {
        ask(&self.carrier(host))
    }
}

#[cfg(not(target_family = "wasm"))]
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

    fn ask<T>(
        &self,
        _host: &dyn Host,
        ask: impl Fn(&dyn Asks) -> Result<T, Error>,
    ) -> Result<T, Error> {
        self.far.ask(|link| ask(link))
    }

    fn ask_once<T>(
        &self,
        _host: &dyn Host,
        ask: impl FnOnce(&dyn Asks) -> Result<T, Error>,
    ) -> Result<T, Error> {
        self.far.ask_once(|link| ask(link))
    }
}

impl Remote {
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
#[cfg(not(target_family = "wasm"))]
fn is_door(address: &str) -> bool {
    address.is_empty() || address.starts_with("pipe:") || address.starts_with("unix:")
}

/// The id a setting holds, or none.
fn read_id(peer: &str) -> Result<Option<PeerId>, ProviderError> {
    match peer {
        "" => Ok(None),
        peer => peer
            .parse()
            .map(Some)
            .map_err(|_| bad_value("peer: it is not an id (sha256:...)")),
    }
}

fn no_id() -> ProviderError {
    bad_value("peer: the id of another machine is required (sha256:...)")
}

/// A browser reaches a machine over a WebSocket and nothing else, and does not say which certificate it found.
#[cfg(target_family = "wasm")]
impl TryFrom<RemoteSettings> for Remote {
    type Error = ProviderError;

    fn try_from(settings: RemoteSettings) -> Result<Self, ProviderError> {
        let address = settings.address.trim();
        if !(address.starts_with("wss://") || address.starts_with("ws://")) {
            return Err(bad_value(
                "address: a browser reaches a machine at ws:// or wss:// only",
            ));
        }
        Ok(Self {
            far: Carried {
                address: address.to_owned(),
                peer: read_id(settings.peer.trim())?.ok_or_else(no_id)?,
                certificate: settings.certificate,
            },
            there: "locked at the other machine",
        })
    }
}

#[cfg(not(target_family = "wasm"))]
impl TryFrom<RemoteSettings> for Remote {
    type Error = ProviderError;

    fn try_from(settings: RemoteSettings) -> Result<Self, ProviderError> {
        let (address, peer) = (settings.address.trim(), settings.peer.trim());
        let peer = read_id(peer)?;
        if is_door(address) {
            let chosen = (!address.is_empty()).then(|| address.to_owned());
            if let Some(chosen) = &chosen {
                door::named(chosen).map_err(|error| bad_value(format!("address: {error}")))?;
            }
            let far = Dialer::at_door(chosen, peer, settings.identity);
            return Ok(Self::over_door(far));
        }
        let peer = peer.ok_or_else(no_id)?;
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
        info.can_hold = true;
        info.can_watch = true;
        info.relays = true;
        info.can_tell_vaults = true;
        Ok(info)
    }

    fn read(&self, request: Reading, host: &dyn Host) -> Result<Value, ProviderError> {
        let within = within(&request.caller);
        let mut read = self
            .ask(host, |link| link.read(request.clone(), within))
            .unwrap_or_else(|error| {
                let (outcome, why) = unanswered(&error);
                Read::not(outcome, why)
            });
        self.there(&mut read.outcome, &mut read.why);
        read.to_answer()
    }

    fn list(&self, request: Listing, host: &dyn Host) -> Result<Listed, ProviderError> {
        let within = within(&request.caller);
        let mut listed = self
            .ask(host, |link| link.list(request.clone(), within))
            .unwrap_or_else(|error| {
                let (outcome, why) = unanswered(&error);
                Listed::not(outcome, why)
            });
        self.there(&mut listed.outcome, &mut listed.why);
        Ok(listed)
    }

    fn look(&self, request: Looking, host: &dyn Host) -> Result<Looked, ProviderError> {
        let within = within(&request.caller);
        let mut looked = self
            .ask(host, |link| link.look(request.clone(), within))
            .unwrap_or_else(|error| {
                let (outcome, why) = unanswered(&error);
                Looked::not(outcome, why)
            });
        self.there(&mut looked.outcome, &mut looked.why);
        Ok(looked)
    }

    /// The other side's vaults, by the names its items begin with, each with what this machine may do there. A lock there is
    /// told as unavailable, since it is not one this side can open.
    fn vaults(&self, request: Vaulting, host: &dyn Host) -> Result<Vaulted, ProviderError> {
        let within = within(&request.caller);
        let mut told = self
            .ask(host, |link| link.vaults(request.clone(), within))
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

    fn write(&self, request: Writing, host: &dyn Host) -> Result<Value, ProviderError> {
        let within = within(&request.caller);
        self.changed(self.ask_once(host, |link| link.write(request, within)))
            .to_answer()
    }

    fn remove(&self, request: Removing, host: &dyn Host) -> Result<Written, ProviderError> {
        let within = within(&request.caller);
        Ok(self.changed(self.ask_once(host, |link| link.remove(request, within))))
    }

    fn hold(&self, request: Holding, host: &dyn Host) -> Result<Value, ProviderError> {
        let within = within(&request.caller);
        let mut held = self
            .ask_once(host, |link| link.hold(request, within))
            .unwrap_or_else(|error| {
                let (outcome, why) = unanswered(&error);
                Held::not(outcome, why)
            });
        if held.outcome == Outcome::Unsupported {
            return Err(unsupported("the items of that vault cannot be held"));
        }
        self.there(&mut held.outcome, &mut held.why);
        held.to_answer()
    }

    fn watch(&self, request: Watching, host: &dyn Host) -> Result<Watched, ProviderError> {
        // The other side answers once its wait is over: what the caller gives the answer is counted from there.
        let wait = Duration::from_millis(request.wait_ms.unwrap_or(0)).min(WATCHED_AT_ONCE);
        let within = within(&request.caller).map(|within| within.saturating_add(wait));
        let mut watched = self
            .ask(host, |link| link.watch(request.clone(), within))
            .unwrap_or_else(|error| {
                let (outcome, why) = unanswered(&error);
                Watched::not(outcome, why)
            });
        if watched.outcome == Outcome::Unsupported {
            return Err(unsupported("that vault cannot be watched"));
        }
        self.there(&mut watched.outcome, &mut watched.why);
        Ok(watched)
    }
}
