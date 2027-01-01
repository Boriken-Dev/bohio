//! Turning a virtual machine or a container on and off. Each action is a task on its node, which is waited for.

use std::time::{Duration, Instant};

use bohio_api::ask::Nobody;
use bohio_api::guatiao::library::ProviderError;
use bohio_api::guatiao::{FromValue, Provider, Schema, ToValue};
use bohio_api::model::{PowerState, SourceInfo};
use bohio_api::vocab::power as word;
use bohio_api::{Asker, Interval, PowerSource, unavailable};

use crate::api::{Api, Failure, GuestStatus, Kind, Right, TaskStatus, printable, sign_in};
use crate::{Cluster, Reach, checked_machine, not_configured, refuse, run};

/// The first wait between two looks at a task, which then doubles up to [`SLOWEST`].
const SOONEST: Duration = Duration::from_millis(50);
const SLOWEST: Duration = Duration::from_secs(1);

/// `[source.<name>]` of the power of one machine or container. `host`, `node` and `vmid` are needed, and since this
/// source asks nobody, so are who signs in and, for a certificate that no authority vouches for, `fingerprint`, `ca_file`
/// or `tls`.
#[derive(ToValue, FromValue, Schema, Debug, Clone)]
#[map(crate = ::bohio_api::guatiao)]
pub struct PowerConfig {
    /// The cluster.
    #[map(flatten)]
    #[schema(title = "Cluster")]
    pub cluster: Cluster,
    /// The node the machine is on.
    #[schema(title = "Node", destination)]
    pub node: String,
    /// The machine's or container's number.
    #[schema(title = "Number", destination)]
    pub vmid: u32,
    /// How long the node's task is waited for. Not zero. Default `2m`.
    #[map(default = Interval::from_secs(120))]
    #[schema(title = "Time for a task", advanced)]
    pub task_timeout: Interval,
}

impl PowerConfig {
    /// The settings of the power of machine `vmid` on `node` of `cluster`.
    #[must_use]
    pub fn new(cluster: Cluster, node: &str, vmid: u32) -> Self {
        Self {
            cluster,
            node: node.to_owned(),
            vmid,
            task_timeout: Interval::from_secs(120),
        }
    }
}

struct Settings {
    reach: Reach,
    node: String,
    vmid: u32,
    task_timeout: Duration,
}

/// The power of a virtual machine or a container.
#[derive(Default, Provider)]
#[provider(
    PowerSource,
    id = "proxmox-power",
    name = "Proxmox VE power",
    crate = ::bohio_api::guatiao,
    config = PowerConfig
)]
pub struct Power {
    config: Option<Settings>,
}

impl TryFrom<PowerConfig> for Power {
    type Error = ProviderError;

    fn try_from(config: PowerConfig) -> Result<Self, Self::Error> {
        checked_machine(&config.node, config.vmid)?;
        if config.task_timeout.get().is_zero() {
            return Err(refuse("task_timeout is a time above zero, such as 2m"));
        }
        Ok(Self {
            config: Some(Settings {
                reach: config.cluster.checked()?,
                node: config.node,
                vmid: config.vmid,
                task_timeout: config.task_timeout.get(),
            }),
        })
    }
}

/// What the source takes: a container has no reset button.
fn about(kind: Kind) -> SourceInfo {
    let mut offers = vec![
        word::STATUS,
        word::ON,
        word::OFF,
        word::SOFT_OFF,
        word::CYCLE,
    ];
    let mut lacks = vec![word::NMI];
    match kind {
        Kind::Qemu => offers.push(word::RESET),
        Kind::Lxc => lacks.push(word::RESET),
    }
    SourceInfo::new("proxmox-power", &offers, &lacks)
}

/// The last part of the task's path, and the state the action is meant to leave.
fn verb(action: &str) -> Result<(&'static str, &'static str), ProviderError> {
    match action {
        word::ON => Ok(("start", "on")),
        word::OFF => Ok(("stop", "off")),
        word::SOFT_OFF => Ok(("shutdown", "off")),
        // Proxmox's reboot shuts down and starts again.
        word::CYCLE => Ok(("reboot", "on")),
        word::RESET => Ok(("reset", "on")),
        word::NMI => Err(ProviderError::unsupported("Proxmox's API sends no NMI")),
        other => Err(refuse(&format!(
            "there is no power action {}",
            printable(other, 32)
        ))),
    }
}

/// A task's name, which goes into a path.
fn is_task(name: &str) -> bool {
    name.len() <= 512
        && name.starts_with("UPID:")
        && name.bytes().all(|b| b.is_ascii_graphic() && b != b'/')
}

impl Settings {
    fn machine(&self) -> String {
        format!(
            "machine {} on {} at {}",
            self.vmid,
            self.node,
            self.reach.machine()
        )
    }

    async fn open(&self) -> Result<(Api, Kind), Failure> {
        let access = sign_in(&self.reach, Asker::into_object(Nobody)).await?;
        let api = Api::new(&access)?;
        let (kind, _) = api.find(&self.node, self.vmid).await?;
        Ok((api, kind))
    }

    async fn state(&self, api: &Api, kind: Kind) -> Result<&'static str, Failure> {
        let number = self.vmid.to_string();
        let status: GuestStatus = api
            .get(
                &[
                    "nodes",
                    &self.node,
                    kind.path(),
                    &number,
                    "status",
                    "current",
                ],
                Right::Audit,
            )
            .await?;
        Ok(match status.status.as_deref() {
            Some("running") => "on",
            Some("stopped") => "off",
            _ => "unknown",
        })
    }

    /// Waits for `task` and answers whether it ended in time; one that failed is an error in the node's words.
    async fn finished(&self, api: &Api, task: &str, action: &str) -> Result<bool, ProviderError> {
        let started = Instant::now();
        let mut pause = SOONEST;
        loop {
            let status: TaskStatus = api
                .get(
                    &["nodes", &self.node, "tasks", task, "status"],
                    Right::Audit,
                )
                .await?;
            if status.status.as_deref() == Some("stopped") {
                let exit = status.exitstatus.unwrap_or_default();
                if exit == "OK" || exit.starts_with("WARNINGS") {
                    return Ok(true);
                }
                return Err(ProviderError::refused(&format!(
                    "{}: {action} failed: {}",
                    self.machine(),
                    printable(&exit, 300)
                )));
            }
            if started.elapsed() >= self.task_timeout {
                return Ok(false);
            }
            tokio::time::sleep(pause.min(self.task_timeout)).await;
            pause = (pause * 2).min(SLOWEST);
        }
    }

    async fn act(&self, action: &str) -> Result<PowerState, ProviderError> {
        let (verb, wanted) = verb(action)?;
        let (api, kind) = self.open().await?;
        if about(kind).lacks(action) {
            return Err(ProviderError::unsupported(
                "a container has no reset: cycle restarts it",
            ));
        }
        // Proxmox fails a start of what runs and a stop of what does not, where nothing is left to do.
        let already = matches!(action, word::ON | word::OFF | word::SOFT_OFF)
            && self.state(&api, kind).await? == wanted;
        if already {
            return Ok(PowerState {
                state: wanted.to_owned(),
                done: true,
            });
        }
        let number = self.vmid.to_string();
        let task: String = api
            .post(
                &["nodes", &self.node, kind.path(), &number, "status", verb],
                "",
                Right::Power,
            )
            .await?;
        if !is_task(&task) {
            return Err(unavailable(&format!(
                "{}: the node named no task",
                self.machine()
            )));
        }
        let finished = self.finished(&api, &task, action).await?;
        let state = self.state(&api, kind).await?;
        Ok(PowerState {
            state: state.to_owned(),
            done: finished && state == wanted,
        })
    }
}

impl PowerSource for Power {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        let Some(settings) = &self.config else {
            return Ok(about(Kind::Qemu).unavailable("no machine is configured"));
        };
        let kind = run(|| async move { Ok(settings.open().await?.1) });
        Ok(match kind {
            Ok(kind) => about(kind),
            Err(why) => about(Kind::Qemu).unavailable(why.message()),
        })
    }

    fn state(&self) -> Result<PowerState, ProviderError> {
        let settings = self.config.as_ref().ok_or_else(not_configured)?;
        run(|| async move {
            let (api, kind) = settings.open().await?;
            Ok(PowerState {
                state: settings.state(&api, kind).await?.to_owned(),
                done: true,
            })
        })
    }

    fn act(&self, action: &str) -> Result<PowerState, ProviderError> {
        // A word that is no action is refused without a connection.
        verb(action)?;
        let settings = self.config.as_ref().ok_or_else(not_configured)?;
        run(|| settings.act(action))
    }
}
