//! The machines and containers of a cluster, a row for each.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use bohio_api::discovery::{Finder, finds};
use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::guatiao::{FromValue, Provider, Schema, ToValue};
use bohio_api::model::{Ending, Notice, SourceInfo};
use bohio_api::vocab::{discovery as word, ending, severity};
use bohio_api::{Asker, DiscoverySource, Found, Interval, Search, SearchWanted, unavailable};
use futures_util::StreamExt;
use futures_util::stream::FuturesUnordered;

use crate::api::{Api, Failure, GuestEntry, Kind, NodeEntry, has_serial, printable, sign_in};
use crate::{Cluster, Reach, not_configured, refuse, runtime};

/// The most nodes of one cluster that are looked at.
const NODES: usize = 64;

/// How often a waiting search looks whether anybody still wants to know.
const LOOK: Duration = Duration::from_millis(100);

/// The most tags of one machine that are told.
const TAGS: usize = 64;

/// `[source.<name>]` of a Proxmox cluster to be searched. Every key but `host` is optional.
#[derive(ToValue, FromValue, Schema, Debug, Clone)]
#[map(crate = ::bohio_api::guatiao)]
pub struct DiscoveryConfig {
    /// The cluster.
    #[map(flatten)]
    #[schema(title = "Cluster")]
    pub cluster: Cluster,
    /// How long a search that watches waits between two looks. Not zero. Default `10s`.
    #[map(default = Interval::from_secs(10))]
    #[schema(title = "Look again every", advanced)]
    pub watch_every: Interval,
}

impl DiscoveryConfig {
    /// The settings of a search of `cluster`.
    #[must_use]
    pub fn new(cluster: Cluster) -> Self {
        Self {
            cluster,
            watch_every: Interval::from_secs(10),
        }
    }
}

/// Finds the virtual machines and containers of a cluster.
#[derive(Default, Provider)]
#[provider(
    DiscoverySource,
    id = "proxmox",
    name = "Proxmox VE",
    crate = ::bohio_api::guatiao,
    config = DiscoveryConfig
)]
pub struct Discovery {
    config: Option<(Reach, Duration)>,
}

impl TryFrom<DiscoveryConfig> for Discovery {
    type Error = ProviderError;

    fn try_from(config: DiscoveryConfig) -> Result<Self, Self::Error> {
        if config.watch_every.get().is_zero() {
            return Err(refuse("watch_every is a time above zero, such as 10s"));
        }
        Ok(Self {
            config: Some((config.cluster.checked()?, config.watch_every.get())),
        })
    }
}

impl DiscoverySource for Discovery {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        Ok(SourceInfo::new("proxmox", &[word::WATCH, word::ASKS], &[]))
    }

    fn search(
        &self,
        wanted: SearchWanted,
        asker: Object<dyn Asker>,
    ) -> Result<Object<dyn Search>, ProviderError> {
        let (reach, every) = self.config.clone().ok_or_else(not_configured)?;
        let runtime = runtime()?;
        let (finder, search) = finds();
        std::thread::Builder::new()
            .name("proxmox-discovery".to_owned())
            .spawn(move || runtime.block_on(search_for(&reach, every, &wanted, asker, &finder)))
            .map_err(|why| unavailable(&why.to_string()))?;
        Ok(search)
    }
}

/// Searches until it is done, until its time is up, or until nobody wants to know.
async fn search_for(
    reach: &Reach,
    every: Duration,
    wanted: &SearchWanted,
    asker: Object<dyn Asker>,
    finder: &Finder,
) {
    let looking = look_again(reach, every, wanted.watch, asker, finder);
    let limited = async {
        match wanted.for_ms {
            Some(millis) => tokio::time::timeout(Duration::from_millis(millis), looking)
                .await
                .unwrap_or(Ok(())),
            None => looking.await,
        }
    };
    let let_go = async {
        while finder.wanted_after(Duration::ZERO) {
            tokio::time::sleep(LOOK).await;
        }
    };
    tokio::select! {
        outcome = limited => match outcome {
            Ok(()) => finder.finish(),
            Err(why) => finder.end(Ending {
                why: match why {
                    Failure::Gone(_) => ending::LOST,
                    Failure::Login(_) | Failure::Refused(_) => ending::REFUSED,
                }
                .to_owned(),
                text: Some(why.words().to_owned()),
            }),
        },
        () = let_go => {}
    }
}

async fn look_again(
    reach: &Reach,
    every: Duration,
    watch: bool,
    asker: Object<dyn Asker>,
    finder: &Finder,
) -> Result<(), Failure> {
    let access = sign_in(reach, asker).await?;
    let api = Api::new(&access)?;
    let mut told = Told::default();
    let mut looked = false;
    loop {
        let look = Instant::now();
        match api.nodes().await {
            Ok(nodes) => told.look(&api, &reach.machine(), nodes, finder).await?,
            // A cluster that stops answering a watch is waited for; its machines are not left as they were.
            Err(Failure::Gone(why)) if looked => told.lose(&why, finder),
            Err(why) => return Err(why),
        }
        looked = true;
        if !watch {
            return Ok(());
        }
        finder.complete();
        while look.elapsed() < every {
            tokio::time::sleep(LOOK.min(every)).await;
        }
    }
}

/// What was told so far, so that only changes are told again.
#[derive(Default)]
struct Told {
    /// The rows of the machines, by id, each with its node.
    machines: BTreeMap<String, (String, Found)>,
    /// The nodes that have a row of their own, since they did not answer.
    silent: BTreeSet<String>,
    /// What a person was told of already, and is not told again while it lasts.
    lost: bool,
    blind: bool,
}

impl Told {
    async fn look(
        &mut self,
        api: &Api,
        machine: &str,
        nodes: Vec<NodeEntry>,
        finder: &Finder,
    ) -> Result<(), Failure> {
        let mut asked: FuturesUnordered<_> = nodes
            .into_iter()
            .take(NODES)
            .filter_map(|entry| {
                let offline = entry.status.as_deref() == Some("offline");
                let node = entry.node?;
                Some(async move {
                    let said = if offline {
                        Err(Failure::Gone("it is offline".to_owned()))
                    } else {
                        rows(api, machine, &node).await
                    };
                    (node, said, offline)
                })
            })
            .collect();
        let mut listed = BTreeSet::new();
        let mut seen = BTreeSet::new();
        let mut all_answered = true;
        while let Some((node, said, offline)) = asked.next().await {
            listed.insert(node.clone());
            match said {
                Ok(rows) => {
                    if self.silent.remove(&node) {
                        finder.gone(&node_id(&node));
                    }
                    for row in rows {
                        seen.insert(row.id.clone());
                        self.tell(&node, row, finder);
                    }
                }
                Err(why @ Failure::Login(_)) => return Err(why),
                Err(why) => {
                    all_answered = false;
                    let state = if offline { "offline" } else { "unknown" };
                    self.quiet(&node, state, why.words(), finder);
                }
            }
        }
        // A silent node's machines stay as they are told, until it answers or leaves the cluster.
        let left: Vec<String> = self
            .machines
            .iter()
            .filter(|(id, (node, _))| {
                !seen.contains(*id) && (!self.silent.contains(node) || !listed.contains(node))
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in left {
            self.machines.remove(&id);
            finder.gone(&id);
        }
        self.silent.retain(|node| {
            let stays = listed.contains(node);
            if !stays {
                finder.gone(&node_id(node));
            }
            stays
        });
        let blind = all_answered && self.machines.is_empty();
        if blind && !self.blind {
            finder.notice(warning(
                "nothing_seen",
                "No machine or container is visible. The account or token may lack the right VM.Audit",
            ));
        }
        self.blind = blind;
        self.lost = false;
        Ok(())
    }

    fn tell(&mut self, node: &str, row: Found, finder: &Finder) {
        let entry = (node.to_owned(), row);
        if self.machines.get(&entry.1.id) != Some(&entry) {
            finder.found(entry.1.clone());
            self.machines.insert(entry.1.id.clone(), entry);
        }
    }

    /// A node did not answer: it gets a row, and what was told of its machines is no longer so.
    fn quiet(&mut self, node: &str, state: &str, why: &str, finder: &Finder) {
        let stale: Vec<Found> = self
            .machines
            .values()
            .filter(|(of, _)| of == node)
            .map(|(_, row)| unknown(row))
            .collect();
        for row in stale {
            self.tell(node, row, finder);
        }
        if self.silent.insert(node.to_owned()) {
            let mut row = Found::new(&node_id(node), node);
            row.group = Some(node.to_owned());
            row.detail = Some("node".to_owned());
            row.state = Some(state.to_owned());
            row.advice = Some("It does not answer, so its machines cannot be listed".to_owned());
            finder.found(row);
            finder.notice(warning("node_silent", &format!("Node {node}: {why}")));
        }
    }

    /// The cluster itself did not answer.
    fn lose(&mut self, why: &str, finder: &Finder) {
        let stale: Vec<(String, Found)> = self
            .machines
            .values()
            .map(|(node, row)| (node.clone(), unknown(row)))
            .collect();
        for (node, row) in stale {
            self.tell(&node, row, finder);
        }
        if !std::mem::replace(&mut self.lost, true) {
            finder.notice(warning("cluster_silent", why));
        }
    }
}

fn warning(code: &str, text: &str) -> Notice {
    Notice {
        severity: severity::WARNING.to_owned(),
        code: code.to_owned(),
        text: text.to_owned(),
    }
}

/// A row whose machine nobody can be asked about.
fn unknown(row: &Found) -> Found {
    let mut row = row.clone();
    row.state = Some("unknown".to_owned());
    row.ways.clear();
    row.advice = Some("Its node does not answer".to_owned());
    row
}

fn node_id(node: &str) -> String {
    format!("node/{node}")
}

/// The rows of the machines and containers that `node` has.
async fn rows(api: &Api, machine: &str, node: &str) -> Result<Vec<Found>, Failure> {
    let mut rows = Vec::new();
    for kind in [Kind::Qemu, Kind::Lxc] {
        for guest in api.guests(node, kind).await? {
            let Some(vmid) = guest.number() else {
                continue;
            };
            let serial = match kind {
                Kind::Lxc => true,
                Kind::Qemu if !guest.is_running() => false,
                Kind::Qemu => match api.pending(node, vmid).await {
                    Ok(entries) => has_serial(&entries),
                    Err(why @ Failure::Login(_)) => return Err(why),
                    // The machine is still listed; only whether it has a port is not known.
                    Err(_) => false,
                },
            };
            rows.push(row(machine, node, kind, vmid, &guest, serial));
        }
    }
    Ok(rows)
}

fn row(
    machine: &str,
    node: &str,
    kind: Kind,
    vmid: u32,
    guest: &GuestEntry,
    serial: bool,
) -> Found {
    let name = printable(guest.name.as_deref().unwrap_or_default(), 256);
    let name = if name.is_empty() {
        vmid.to_string()
    } else {
        name
    };
    let mut row = Found::new(&format!("vm/{vmid}"), &name);
    row.group = Some(node.to_owned());
    let what = match kind {
        Kind::Qemu => "qemu",
        Kind::Lxc => "container",
    };
    row.detail = Some(if guest.is_template() {
        format!("{what} {vmid}, template")
    } else {
        format!("{what} {vmid}")
    });
    row.state = Some(printable(guest.status.as_deref().unwrap_or("unknown"), 32));
    row.tags = guest
        .tags
        .as_deref()
        .unwrap_or_default()
        .split([';', ',', ' '])
        .map(|tag| printable(tag, 128))
        .filter(|tag| !tag.is_empty())
        .take(TAGS)
        .collect();
    if guest.is_running() {
        if kind == Kind::Qemu {
            row = row.way(&format!("vnc+pve://{machine}/{node}/{vmid}"), word::DESKTOP);
        }
        if serial {
            row = row.way(
                &format!("serial+pve://{machine}/{node}/{vmid}"),
                word::TERMINAL,
            );
        }
    } else if !guest.is_template() {
        row.advice = Some("It is not running: start it to open it".to_owned());
    }
    row
}
