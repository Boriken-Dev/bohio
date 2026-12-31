//! The controller's systems, and the one that power and media are for.

use std::sync::Arc;

use bohio_api::ask::Nobody;
use bohio_api::guatiao::Status;
use bohio_api::guatiao::library::ProviderError;
use bohio_api::{Asker, unavailable};
use tokio::runtime::{Builder, Runtime};

use crate::Settings;
use crate::bmc::{Bmc, Failure};
use crate::model::{Root, System, clean};
use crate::trust::Gate;

/// The most systems of one controller that are read.
pub(crate) const MOST_SYSTEMS: usize = 128;

/// Where the service root is (DSP0266); some controllers redirect or lose it without the last `/`.
const ROOT: &str = "/redfish/v1/";
/// Where the systems are when the root does not link to them.
const SYSTEMS: &str = "/redfish/v1/Systems";

/// A runtime for the requests of one call or one search, on the thread that makes them.
pub(crate) fn runtime() -> Result<Runtime, String> {
    Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|why| why.to_string())
}

/// Reads the service root, without an account: a wrong address and a wrong password are different things.
pub(crate) async fn root(bmc: &mut Bmc) -> Result<Root, Failure> {
    let root: Root = bmc.get(ROOT).await.map_err(|why| match why {
        Failure::Account | Failure::Role => Failure::NotRedfish(
            "it wants an account for the service root, which a Redfish service gives without one"
                .to_owned(),
        ),
        Failure::Status(code, _) => {
            Failure::NotRedfish(format!("it answers HTTP {code} at {ROOT}"))
        }
        Failure::Unreadable(why) => Failure::NotRedfish(why),
        other => other,
    })?;
    if root.version.words().is_none() && root.systems.path().is_none() {
        return Err(Failure::NotRedfish(
            "its service root names no version and no systems".to_owned(),
        ));
    }
    Ok(root)
}

/// The links of the systems, and whether there are more than are read.
pub(crate) async fn links(bmc: &mut Bmc, root: &Root) -> Result<(Vec<String>, bool), Failure> {
    let collection = root.systems.path().unwrap_or(SYSTEMS);
    bmc.members(collection, MOST_SYSTEMS).await
}

/// The last part of a link, which is what a resource is called in it.
pub(crate) fn name_of(link: &str) -> &str {
    let link = link.trim_end_matches('/');
    link.rsplit('/').next().unwrap_or(link)
}

/// The system's power state for a person. One that is not said is unknown, never off.
pub(crate) fn power_words(system: &System) -> String {
    match system.power.words().as_deref() {
        None => "unknown".to_owned(),
        Some("PoweringOn") => "powering on".to_owned(),
        Some("PoweringOff") => "powering off".to_owned(),
        Some(other) => other.to_ascii_lowercase(),
    }
}

/// Why one system could not be had.
pub(crate) enum Missing {
    Failed(Failure),
    /// It has none that is named so, or several and none is named.
    Which(Status, String),
}

impl From<Failure> for Missing {
    fn from(why: Failure) -> Self {
        Self::Failed(why)
    }
}

impl Missing {
    pub(crate) fn error(&self, machine: &str) -> ProviderError {
        match self {
            Self::Failed(why) => why.error(machine),
            Self::Which(status, words) => {
                ProviderError::new(*status, &format!("{machine}: {words}"))
            }
        }
    }
}

/// A signed connection and the one system it is about.
pub(crate) struct Reached {
    pub(crate) bmc: Bmc,
    /// The system's link.
    pub(crate) link: String,
    pub(crate) system: System,
}

/// Finds the system the settings name, or the only one. Nobody is there to ask: what is needed is in the settings.
pub(crate) async fn reach(settings: &Arc<Settings>) -> Result<Reached, Missing> {
    let mut gate = Gate::new(Arc::clone(settings), Asker::into_object(Nobody));
    let trust = gate.certificate(&|| true).await?;
    let mut bmc = Bmc::new(settings, trust)?;
    let root = root(&mut bmc).await?;
    bmc.sign(gate.login(&|| true)?);
    let (links, _) = links(&mut bmc, &root).await?;
    let named = |links: &[String]| {
        let names: Vec<_> = links
            .iter()
            .take(8)
            .filter_map(|link| clean(name_of(link), 64))
            .collect();
        names.join(", ")
    };
    let link = match (&settings.system, links.as_slice()) {
        (_, []) => {
            let words = "it manages no system".to_owned();
            return Err(Missing::Which(Status::GUATIAO_ERR_NOT_FOUND, words));
        }
        (None, [only]) => only.clone(),
        (None, _) => {
            let words = format!(
                "it manages several systems: set `system` to one of {}",
                named(&links)
            );
            return Err(Missing::Which(Status::GUATIAO_ERR_BAD_VALUE, words));
        }
        (Some(wanted), _) => match links
            .iter()
            .find(|link| *link == wanted || name_of(link) == wanted)
        {
            Some(link) => link.clone(),
            // A controller need not call a system in its link by its `Id`.
            None => {
                let mut found = None;
                for link in &links {
                    match bmc.get::<System>(link).await {
                        Ok(system) if system.id.0.as_ref() == Some(wanted) => {
                            found = Some(link.clone());
                            break;
                        }
                        // A refused password is not sent again, and one that does not answer is not waited for again.
                        Err(why @ (Failure::Account | Failure::Late | Failure::Unreachable(_))) => {
                            return Err(why.into());
                        }
                        // One system that fails must not hide the others.
                        Ok(_) | Err(_) => {}
                    }
                }
                found.ok_or_else(|| {
                    let words = format!(
                        "it has no system `{}`; it has {}",
                        wanted.escape_debug(),
                        named(&links)
                    );
                    Missing::Which(Status::GUATIAO_ERR_NOT_FOUND, words)
                })?
            }
        },
    };
    let system = bmc.get(&link).await?;
    Ok(Reached { bmc, link, system })
}

/// Runs what a source is called for on a runtime and a thread of its own: whoever calls may be inside a runtime already.
pub(crate) fn run<T: Send>(
    settings: &Arc<Settings>,
    work: impl AsyncFnOnce() -> Result<T, Missing> + Send,
) -> Result<T, ProviderError> {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("redfish".to_owned())
            .spawn_scoped(scope, || {
                runtime()
                    .map_err(|why| unavailable(&why))?
                    .block_on(work())
                    .map_err(|why| why.error(&settings.machine()))
            })
            .map_err(|why| unavailable(&why.to_string()))?
            .join()
            .map_err(|_| unavailable("the request broke off"))?
    })
}
