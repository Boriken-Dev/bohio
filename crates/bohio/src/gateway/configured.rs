//! The machines a configuration names, as a [`Gateway`].

use std::collections::{BTreeMap, BTreeSet};

use coqui_peer::PeerId;

use super::{Endpoint, Gateway, Machine, NoWay, Way};
use crate::config::Machines;

/// The machines of `[machine.<id>]`, each a node somewhere else. They are the same for as long as it lives.
#[derive(Debug)]
pub struct Configured(BTreeMap<String, Entry>);

#[derive(Debug)]
struct Entry {
    row: Machine,
    /// Its text: a name in it is looked up at each open, so one that is not there now stops nothing else.
    endpoint: String,
    node: PeerId,
    /// Who is led to it; `None` is every peer that may list machines.
    peers: Option<BTreeSet<PeerId>>,
}

impl Configured {
    /// The machines `machines` names.
    ///
    /// # Errors
    ///
    /// `(key, message)` of the first one that cannot be read ([`Machines::check`]).
    pub fn new(machines: &Machines) -> Result<Self, (String, String)> {
        machines.check()?;
        let entry = |id: &str, machine: &crate::config::MachineConfig| {
            let node: PeerId = machine.server.parse().ok()?;
            let mut row = Machine::new(id, machine.name.as_deref().unwrap_or(id));
            row.group.clone_from(&machine.group);
            row.kind = Some("bohio".to_owned());
            row.node = Some(node.to_string());
            Some(Entry {
                row,
                endpoint: machine.endpoint.clone(),
                node,
                peers: machine
                    .peers
                    .as_ref()
                    .map(|peers| peers.iter().filter_map(|peer| peer.parse().ok()).collect()),
            })
        };
        Ok(Self(
            machines
                .iter()
                .filter_map(|(id, machine)| Some((id.to_owned(), entry(id, machine)?)))
                .collect(),
        ))
    }

    fn offered(&self, peer: &PeerId, id: &str) -> Result<&Entry, NoWay> {
        self.0
            .get(id)
            .filter(|entry| entry.leads(peer))
            .ok_or(NoWay::Unknown)
    }
}

impl Entry {
    fn leads(&self, peer: &PeerId) -> bool {
        self.peers.as_ref().is_none_or(|peers| peers.contains(peer))
    }
}

impl Gateway for Configured {
    fn machines(&self, peer: &PeerId) -> Result<Vec<Machine>, String> {
        Ok(self
            .0
            .values()
            .filter(|entry| entry.leads(peer))
            .map(|entry| entry.row.clone())
            .collect())
    }

    fn offers(&self, peer: &PeerId, id: &str) -> Result<(), NoWay> {
        self.offered(peer, id).map(|_| ())
    }

    fn way(&self, peer: &PeerId, id: &str) -> Result<Way, NoWay> {
        let entry = self.offered(peer, id)?;
        let endpoint = Endpoint::parse(&entry.endpoint).map_err(|error| {
            tracing::info!(machine = id, "its address cannot be used: {error}");
            NoWay::Away("the machine's address was not found".to_owned())
        })?;
        Ok(Way::far(endpoint, entry.node))
    }
}
