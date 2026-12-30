//! The machines a configuration names, as a [`Gateway`].

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use coqui_peer::PeerId;

use bohio_client::dial::Address;
use bohio_client::link::Settings;

use super::{Gateway, Machine, NoWay, Way};
use crate::config::{Layers, Machines};

/// The machines of `[machine.<id>]`, each a node somewhere else.
#[derive(Debug)]
pub struct Configured {
    files: Vec<PathBuf>,
    now: Mutex<Now>,
}

type Entries = BTreeMap<String, Entry>;

/// What was read last.
#[derive(Debug)]
struct Now {
    from: Machines,
    entries: Arc<Entries>,
    /// Why the files could not be read, once it was logged.
    reported: Option<String>,
}

#[derive(Debug, Clone)]
struct Entry {
    row: Machine,
    /// Its text: a name in it is looked up at each open, so one that is not there now stops nothing else.
    endpoint: String,
    node: PeerId,
    /// Who is led to it; `None` is every peer that may list machines.
    peers: Option<BTreeSet<PeerId>>,
}

impl Configured {
    /// The machines `machines` names, the same for as long as it lives.
    ///
    /// # Errors
    ///
    /// `(key, message)` of the first one that cannot be read ([`Machines::check`]).
    pub fn new(machines: &Machines) -> Result<Self, (String, String)> {
        machines.check()?;
        Ok(Self {
            files: Vec::new(),
            now: Mutex::new(Now {
                from: machines.clone(),
                entries: Arc::new(entries(machines)),
                reported: None,
            }),
        })
    }

    /// The machines of the layers `files`, read again at every question: a hand edit applies at the next open, look of a list or
    /// re-check. While a layer cannot be read, no machine is offered.
    #[must_use]
    pub fn with_files(mut self, files: Vec<PathBuf>) -> Self {
        self.files = files;
        self
    }

    fn current(&self) -> Result<Arc<Entries>, String> {
        let read = (!self.files.is_empty()).then(|| Layers::machines(&self.files));
        let mut now = self.now.lock().unwrap_or_else(PoisonError::into_inner);
        match read {
            None => {}
            Some(Ok(machines)) => {
                now.reported = None;
                if machines != now.from {
                    now.entries = Arc::new(entries(&machines));
                    now.from = machines;
                }
            }
            Some(Err(error)) => {
                let text = error.to_string();
                if now.reported.as_ref() != Some(&text) {
                    tracing::warn!("no machine is offered until this is fixed: {text}");
                    now.reported = Some(text);
                }
                return Err("the machines cannot be read now".to_owned());
            }
        }
        Ok(Arc::clone(&now.entries))
    }

    fn offered(&self, peer: &PeerId, id: &str) -> Result<Entry, NoWay> {
        self.current()
            .map_err(|_| NoWay::Withdrawn)?
            .get(id)
            .filter(|entry| entry.leads(peer))
            .cloned()
            .ok_or(NoWay::Unknown)
    }
}

fn entries(machines: &Machines) -> Entries {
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
    machines
        .iter()
        .filter_map(|(id, machine)| Some((id.to_owned(), entry(id, machine)?)))
        .collect()
}

impl Entry {
    fn leads(&self, peer: &PeerId) -> bool {
        self.peers.as_ref().is_none_or(|peers| peers.contains(peer))
    }
}

impl Gateway for Configured {
    fn machines(&self, peer: &PeerId) -> Result<Vec<Machine>, String> {
        Ok(self
            .current()?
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
        let address = Address::parse(&entry.endpoint).map_err(|error| {
            tracing::info!(machine = id, "its address cannot be used: {error}");
            NoWay::Away("the machine's address cannot be used".to_owned())
        })?;
        // The address is the operator's, so it may start a program or open a device.
        Ok(Way::far_by(
            address,
            Settings::default().opening_all(),
            entry.node,
        ))
    }

    fn stands(&self, peer: &PeerId, id: &str, way: &Way) -> Result<(), NoWay> {
        let entry = self.offered(peer, id)?;
        match way {
            Way::Far { node, .. } if *node == entry.node => Ok(()),
            _ => Err(NoWay::Moved),
        }
    }
}
