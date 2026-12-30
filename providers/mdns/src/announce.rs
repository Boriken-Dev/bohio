// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Announcing a service of this program's own on the local network.

use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use mdns_sd::{IfKind, ServiceDaemon, ServiceInfo};

use crate::{PORT, end};

/// How long taking an announcement back may take.
const GOODBYE: Duration = Duration::from_millis(500);

/// What is announced. Everybody on the network can read it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Announced {
    /// The service (RFC 6763, no domain): `_bohio._tcp`.
    pub service: String,
    /// What a person is shown, at most 63 bytes.
    pub name: String,
    /// The first label of the host name the addresses are told under, which is not looked up from this computer.
    pub host: String,
    /// Where it listens. An unspecified address (`0.0.0.0`, `[::]`) is every address of its family this computer has.
    pub at: SocketAddr,
    /// The id whoever answers there proves.
    pub id: Option<String>,
    /// Announce on this network interface alone. Default all of them.
    pub interface: Option<String>,
    /// The UDP port. Default `5353`.
    pub port: u16,
}

impl Announced {
    /// `service` at `at`, shown as `name`, with the addresses under `host`.
    #[must_use]
    pub fn new(service: &str, name: &str, host: &str, at: SocketAddr) -> Self {
        Self {
            service: service.to_owned(),
            name: name.to_owned(),
            host: host.to_owned(),
            at,
            id: None,
            interface: None,
            port: PORT,
        }
    }
}

/// An announcement, which stands until this is dropped.
pub struct Announcement {
    daemon: ServiceDaemon,
    fullname: String,
}

impl Announcement {
    /// Announces `what`, and answers whoever asks for it.
    ///
    /// # Errors
    ///
    /// Why it cannot be, for a person.
    pub fn start(what: &Announced) -> Result<Self, String> {
        Self::begin(what).map_err(|why| {
            format!("this computer cannot be announced on the network (UDP port 5353): {why}")
        })
    }

    fn begin(what: &Announced) -> Result<Self, mdns_sd::Error> {
        let texts: Vec<_> = what.id.iter().map(|id| ("id", id.as_str())).collect();
        let ip = what.at.ip();
        let every = ip.is_unspecified();
        let told = if every { String::new() } else { ip.to_string() };
        let mut service = ServiceInfo::new(
            &format!("{}.local.", what.service),
            &what.name,
            &format!("{}.local.", what.host),
            told.as_str(),
            what.at.port(),
            texts.as_slice(),
        )?;
        if every {
            service = service.enable_addr_auto();
        }
        let started = Self {
            daemon: ServiceDaemon::new_with_port(what.port)?,
            fullname: service.get_fullname().to_owned(),
        };
        if let Some(name) = &what.interface {
            started.daemon.disable_interface(IfKind::All)?;
            started.daemon.enable_interface(name.as_str())?;
        }
        // Nothing listens at the addresses of the other family.
        started.daemon.disable_interface(match ip {
            IpAddr::V4(_) => IfKind::IPv6,
            IpAddr::V6(_) => IfKind::IPv4,
        })?;
        started.daemon.register(service)?;
        Ok(started)
    }
}

impl Drop for Announcement {
    fn drop(&mut self) {
        // Those who heard it forget it at once, instead of when it runs out.
        if let Ok(gone) = self.daemon.unregister(&self.fullname) {
            let _ = gone.recv_timeout(GOODBYE);
        }
        end(&self.daemon);
    }
}
