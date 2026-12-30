// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The machines that announce themselves on the local network (mDNS and DNS-SD, which Apple calls Bonjour), as a source of
//! Bohío's discovery kind: a Mac that shares its screen, a computer that takes ssh.
//!
//! What is announced is what somebody on the network says. It is no proof of who is there: that is for whoever opens it.

#![forbid(unsafe_code)]

mod announce;
mod known;

use std::collections::HashSet;
use std::time::{Duration, Instant};

use bohio_api::ask::Asker;
use bohio_api::discovery::{DiscoverySource, Finder, Search, SearchWanted, finds};
use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::guatiao::{FromValue, Provider, Schema, Status, ToValue};
use bohio_api::model::{Ending, Notice, SourceInfo};
use bohio_api::{Interval, vocab};
use mdns_sd::{DaemonEvent, IfKind, Receiver, ServiceDaemon, ServiceEvent};

pub use announce::{Announced, Announcement};
use known::{Heard, Known, MOST, Told};

/// How often what was heard is told, and how soon a search that nobody wants any more ends.
const LOOK: Duration = Duration::from_millis(100);

/// The port of mDNS (RFC 6762).
const PORT: u16 = 5353;

/// A service that is looked for, and how what announces it is opened.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::bohio_api::guatiao)]
pub struct Service {
    /// The service as it is announced: `_rfb._tcp`.
    #[schema(title = "Announced as")]
    pub announced: String,
    /// The scheme of the address it is opened with: `vnc`.
    #[schema(title = "Protocol")]
    pub scheme: String,
    /// What is there: `desktop`, `terminal`, or `machines` for what leads to others. Absent when that is not known.
    #[schema(title = "What it shows")]
    pub shows: Option<String>,
}

impl Service {
    fn new(announced: &str, scheme: &str, shows: &str) -> Self {
        Self {
            announced: announced.to_owned(),
            scheme: scheme.to_owned(),
            shows: Some(shows.to_owned()),
        }
    }
}

/// VNC, ssh, RDP, telnet, and what leads to other machines over Bohío.
fn usual() -> Vec<Service> {
    use vocab::discovery::{DESKTOP, MACHINES, TERMINAL};
    vec![
        Service::new("_rfb._tcp", "vnc", DESKTOP),
        Service::new("_ssh._tcp", "ssh", TERMINAL),
        Service::new("_rdp._tcp", "rdp", DESKTOP),
        Service::new("_telnet._tcp", "telnet", TERMINAL),
        Service::new("_bohio._tcp", "tcp", MACHINES),
    ]
}

/// What is looked for, and for how long.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::bohio_api::guatiao)]
pub struct MdnsConfig {
    /// The services, the preferred one first. Default VNC, ssh, RDP, telnet and Bohío.
    #[map(default = usual())]
    #[schema(title = "Services")]
    pub services: Vec<Service>,
    /// How long to listen before everything counts as told (`5s`, `500ms`; a bare number is seconds), where whoever searches
    /// does not say. Not zero. Default `5s`.
    #[map(default = Interval::from_secs(5))]
    #[schema(title = "Listen for")]
    pub listen: Interval,
    /// Listen on this network interface alone, by its name (`eth0`). Default all of them.
    #[schema(title = "Network interface", advanced)]
    pub interface: Option<String>,
    /// The UDP port. Default `5353`, which everything that announces itself uses.
    #[map(default = u64::from(PORT))]
    #[schema(title = "UDP port", advanced)]
    pub port: u64,
}

impl Default for MdnsConfig {
    fn default() -> Self {
        Self {
            services: usual(),
            listen: Interval::from_secs(5),
            interface: None,
            port: PORT.into(),
        }
    }
}

#[derive(Debug, Clone)]
struct Settings {
    services: Vec<Service>,
    listen: Duration,
    interface: Option<String>,
    port: u16,
}

/// The machines that announce themselves on the local network.
#[derive(Debug, Default, Provider)]
#[provider(
    DiscoverySource,
    id = "mdns",
    name = "Local network",
    crate = ::bohio_api::guatiao,
    config = MdnsConfig
)]
pub struct Mdns {
    settings: Option<Settings>,
}

fn refuse(text: &str) -> ProviderError {
    ProviderError::new(Status::GUATIAO_ERR_BAD_VALUE, text)
}

/// Whether `text` is the type of a service over TCP or UDP (RFC 6763): `_rfb._tcp`.
fn is_type(text: &str) -> bool {
    let Some((name, over)) = text.split_once('.') else {
        return false;
    };
    let word = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'-';
    matches!(over, "_tcp" | "_udp")
        && name
            .strip_prefix('_')
            .is_some_and(|name| (1..=15).contains(&name.len()) && name.bytes().all(word))
}

fn is_scheme(text: &str) -> bool {
    let rest = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b'.');
    text.bytes().next().is_some_and(|b| b.is_ascii_alphabetic()) && text.bytes().all(rest)
}

impl TryFrom<MdnsConfig> for Mdns {
    type Error = ProviderError;

    fn try_from(config: MdnsConfig) -> Result<Self, Self::Error> {
        if config.services.is_empty() {
            return Err(refuse("services names nothing to look for"));
        }
        for service in &config.services {
            if !is_type(&service.announced) {
                return Err(refuse(&format!(
                    "services: `{}` is no service such as _rfb._tcp",
                    service.announced.escape_debug()
                )));
            }
            if !is_scheme(&service.scheme) {
                return Err(refuse(&format!(
                    "services: `{}` is no scheme such as vnc",
                    service.scheme.escape_debug()
                )));
            }
        }
        let listen = config.listen.get();
        if listen.is_zero() {
            return Err(refuse("listen is a time above zero, such as 5s or 500ms"));
        }
        let port = u16::try_from(config.port)
            .ok()
            .filter(|port| *port != 0)
            .ok_or_else(|| refuse("port is 1 to 65535"))?;
        Ok(Self {
            settings: Some(Settings {
                services: config.services,
                listen,
                interface: config.interface,
                port,
            }),
        })
    }
}

impl DiscoverySource for Mdns {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        use vocab::discovery as word;
        Ok(SourceInfo::new("mdns", &[word::WATCH], &[word::ASKS]))
    }

    fn search(
        &self,
        wanted: SearchWanted,
        _asker: Object<dyn Asker>,
    ) -> Result<Object<dyn Search>, ProviderError> {
        let settings = self.settings.clone().ok_or_else(|| {
            ProviderError::new(Status::GUATIAO_ERR_NULL, "no search is configured")
        })?;
        let listening = Listening::start(&settings)
            .map_err(|why| bohio_api::unavailable(&cannot_listen(&why.to_string())))?;
        let (finder, search) = finds();
        let listen = wanted.for_ms.map_or(settings.listen, Duration::from_millis);
        std::thread::Builder::new()
            .name("mdns".to_owned())
            .spawn(move || listening.tell(&finder, listen, wanted.watch))
            .map_err(|why| bohio_api::unavailable(&why.to_string()))?;
        Ok(search)
    }
}

fn cannot_listen(why: &str) -> String {
    format!(
        "this computer cannot listen for what is announced on the network (UDP port 5353; a firewall may be in the way): {why}"
    )
}

/// One search's own listener. Letting go of it closes its sockets.
struct Listening {
    daemon: ServiceDaemon,
    services: Vec<Service>,
    /// What is heard of each service, in the order of `services`.
    heard: Vec<Receiver<ServiceEvent>>,
    daemon_says: Receiver<DaemonEvent>,
}

impl Drop for Listening {
    fn drop(&mut self) {
        end(&self.daemon);
    }
}

fn end(daemon: &ServiceDaemon) {
    // Asked again while its queue of requests is full; it ends at once otherwise.
    for _ in 0..10 {
        match daemon.shutdown() {
            Err(mdns_sd::Error::Again) => std::thread::sleep(LOOK),
            _ => break,
        }
    }
}

impl Listening {
    fn start(settings: &Settings) -> Result<Self, mdns_sd::Error> {
        let daemon = ServiceDaemon::new_with_port(settings.port)?;
        let daemon_says = daemon.monitor()?;
        let mut listening = Self {
            daemon,
            services: settings.services.clone(),
            heard: Vec::new(),
            daemon_says,
        };
        if let Some(name) = &settings.interface {
            listening.daemon.disable_interface(IfKind::All)?;
            listening.daemon.enable_interface(name.as_str())?;
        }
        for service in &settings.services {
            let heard = listening.browse(service)?;
            listening.heard.push(heard);
        }
        Ok(listening)
    }

    fn browse(&self, service: &Service) -> Result<Receiver<ServiceEvent>, mdns_sd::Error> {
        self.daemon.browse(&format!("{}.local.", service.announced))
    }

    fn tell(mut self, finder: &Finder, listen: Duration, watch: bool) {
        let mut known = Known::new(self.services.clone());
        let mut troubles = HashSet::new();
        let started = Instant::now();
        let mut complete = false;
        while finder.wanted_after(LOOK) {
            if let Err(why) = self.hear(finder, &mut known) {
                return lost(finder, &why.to_string());
            }
            while let Ok(event) = self.daemon_says.try_recv() {
                if let DaemonEvent::Error(why) = event {
                    let why = why.to_string();
                    if troubles.insert(why.clone()) {
                        let text = cannot_listen(&why);
                        finder.notice(notice(vocab::severity::WARNING, "cannot_listen", &text));
                    }
                }
            }
            if complete || started.elapsed() < listen {
                continue;
            }
            if let Some(why) = troubles.iter().next().filter(|_| known.is_empty()) {
                return lost(finder, why);
            }
            if !watch {
                return finder.finish();
            }
            finder.complete();
            complete = true;
        }
    }

    fn hear(&mut self, finder: &Finder, known: &mut Known) -> Result<(), mdns_sd::Error> {
        for at in 0..self.heard.len() {
            while let Ok(event) = self.heard[at].try_recv() {
                let told = match event {
                    ServiceEvent::ServiceResolved(service) => {
                        let id = service.txt_properties.get_property_val_str("id");
                        let id = id.map(str::to_owned);
                        let addresses = service.addresses.iter().map(mdns_sd::ScopedIp::to_ip_addr);
                        let heard = Heard {
                            addresses: addresses.collect(),
                            fullname: service.fullname,
                            host: service.host,
                            port: service.port,
                            id,
                        };
                        known.heard(at, &heard)
                    }
                    ServiceEvent::ServiceRemoved(_, fullname) => known.unheard(at, &fullname),
                    _ => continue,
                };
                for told in told {
                    tell(finder, told);
                }
            }
            // The daemon lets go of whoever falls behind, and of everybody when it ends itself.
            if self.heard[at].is_disconnected() {
                self.heard[at] = self.browse(&self.services[at])?;
            }
        }
        Ok(())
    }
}

fn tell(finder: &Finder, told: Told) {
    match told {
        Told::Found(found) => finder.found(found),
        Told::Gone(id) => finder.gone(&id),
        Told::TooMany => finder.notice(notice(
            vocab::severity::WARNING,
            "too_many",
            &format!("More than {MOST} machines announce themselves; the rest is not shown."),
        )),
    }
}

fn notice(severity: &str, code: &str, text: &str) -> Notice {
    Notice {
        severity: severity.to_owned(),
        code: code.to_owned(),
        text: text.to_owned(),
    }
}

fn lost(finder: &Finder, why: &str) {
    finder.end(Ending {
        why: vocab::ending::LOST.to_owned(),
        text: Some(cannot_listen(why)),
    });
}

bohio_api::guatiao::local_providers!(
    id = "bohio-mdns",
    version = env!("CARGO_PKG_VERSION"),
    providers = [Mdns]
);
