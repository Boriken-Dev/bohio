//! What announces itself on the local network, and what is heard there (mDNS and DNS-SD), of one service the application names.
//!
//! Anybody on the network can announce anything. What is heard is a place to try and proves nothing about who is there: that is for
//! the link that is opened to it.

use std::collections::BTreeMap;
use std::fmt;
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::time::{Duration, Instant};

use mdns_sd::{DaemonEvent, IfKind, Receiver, RecvTimeoutError, ServiceDaemon, ServiceEvent};
use mdns_sd::{MDNS_PORT, ServiceInfo, instance_name_unescaped};

/// The most announcements that are held at once.
pub const MOST: usize = 256;
/// The most addresses kept of one announcement.
const ADDRESSES: usize = 16;
/// The most words kept of one announcement.
const WORDS: usize = 16;
/// How often the network's own troubles are looked at while nothing is heard.
const LOOK: Duration = Duration::from_millis(250);

/// Why nothing can be announced or heard.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// The service is not one such as `_books._tcp`.
    Service(String),
    /// What was to be announced is reached from this computer alone, or has no port.
    OnlyHere,
    /// The network cannot be used so, with why.
    Network(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Service(service) => {
                write!(f, "{service:?} is no service such as \"_books._tcp\"")
            }
            Self::OnlyHere => f.write_str("it is reached from this computer alone"),
            Self::Network(why) => write!(
                f,
                "announcements on the local network cannot be used (UDP port 5353; a firewall may be in the way): {why}"
            ),
        }
    }
}

impl std::error::Error for Error {}

impl From<mdns_sd::Error> for Error {
    fn from(error: mdns_sd::Error) -> Self {
        Self::Network(error.to_string())
    }
}

/// Which part of the network is used.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Network {
    /// One network interface alone, by its name (`eth0`). Default all of them.
    pub interface: Option<String>,
    /// The UDP port. Default 5353, which everything that announces itself uses.
    pub port: u16,
}

impl Default for Network {
    fn default() -> Self {
        Self {
            interface: None,
            port: MDNS_PORT,
        }
    }
}

impl Network {
    fn daemon(&self) -> Result<Daemon, Error> {
        let daemon = Daemon(ServiceDaemon::new_with_port(self.port)?);
        if let Some(name) = &self.interface {
            daemon.0.disable_interface(IfKind::All)?;
            daemon.0.enable_interface(name.as_str())?;
        }
        Ok(daemon)
    }
}

/// Closes its sockets when it is let go, after saying that what it announced is gone.
struct Daemon(ServiceDaemon);

impl Drop for Daemon {
    fn drop(&mut self) {
        // Asked again while its queue of requests is full.
        for _ in 0..10 {
            match self.0.shutdown() {
                Err(mdns_sd::Error::Again) => std::thread::sleep(Duration::from_millis(50)),
                _ => break,
            }
        }
    }
}

/// Whether `text` is the type of a service (RFC 6763), such as `_books._tcp`.
fn is_service(text: &str) -> bool {
    let Some((name, over)) = text.split_once('.') else {
        return false;
    };
    let word = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'-';
    matches!(over, "_tcp" | "_udp")
        && name
            .strip_prefix('_')
            .is_some_and(|name| (1..=15).contains(&name.len()) && name.bytes().all(word))
}

fn domain(service: &str) -> Result<String, Error> {
    if !is_service(service) {
        return Err(Error::Service(service.to_owned()));
    }
    Ok(format!("{service}.local."))
}

/// What a program says of itself to the network it is on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Announce {
    /// The service, such as `_books._tcp`.
    pub service: String,
    /// What a person calls it, such as the name of this computer. Another one of that name on the network gets a number added.
    pub name: String,
    /// This computer's own name.
    pub host: String,
    /// Where it listens. Every address of this computer for one that listens on them all.
    pub at: SocketAddr,
    /// A few words more, such as a version. Everybody on the network reads them.
    pub words: BTreeMap<String, String>,
}

impl Announce {
    /// Announces it until what it answers is dropped.
    ///
    /// # Errors
    ///
    /// [`Error::OnlyHere`] for what listens on a loopback address, or on no port. [`Error::Service`], [`Error::Network`].
    pub fn start(&self, network: &Network) -> Result<Announced, Error> {
        let domain = domain(&self.service)?;
        if self.at.port() == 0 || self.at.ip().is_loopback() && network.interface.is_none() {
            return Err(Error::OnlyHere);
        }
        let every = self.at.ip().is_unspecified();
        let address = (!every).then(|| self.at.ip().to_string());
        let words: Vec<(&str, &str)> = self
            .words
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect();
        let mut info = ServiceInfo::new(
            &domain,
            &label(&self.name),
            &format!("{}.local.", host_label(&self.host)),
            address.unwrap_or_default().as_str(),
            self.at.port(),
            words.as_slice(),
        )?;
        if every {
            info = info.enable_addr_auto();
        }
        let daemon = network.daemon()?;
        daemon.0.register(info)?;
        Ok(Announced { _daemon: daemon })
    }
}

/// It is announced while this is held.
#[must_use = "it is announced while this is held"]
pub struct Announced {
    _daemon: Daemon,
}

impl fmt::Debug for Announced {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Announced").finish_non_exhaustive()
    }
}

/// `name` as one label of an announcement, which holds 63 bytes.
fn label(name: &str) -> String {
    let name = shown(name);
    let mut end = name.len().min(63);
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    match name[..end].trim() {
        "" => "computer".to_owned(),
        name => name.to_owned(),
    }
}

/// The first label of this computer's name, of what a name on the network can hold.
fn host_label(host: &str) -> String {
    let first = host.split('.').next().unwrap_or_default();
    let fits = |c: char| if c.is_ascii_alphanumeric() { c } else { '-' };
    let label: String = first.chars().take(63).map(fits).collect();
    match label.trim_matches('-') {
        "" => "computer".to_owned(),
        label => label.to_owned(),
    }
}

/// `text` without what would change how the text around it is shown.
fn shown(text: &str) -> String {
    let hides = |c: char| {
        c.is_control()
            || matches!(c, '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
    };
    let kept: String = text.chars().filter(|c| !hides(*c)).collect();
    kept.trim().to_owned()
}

/// Something that announces itself. All of it is what it says of itself.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Near {
    /// Tells it from the others while it is announced.
    pub id: String,
    /// What it calls itself, fit to be shown.
    pub name: String,
    /// Its port.
    pub port: u16,
    /// Its addresses, the one most likely to work from here first. Never empty.
    pub addresses: Vec<IpAddr>,
    /// The words beside it, fit to be shown.
    pub words: BTreeMap<String, String>,
}

impl Near {
    /// Where to try first: `192.0.2.7:7722`.
    #[must_use]
    pub fn at(&self) -> Option<SocketAddr> {
        self.addresses
            .first()
            .map(|address| SocketAddr::new(*address, self.port))
    }
}

/// What changed about those that are near.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Change {
    /// It is there, or is told otherwise than before.
    Here(Near),
    /// The one of this id is gone.
    Gone(String),
    /// There are more than [`MOST`]; the others are left out. Told once.
    More,
}

/// Listens for what announces one service.
pub struct Look {
    daemon: Daemon,
    domain: String,
    heard: Receiver<ServiceEvent>,
    says: Receiver<DaemonEvent>,
    known: Known,
}

impl fmt::Debug for Look {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Look")
            .field("domain", &self.domain)
            .finish_non_exhaustive()
    }
}

impl Look {
    /// Begins to listen for `service`, such as `_books._tcp`, until this is dropped.
    ///
    /// # Errors
    ///
    /// [`Error::Service`], [`Error::Network`].
    pub fn start(service: &str, network: &Network) -> Result<Self, Error> {
        let domain = domain(service)?;
        let daemon = network.daemon()?;
        let says = daemon.0.monitor()?;
        let heard = daemon.0.browse(&domain)?;
        Ok(Self {
            daemon,
            domain,
            heard,
            says,
            known: Known::default(),
        })
    }

    /// The next change, waiting for one at most `wait`.
    ///
    /// # Errors
    ///
    /// [`Error::Network`] when the network cannot be listened to. While nobody is near, a trouble with one part of it is one too.
    pub fn next(&mut self, wait: Duration) -> Result<Option<Change>, Error> {
        let until = Instant::now() + wait;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            match self.heard.recv_timeout(left.min(LOOK)) {
                Ok(event) => {
                    if let Some(change) = self.known.event(event) {
                        return Ok(Some(change));
                    }
                }
                // Whoever falls behind is let go of, and hears everything again.
                Err(RecvTimeoutError::Disconnected) => {
                    self.heard = self.daemon.0.browse(&self.domain)?;
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
            while let Ok(event) = self.says.try_recv() {
                if let DaemonEvent::Error(why) = event
                    && self.known.near.is_empty()
                {
                    return Err(why.into());
                }
            }
            if Instant::now() >= until {
                return Ok(None);
            }
        }
    }
}

#[derive(Default)]
struct Known {
    near: BTreeMap<String, Near>,
    more: bool,
}

impl Known {
    fn event(&mut self, event: ServiceEvent) -> Option<Change> {
        match event {
            ServiceEvent::ServiceResolved(service) => {
                let addresses = service.addresses.iter().map(mdns_sd::ScopedIp::to_ip_addr);
                let words = service.txt_properties.iter().take(WORDS);
                let words = words.map(|word| (shown(word.key()), shown(word.val_str())));
                self.heard(
                    &service.fullname,
                    service.port,
                    addresses.collect(),
                    words.collect(),
                )
            }
            ServiceEvent::ServiceRemoved(_, fullname) => self.unheard(&fullname),
            _ => None,
        }
    }

    fn heard(
        &mut self,
        fullname: &str,
        port: u16,
        addresses: Vec<IpAddr>,
        words: BTreeMap<String, String>,
    ) -> Option<Change> {
        let id = fullname.to_lowercase();
        let addresses = best(addresses);
        if port == 0 || addresses.is_empty() {
            return self.unheard(&id);
        }
        if !self.near.contains_key(&id) && self.near.len() >= MOST {
            return (!core::mem::replace(&mut self.more, true)).then_some(Change::More);
        }
        let name = shown(&instance_name_unescaped(fullname));
        let near = Near {
            id: id.clone(),
            name: if name.is_empty() {
                addresses[0].to_string()
            } else {
                name
            },
            port,
            addresses,
            words,
        };
        if self.near.get(&id) == Some(&near) {
            return None;
        }
        self.near.insert(id, near.clone());
        Some(Change::Here(near))
    }

    fn unheard(&mut self, fullname: &str) -> Option<Change> {
        let id = fullname.to_lowercase();
        self.near.remove(&id).map(|_| Change::Gone(id))
    }
}

/// The addresses somebody could answer at, the one most likely to work from here first. An IPv6 address that is good on one link
/// alone names no link, so it is none.
fn best(addresses: Vec<IpAddr>) -> Vec<IpAddr> {
    let rank = |address: &IpAddr| match address {
        IpAddr::V4(v4) if v4.is_unspecified() || v4.is_multicast() || v4.is_broadcast() => None,
        IpAddr::V4(v4) if v4.is_loopback() => Some(3),
        IpAddr::V4(v4) if v4.is_link_local() => Some(2),
        IpAddr::V4(_) => Some(0),
        IpAddr::V6(v6) if v6.is_unspecified() || v6.is_multicast() || on_one_link(*v6) => None,
        IpAddr::V6(v6) if v6.is_loopback() => Some(4),
        IpAddr::V6(_) => Some(1),
    };
    let mut ranked: Vec<(u8, IpAddr)> = addresses
        .into_iter()
        .filter_map(|address| Some((rank(&address)?, address)))
        .collect();
    ranked.sort_unstable();
    ranked.dedup();
    let addresses = ranked.into_iter().map(|(_, address)| address);
    addresses.take(ADDRESSES).collect()
}

const fn on_one_link(address: Ipv6Addr) -> bool {
    address.segments()[0] & 0xffc0 == 0xfe80
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(texts: &[&str]) -> Vec<IpAddr> {
        texts.iter().map(|text| text.parse().unwrap()).collect()
    }

    fn hear(known: &mut Known, name: &str, port: u16, at: &[&str]) -> Option<Change> {
        let fullname = format!("{name}._books._tcp.local.");
        known.heard(&fullname, port, ip(at), BTreeMap::new())
    }

    #[test]
    fn a_service_is_named_as_the_network_names_it() {
        for right in ["_books._tcp", "_a-1._udp"] {
            assert!(is_service(right), "{right}");
        }
        for wrong in [
            "",
            "books",
            "_books",
            "_books._sctp",
            "_._tcp",
            "_a.b._tcp",
            "_far-too-long-a-name._tcp",
            "_books._tcp.local.",
        ] {
            assert!(!is_service(wrong), "{wrong}");
            let why = Look::start(wrong, &Network::default()).unwrap_err();
            assert_eq!(why, Error::Service(wrong.to_owned()));
        }
    }

    #[test]
    fn what_is_reached_from_here_alone_is_not_announced() {
        for at in ["127.0.0.1:7000", "[::1]:7000", "0.0.0.0:0"] {
            let announce = Announce {
                service: "_books._tcp".to_owned(),
                name: "attic".to_owned(),
                host: "attic".to_owned(),
                at: at.parse().unwrap(),
                words: BTreeMap::new(),
            };
            let why = announce.start(&Network::default()).unwrap_err();
            assert_eq!(why, Error::OnlyHere, "{at}");
        }
    }

    #[test]
    fn a_name_is_made_to_fit() {
        assert_eq!(label(" Ana's \u{202e}attic\n "), "Ana's attic");
        assert_eq!(label(&"ñ".repeat(40)), "ñ".repeat(31));
        assert_eq!(label("\u{200b}"), "computer");
        assert_eq!(host_label("attic.example.org"), "attic");
        assert_eq!(host_label("Ana's attic"), "Ana-s-attic");
        assert_eq!(host_label("ñ"), "computer");
    }

    #[test]
    fn a_change_is_told_once_and_the_end_too() {
        let mut known = Known::default();
        let Some(Change::Here(near)) =
            hear(&mut known, "My\\.Attic", 7000, &["fe80::1", "192.0.2.7"])
        else {
            panic!("it is near");
        };
        assert_eq!(near.name, "My.Attic");
        assert_eq!(near.at(), Some("192.0.2.7:7000".parse().unwrap()));
        assert_eq!(
            hear(&mut known, "my\\.attic", 7000, &["192.0.2.7"]).map(|_| ()),
            Some(())
        );
        assert_eq!(hear(&mut known, "my\\.attic", 7000, &["192.0.2.7"]), None);
        // One that can no longer be reached is gone.
        assert_eq!(
            hear(&mut known, "My\\.Attic", 7000, &["fe80::1"]),
            Some(Change::Gone(near.id))
        );
        assert_eq!(known.unheard("My\\.Attic._books._tcp.local."), None);
    }

    #[test]
    fn a_flood_is_held_back_and_told_once() {
        let mut known = Known::default();
        for number in 0..MOST {
            let told = hear(&mut known, &format!("m{number}"), 7000, &["192.0.2.7"]);
            assert!(matches!(told, Some(Change::Here(_))));
        }
        let mut more = |name| hear(&mut known, name, 7000, &["192.0.2.7"]);
        assert_eq!(more("one more"), Some(Change::More));
        assert_eq!(more("another"), None);
        let many: Vec<String> = (0..99).map(|n| format!("192.0.2.{n}")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        assert_eq!(best(ip(&many)).len(), ADDRESSES);
    }

    #[test]
    fn the_address_that_works_from_most_places_is_first() {
        let sorted = best(ip(&[
            "127.0.0.1",
            "169.254.1.1",
            "2001:db8::1",
            "192.0.2.7",
            "0.0.0.0",
            "ff02::1",
        ]));
        assert_eq!(
            sorted,
            ip(&["192.0.2.7", "2001:db8::1", "169.254.1.1", "127.0.0.1"])
        );
    }
}
