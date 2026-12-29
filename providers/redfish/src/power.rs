//! The power of one system, by `ComputerSystem.Reset`: what the system lists as allowed is offered, and nothing else.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bohio_api::guatiao::Status;
use bohio_api::guatiao::library::ProviderError;
use bohio_api::model::{PowerState, SourceInfo};
use bohio_api::vocab::{power, power_state};

use crate::Settings;
use crate::bmc::{Bmc, Failure};
use crate::model::{ActionInfo, Reset, ResetAction, System, clean};
use crate::system::{self, Missing, Reached};

/// How long an action is waited for to show in the system's state.
const SETTLE: Duration = Duration::from_secs(10);
/// How often it is looked at meanwhile.
const LOOK: Duration = Duration::from_millis(500);

/// The `ResetType`s that do what `action` asks, the closest first.
fn types(action: &str) -> &'static [&'static str] {
    match action {
        power::ON => &["On", "ForceOn"],
        power::OFF => &["ForceOff"],
        power::SOFT_OFF => &["GracefulShutdown"],
        power::RESET => &["ForceRestart", "GracefulRestart"],
        power::CYCLE => &["PowerCycle"],
        power::NMI => &["Nmi"],
        _ => &[],
    }
}

/// How a system can be reset.
struct Allowed {
    target: String,
    /// The `ResetType`s it takes; `None` when it lists none anywhere, and then the controller is the judge.
    types: Option<Vec<String>>,
}

impl Allowed {
    fn take(&self, action: &str) -> Option<&'static str> {
        types(action).iter().copied().find(|wanted| {
            self.types
                .as_ref()
                .is_none_or(|types| types.iter().any(|each| each == wanted))
        })
    }
}

/// What the system allows, from the action itself or from the resource that describes it. `None`: it cannot be reset.
async fn allowed(bmc: &mut Bmc, system: &System) -> Result<Option<Allowed>, Failure> {
    let Some(reset) = system
        .actions
        .0
        .as_ref()
        .and_then(|actions| actions.reset.0.as_ref())
    else {
        return Ok(None);
    };
    let ResetAction {
        target,
        allowed,
        info,
    } = reset;
    let Some(target) = target.link().map(str::to_owned) else {
        return Ok(None);
    };
    let words = |list: &crate::model::Lax<Vec<crate::model::Lax<String>>>| {
        list.0.as_ref().map(|_| {
            list.items()
                .filter_map(|word| clean(word, 64))
                .collect::<Vec<_>>()
        })
    };
    let types = match (words(allowed), info.link()) {
        (Some(types), _) => Some(types),
        (None, Some(info)) => {
            let info: ActionInfo = bmc.get(info).await?;
            info.parameters
                .items()
                .find(|each| each.name.0.as_deref() == Some("ResetType"))
                .and_then(|each| words(&each.allowed))
        }
        (None, None) => None,
    };
    Ok(Some(Allowed { target, types }))
}

fn state_of(system: &System) -> &'static str {
    match system.power.0.as_deref() {
        Some("On") => power_state::ON,
        Some("Off") => power_state::OFF,
        _ => power_state::UNKNOWN,
    }
}

pub(crate) fn describe(settings: &Arc<Settings>) -> SourceInfo {
    let read = system::run(settings, async || {
        let mut reached = system::reach(settings).await?;
        Ok(allowed(&mut reached.bmc, &reached.system).await?)
    });
    match read {
        Ok(allowed) => {
            let takes = |action: &&str| {
                allowed
                    .as_ref()
                    .is_some_and(|allowed| allowed.take(action).is_some())
            };
            let mut offers = vec![power::STATUS];
            offers.extend(power::ACTIONS.into_iter().filter(takes));
            let lacks: Vec<_> = power::ACTIONS
                .into_iter()
                .filter(|action| !takes(action))
                .collect();
            SourceInfo::new("redfish", &offers, &lacks)
        }
        Err(why) => SourceInfo::new("redfish", &[power::STATUS], &[]).unavailable(why.message()),
    }
}

pub(crate) fn state(settings: &Arc<Settings>) -> Result<PowerState, ProviderError> {
    system::run(settings, async || {
        let reached = system::reach(settings).await?;
        let state = state_of(&reached.system);
        Ok(PowerState {
            state: state.to_owned(),
            done: state != power_state::UNKNOWN,
        })
    })
}

pub(crate) fn act(settings: &Arc<Settings>, action: &str) -> Result<PowerState, ProviderError> {
    if !power::ACTIONS.contains(&action) {
        return Err(ProviderError::new(
            Status::GUATIAO_ERR_BAD_VALUE,
            &format!("there is no power action `{}`", action.escape_debug()),
        ));
    }
    system::run(settings, async || {
        let Reached {
            mut bmc,
            link,
            system,
        } = system::reach(settings).await?;
        let unsupported = |words: String| Missing::Which(Status::GUATIAO_ERR_UNSUPPORTED, words);
        let allowed = allowed(&mut bmc, &system)
            .await?
            .ok_or_else(|| unsupported("the system cannot be reset".to_owned()))?;
        let reset_type = allowed.take(action).ok_or_else(|| {
            let listed = allowed.types.iter().flatten().cloned().collect::<Vec<_>>();
            unsupported(format!(
                "the system does not allow {action} (ResetType {}): it allows {}",
                types(action).join(" or "),
                if listed.is_empty() {
                    "none".to_owned()
                } else {
                    listed.join(", ")
                }
            ))
        })?;
        let wanted = match action {
            power::OFF | power::SOFT_OFF => power_state::OFF,
            _ => power_state::ON,
        };
        // A controller refuses to switch on what is on; asked for what already is, nothing is done.
        if matches!(action, power::ON | power::OFF | power::SOFT_OFF) && state_of(&system) == wanted
        {
            return Ok(PowerState {
                state: wanted.to_owned(),
                done: true,
            });
        }
        let reset = Reset {
            reset_type: reset_type.to_owned(),
        };
        bmc.post(&allowed.target, &reset).await?;
        let until = Instant::now() + SETTLE.min(settings.limit);
        loop {
            // The action was taken: a controller that cannot be read now leaves the state unknown, not the action failed.
            let state = bmc
                .get::<System>(&link)
                .await
                .map_or(power_state::UNKNOWN, |system| state_of(&system));
            if state == wanted || Instant::now() >= until {
                return Ok(PowerState {
                    state: state.to_owned(),
                    done: state == wanted,
                });
            }
            tokio::time::sleep(LOOK).await;
        }
    })
}
