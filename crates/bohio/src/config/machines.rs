//! `[machine.<id>]`: machines a node leads its peers to, each a node of its own.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;

use coqui_peer::PeerId;
use serde::Deserialize;

/// One machine this node leads to: a node somewhere else, which this one dials and whose sealed link it carries unread.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct MachineConfig {
    /// Where the machine's node listens, as this node reaches it. Required.
    pub endpoint: String,
    /// The id the machine's node must prove to the peer. Required.
    pub server: String,
    /// What a person calls it. Absent: its id.
    pub name: Option<String>,
    /// Where it belongs, outermost first.
    pub group: Vec<String>,
    /// The ids of the peers led to it, each of which needs `machines` too. Absent: every peer that holds `machines`; an
    /// empty list: none.
    pub peers: Option<Vec<String>>,
}

/// The machines of a configuration, by id.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(transparent)]
pub struct Machines(BTreeMap<String, MachineConfig>);

impl Machines {
    /// Every machine with its id, in order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &MachineConfig)> {
        self.0.iter().map(|(id, machine)| (id.as_str(), machine))
    }

    /// How many machines there are.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether there is none.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The first problem: an id that cannot be told, an `endpoint` or `server` that is missing or cannot be read, and a
    /// `peers` entry that is no peer's id.
    ///
    /// # Errors
    ///
    /// `(key, message)` of the first problem found, the key as written in the file (`machine.web.server`).
    pub fn check(&self) -> Result<(), (String, String)> {
        for (id, machine) in &self.0 {
            let key = |name: &str| format!("machine.{id}.{name}");
            if !bohio_proto::gateway::is_id(id) {
                return Err((
                    format!("machine.{}", id.escape_debug()),
                    "a machine's id is a word without control characters, 256 bytes at most"
                        .to_owned(),
                ));
            }
            super::check_dialed(&machine.endpoint, None).map_err(|error| {
                (
                    key("endpoint"),
                    format!("is required, and is where the machine's node listens: {error}"),
                )
            })?;
            machine.server.parse::<PeerId>().map_err(|_| {
                (
                    key("server"),
                    "is required: the id the machine's node proves, as `bohio id` prints it there"
                        .to_owned(),
                )
            })?;
            for peer in machine.peers.iter().flatten() {
                peer.parse::<PeerId>()
                    .map_err(|_| (key("peers"), format!("`{peer}` is not a peer id")))?;
            }
        }
        Ok(())
    }
}
