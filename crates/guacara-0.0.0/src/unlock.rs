//! Opening a locked instance for a call: through the secret of another instance, through the host's asker, or by
//! letting the system show its own window.

use core::time::Duration;

use guacara_api::guatiao::{Alloc, FromValue, Schema, Secret, Value};
use guacara_api::question::{MAX_TEXT, plain};
use guacara_api::{Answer, Caller, Lock, LockState, Outcome, SecretProvider, Stating, Unlocking};
use web_time::Instant;

use crate::ask::{Ask, Asked};
use crate::error::Error;
use crate::guacara::{Guacara, Refused};
use crate::resolve::field_of;

/// How often an instance is asked whether the person has answered the system's window.
const LOOKS_EVERY: Duration = Duration::from_millis(500);

/// How long a window the system shows is waited for, and who is told that it is.
pub(crate) struct Window {
    pub(crate) most: Duration,
    pub(crate) told: Box<dyn Fn(&str) + Send + Sync>,
}

/// How an attempt to open an instance ended.
pub(crate) enum Opened {
    /// It is open: the call is made again.
    Yes,
    /// It stays shut, and this is what the call answers.
    No {
        outcome: Outcome,
        why: Option<String>,
        needs_person: bool,
    },
}

fn stays(outcome: Outcome, why: impl Into<Option<String>>, needs_person: bool) -> Opened {
    Opened::No {
        outcome,
        why: why.into(),
        needs_person,
    }
}

impl Guacara {
    pub(crate) fn open(
        &self,
        instance: &str,
        provider: &dyn SecretProvider,
        caller: &Caller,
        stack: &mut Vec<String>,
    ) -> Result<Opened, Error> {
        let lock = provider
            .state(Stating::new(caller.clone()), &self.lent(instance, caller))
            .map_err(|error| Error::fault(instance, &error))?;
        if lock.state.is_unlocked() {
            return Ok(Opened::Yes);
        }
        if lock.state != LockState::Locked {
            return Ok(stays(Outcome::Unavailable, lock.why, false));
        }
        if !self.unlocks {
            return Ok(stays(Outcome::Locked, lock.why, true));
        }
        let settings = &self.instances[instance].settings;
        if let Some(reference) = &settings.unlock_with {
            stack.push(instance.to_owned());
            let read = self.resolve_in(reference, caller, stack);
            stack.pop();
            let read = read?;
            if !read.outcome.is_done() {
                return Ok(stays(
                    Outcome::Locked,
                    format!(
                        "the secret that unlocks it, from instance {:?}, was not given ({:?})",
                        reference.instance(),
                        read.outcome
                    ),
                    read.needs_person,
                ));
            }
            let secret = field_of(&read, reference)?.value.clone();
            return self.unlock_with_secret(instance, provider, caller, secret);
        }
        if lock.takes_secret {
            let Some(asker) = self.asker.as_ref().filter(|_| caller.attended) else {
                return Ok(stays(Outcome::Locked, lock.why, true));
            };
            let ask = Ask {
                title: format!("Unlock {instance}"),
                wants: <Secret<String> as Schema>::schema_in(Alloc::wiping())
                    .unwrap_or_else(|_| Value::null()),
                instance: instance.to_owned(),
                item: None,
                why: {
                    let said = |text: &Option<String>| text.as_deref().map(|t| plain(t, MAX_TEXT));
                    match (said(&caller.on_behalf), said(&lock.why)) {
                        (Some(who), Some(why)) => Some(format!("{why}; asked by {who}")),
                        (Some(who), None) => Some(format!("asked by {who}")),
                        (None, why) => why,
                    }
                },
            };
            let given = match asker.ask(ask) {
                Asked::Answered(value) => value,
                Asked::Declined => {
                    return Ok(stays(
                        Outcome::Locked,
                        "the person declined".to_owned(),
                        true,
                    ));
                }
                Asked::Cancelled => {
                    return Ok(stays(
                        Outcome::Locked,
                        "the person cancelled".to_owned(),
                        true,
                    ));
                }
                Asked::TimedOut => {
                    return Ok(stays(
                        Outcome::Locked,
                        "the person did not answer in time".to_owned(),
                        true,
                    ));
                }
                Asked::Busy => {
                    return Ok(stays(
                        Outcome::Locked,
                        "another question for the same machine waits for its answer".to_owned(),
                        true,
                    ));
                }
                _ => return Ok(stays(Outcome::Locked, lock.why, true)),
            };
            let mut unlocking = Unlocking::default();
            unlocking.caller = caller.clone();
            match <String as FromValue>::from_value(&given) {
                Ok(text) => unlocking.secret = Some(Secret::new(text)),
                Err(_) => unlocking.input = given.clone_in(Alloc::wiping()).ok(),
            }
            return self.unlock_with_answer(instance, provider, unlocking);
        }
        // The system asks the person itself (its own window): call once with nothing and let it answer.
        if !caller.attended {
            return Ok(stays(Outcome::Locked, lock.why, true));
        }
        let mut unlocking = Unlocking::default();
        unlocking.caller = caller.clone();
        let answer = provider
            .unlock(unlocking, &self.lent(instance, caller))
            .map_err(|error| Error::fault(instance, &error))?;
        let unlocked = guacara_api::Unlocked::from_answer(&answer)
            .map_err(|error| Error::fault(instance, &error))?;
        let is_open = unlocked.outcome.is_done()
            || (unlocked.outcome == Outcome::Waiting
                && self.window_opened(instance, provider, caller)?.is_some());
        Ok(if is_open {
            Opened::Yes
        } else {
            stays(unlocked.outcome, unlocked.why, unlocked.needs_person)
        })
    }

    /// Waits for the person to answer the window the system shows for `instance`, where the host asked for that. Its state
    /// is looked at and `unlock` never called again, which may show a second window. A window that was closed is not told
    /// by the state: the wait then goes on to its end.
    pub(crate) fn window_opened(
        &self,
        instance: &str,
        provider: &dyn SecretProvider,
        caller: &Caller,
    ) -> Result<Option<Lock>, Error> {
        let Some(window) = self.window.as_ref().filter(|_| caller.attended) else {
            return Ok(None);
        };
        (window.told)(instance);
        let began = Instant::now();
        loop {
            let lock = provider
                .state(Stating::new(caller.clone()), &self.lent(instance, caller))
                .map_err(|error| Error::fault(instance, &error))?;
            let left = window.most.saturating_sub(began.elapsed());
            if lock.state != LockState::Locked || left.is_zero() {
                return Ok(Some(lock).filter(|lock| lock.state.is_unlocked()));
            }
            std::thread::sleep(left.min(LOOKS_EVERY));
        }
    }

    /// Opens it with the secret its `unlock_with` gave. One that was refused, or met a second step, is not sent again until it is
    /// another or somebody unlocks the instance: a server may count each try, or mail a code for it.
    fn unlock_with_secret(
        &self,
        instance: &str,
        provider: &dyn SecretProvider,
        caller: &Caller,
        secret: Secret<String>,
    ) -> Result<Opened, Error> {
        let slot = &self.instances[instance];
        if let Some(last) = slot.refused().as_ref()
            && last.secret.expose() == secret.expose()
        {
            return Ok(stays(
                last.outcome.clone(),
                last.why.clone(),
                last.needs_person,
            ));
        }
        let mut unlocking = Unlocking::default();
        unlocking.secret = Some(secret.clone());
        unlocking.caller = caller.clone();
        let opened = self.unlock_with_answer(instance, provider, unlocking)?;
        *slot.refused() = match &opened {
            Opened::No {
                outcome: outcome @ (Outcome::Refused | Outcome::NeedsInput),
                why,
                needs_person,
            } => Some(Refused {
                secret,
                outcome: outcome.clone(),
                why: why.clone(),
                needs_person: *needs_person,
            }),
            _ => None,
        };
        Ok(opened)
    }

    fn unlock_with_answer(
        &self,
        instance: &str,
        provider: &dyn SecretProvider,
        unlocking: Unlocking,
    ) -> Result<Opened, Error> {
        let caller = unlocking.caller.clone();
        let answer = provider
            .unlock(unlocking, &self.lent(instance, &caller))
            .map_err(|error| Error::fault(instance, &error))?;
        let unlocked = guacara_api::Unlocked::from_answer(&answer)
            .map_err(|error| Error::fault(instance, &error))?;
        Ok(if unlocked.outcome.is_done() {
            Opened::Yes
        } else {
            stays(unlocked.outcome, unlocked.why, unlocked.needs_person)
        })
    }
}
