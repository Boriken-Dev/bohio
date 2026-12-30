//! Several routes to one machine: gateways that lead to it, and its own address. Which is taken, and what is tried next, is
//! decided by `coqui-route`.
//!
//! What makes two routes lead to the same machine is the id its node proves, not a name: once it is known, a route that ends at
//! another node gives an error and not a link.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use cabuya::auth::{Identity, Proof};
use coqui_peer::PeerId;
use coqui_route::{Ask, Failed, Standing, Table, attempt};
pub use coqui_route::{Keeper, Memory, SharedMemory, Strategies, Strategy, UnknownStrategy};

use crate::connect::Connection;
use crate::dial::{Address, Opening};
use crate::link::Settings;
use crate::{Error, Open, gateway};

/// The strategies of routes that name none: the preferred ones first, and equals take turns.
pub const DEFAULT_STRATEGIES: [Strategy; 2] = [Strategy::Priority, Strategy::RoundRobin];

/// Where a route goes.
#[derive(Clone)]
#[non_exhaustive]
pub enum To {
    /// To a machine that the node at the other end of `link` leads to.
    Machine {
        /// The link to the gateway.
        link: Arc<dyn Open>,
        /// The machine's id there.
        id: String,
    },
    /// To the machine's own node.
    Direct {
        /// Its address.
        address: Box<Address>,
        /// How it is opened; the time [`Routes::open`] is given takes the place of [`Opening::within`].
        opening: Box<Opening>,
        /// The id it proves.
        node: PeerId,
    },
}

impl To {
    /// To the node `node`, dialed at `address` as `opening` says.
    #[must_use]
    pub fn direct(address: Address, opening: Opening, node: PeerId) -> Self {
        Self::Direct {
            address: Box::new(address),
            opening: Box::new(opening),
            node,
        }
    }
}

impl std::fmt::Debug for To {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Machine { id, .. } => out.debug_struct("Machine").field("id", id).finish(),
            Self::Direct { address, node, .. } => out
                .debug_struct("Direct")
                .field("address", address)
                .field("node", node)
                .finish(),
        }
    }
}

/// One route to a machine.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Route {
    /// Its name among the routes to this machine, such as the gateway's id.
    pub id: String,
    /// Where it goes.
    pub to: To,
    /// Higher is preferred. Default 0.
    pub priority: i32,
    /// Its share among equals under [`Strategy::RoundRobin`]. Default 1.
    pub weight: u32,
    /// How busy it is, in thousandths, for [`Strategy::Headroom`]. Default 0.
    pub used: u16,
    /// How many links go over it now. Default 0.
    pub active: u32,
    /// Why it is not worth trying now, when that is known. Default none.
    pub away: Option<String>,
}

impl Route {
    /// The route `id` that goes `to` the machine.
    pub fn new(id: impl Into<String>, to: To) -> Self {
        Self {
            id: id.into(),
            to,
            priority: 0,
            weight: 1,
            used: 0,
            active: 0,
            away: None,
        }
    }

    /// Whether it can be tried, and how it stands.
    fn standing(&self) -> Result<Standing, String> {
        if let Some(why) = &self.away {
            return Err(why.clone());
        }
        match &self.to {
            To::Machine { link, .. } if !link.is_up() => {
                Err("its gateway is not linked".to_owned())
            }
            _ => Ok(Standing::new().used(self.used).active(self.active)),
        }
    }
}

impl coqui_route::Route for Route {
    fn id(&self) -> &str {
        &self.id
    }

    fn priority(&self) -> i32 {
        self.priority
    }

    fn weight(&self) -> u32 {
        self.weight
    }
}

/// The routes to one machine.
#[derive(Clone, Copy)]
#[non_exhaustive]
pub struct Routes<'a> {
    /// The machine, as `memory` keeps it: the id its node proves, or a name of the caller's.
    pub machine: &'a str,
    /// The routes, in the order that settles what the strategies leave equal.
    pub routes: &'a [Route],
    /// The strategies. [`Routes::new`] takes [`DEFAULT_STRATEGIES`].
    pub strategies: &'a [Strategy],
    /// Whose turn it is, kept between two calls.
    pub memory: &'a dyn Keeper,
}

impl std::fmt::Debug for Routes<'_> {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.debug_struct("Routes")
            .field("machine", &self.machine)
            .field("routes", &self.routes)
            .field("strategies", &self.strategies)
            .finish_non_exhaustive()
    }
}

/// A machine that was reached.
#[derive(Debug)]
#[non_exhaustive]
pub struct Arrived {
    /// The link to its node. The id that node proved is [`Connection::host`]: hand it to the next [`Routes::open`].
    pub link: Connection,
    /// Whether a gateway made that node, and so sees what is done.
    pub made: bool,
    /// The id of the route that was taken.
    pub route: String,
    /// The routes that failed before it, in order, by id.
    pub failed: Vec<(String, Error)>,
}

/// No route gave a link.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum NoRoute {
    /// A route ends at another node than the known one. The others are not tried: a person decides about that.
    #[error("route {route}: {error}")]
    OtherKey {
        /// The route.
        route: String,
        /// [`Error::OtherKey`].
        error: Error,
    },
    /// Every route failed or was not worth trying.
    #[error("no route to {machine} gives a link{}", told(.failed, .skipped))]
    None {
        /// The machine.
        machine: String,
        /// The routes that were tried, in order, by id.
        failed: Vec<(String, Error)>,
        /// The routes that were not tried, by id, and why.
        skipped: Vec<(String, String)>,
    },
}

fn told(failed: &[(String, Error)], skipped: &[(String, String)]) -> String {
    let failed = failed.iter().map(|(id, error)| format!("{id}: {error}"));
    let skipped = skipped.iter().map(|(id, why)| format!("{id}: {why}"));
    let each: Vec<String> = failed.chain(skipped).collect();
    if each.is_empty() {
        ": there is none".to_owned()
    } else {
        format!(": {}", each.join("; "))
    }
}

impl<'a> Routes<'a> {
    /// `routes` to `machine` with the default strategies.
    pub const fn new(machine: &'a str, routes: &'a [Route], memory: &'a dyn Keeper) -> Self {
        Self {
            machine,
            routes,
            strategies: &DEFAULT_STRATEGIES,
            memory,
        }
    }

    /// Links to the machine as `identity` over the first route that gives a link, each tried once and waited for as
    /// [`gateway::open`] waits. Nothing but the link is tried again on another route: what was started over a link that is lost
    /// is never started over by itself.
    ///
    /// `known` is the id the machine's node proved before; without it a gateway is believed, as [`gateway::open`] says.
    ///
    /// # Errors
    ///
    /// [`NoRoute`].
    pub fn open(
        &self,
        known: Option<&PeerId>,
        identity: &Identity,
        settings: &Settings,
        timeout: Option<Duration>,
    ) -> Result<Arrived, NoRoute> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| {
                i64::try_from(since.as_secs()).unwrap_or(i64::MAX)
            });
        let served = attempt(
            &Table::new(self.machine, self.routes).strategies(self.strategies),
            self.memory,
            &|_: usize, route: &Route| route.standing(),
            &Ask::new(now),
            |route| {
                go(&route.to, known, identity, settings, timeout).map_err(|error| match error {
                    Error::OtherKey { .. } => Failed::Stop(error),
                    error => Failed::Next(error),
                })
            },
        );
        match served {
            Ok(served) => Ok(Arrived {
                link: served.value.0,
                made: served.value.1,
                route: served.chosen.id,
                failed: by_id(served.tried),
            }),
            Err(mut unserved) => match unserved.tried.pop_if(|_| unserved.stopped) {
                Some(last) => Err(NoRoute::OtherKey {
                    route: last.id,
                    error: last.error,
                }),
                None => Err(NoRoute::None {
                    machine: self.machine.to_owned(),
                    failed: by_id(unserved.tried),
                    skipped: unserved
                        .skipped
                        .into_iter()
                        .map(|skipped| (skipped.id, skipped.reason))
                        .collect(),
                }),
            },
        }
    }
}

fn by_id(tried: Vec<coqui_route::Tried<Error>>) -> Vec<(String, Error)> {
    tried
        .into_iter()
        .map(|tried| (tried.id, tried.error))
        .collect()
}

/// The link over one route, and whether a gateway made the node at its end.
fn go(
    to: &To,
    known: Option<&PeerId>,
    identity: &Identity,
    settings: &Settings,
    timeout: Option<Duration>,
) -> Result<(Connection, bool), Error> {
    match to {
        To::Machine { link, id } => {
            gateway::open(Arc::clone(link), id, known, identity, settings, timeout)
                .map(|reached| (reached.link, reached.made))
        }
        To::Direct {
            address,
            opening,
            node,
        } => {
            if let Some(known) = known.filter(|known| *known != node) {
                return Err(Error::OtherKey {
                    known: known.to_string(),
                    found: node.to_string(),
                });
            }
            let wait = timeout.unwrap_or(settings.proof_timeout);
            let only = gateway::Only::new(*node);
            let proof = Proof::builder(identity.clone())
                .responders(only.trust())
                .build()
                .map_err(|error| Error::Link(error.to_string()))?;
            let mut opening = Opening::clone(opening);
            opening.within = wait;
            let link = Connection::connect(address, &opening, &proof, settings)
                .map_err(|error| only.told(error))?;
            // Its first answer says that it accepts this side's key.
            link.opener().capabilities(wait)?;
            Ok((link, false))
        }
    }
}
