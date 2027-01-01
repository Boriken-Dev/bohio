// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The machines that were heard, and how each can be opened. Anybody on the network can announce anything, so nothing here
//! is taken for true: a name is only shown, and an address is made only of what an address can hold.

use std::collections::{BTreeMap, HashMap};
use std::net::{IpAddr, Ipv6Addr};

use bohio_api::discovery::{Found, Reachable};

use crate::Service;

/// The most machines one search holds.
pub(crate) const MOST: usize = 1024;

/// A service that was heard with everything needed to reach it.
#[derive(Debug, Clone)]
pub(crate) struct Heard {
    /// The announcement's own name: `Attic._rfb._tcp.local.`
    pub(crate) fullname: String,
    /// The machine's name: `attic.local.`
    pub(crate) host: String,
    pub(crate) port: u16,
    pub(crate) addresses: Vec<IpAddr>,
    /// The id it says it proves.
    pub(crate) id: Option<String>,
}

/// What a search is to tell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Told {
    Found(Found),
    Gone(String),
    /// There are more machines than are held; told once.
    TooMany,
}

struct Machine {
    name: String,
    host: String,
    /// By the place of the service among those looked for, which is the order of preference.
    offers: BTreeMap<usize, Offer>,
}

struct Offer {
    port: u16,
    address: Option<IpAddr>,
    id: Option<String>,
}

pub(crate) struct Known {
    services: Vec<Service>,
    machines: HashMap<String, Machine>,
    /// Which machine an announcement belongs to.
    announced: HashMap<(usize, String), String>,
    full: bool,
}

impl Known {
    pub(crate) fn new(services: Vec<Service>) -> Self {
        Self {
            services,
            machines: HashMap::new(),
            announced: HashMap::new(),
            full: false,
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.machines.is_empty()
    }

    /// The service at `at` was heard, perhaps again.
    pub(crate) fn heard(&mut self, at: usize, heard: &Heard) -> Vec<Told> {
        let host = shown(heard.host.trim_end_matches('.')).to_lowercase();
        let instance = instance(&heard.fullname);
        let address = best(&heard.addresses);
        if heard.port == 0 || (!is_host(&host) && address.is_none()) {
            return Vec::new();
        }
        let name = if instance.is_empty() {
            host.clone()
        } else {
            instance
        };
        let id = format!("{host}/{name}");
        let announcement = (at, heard.fullname.to_lowercase());
        let mut told = Vec::new();
        if self
            .announced
            .get(&announcement)
            .is_some_and(|old| *old != id)
        {
            told = self.unheard(at, &heard.fullname);
        }
        if !self.machines.contains_key(&id) && self.machines.len() >= MOST {
            if !self.full {
                self.full = true;
                told.push(Told::TooMany);
            }
            return told;
        }
        let machine = self.machines.entry(id.clone()).or_insert_with(|| Machine {
            name,
            host,
            offers: BTreeMap::new(),
        });
        let offer = Offer {
            port: heard.port,
            address,
            id: heard.id.clone().filter(|id| is_id(id)),
        };
        machine.offers.insert(at, offer);
        self.announced.insert(announcement, id.clone());
        told.push(Told::Found(self.found(&id)));
        told
    }

    /// The service at `at` is not announced any more.
    pub(crate) fn unheard(&mut self, at: usize, fullname: &str) -> Vec<Told> {
        let Some(id) = self.announced.remove(&(at, fullname.to_lowercase())) else {
            return Vec::new();
        };
        let Some(machine) = self.machines.get_mut(&id) else {
            return Vec::new();
        };
        machine.offers.remove(&at);
        if machine.offers.is_empty() {
            self.machines.remove(&id);
            return vec![Told::Gone(id)];
        }
        vec![Told::Found(self.found(&id))]
    }

    fn found(&self, id: &str) -> Found {
        let machine = &self.machines[id];
        let mut found = Found::new(id, &machine.name);
        let named = is_host(&machine.host).then_some(machine.host.as_str());
        let address = machine.offers.values().find_map(|offer| offer.address);
        let detail: Vec<String> = named
            .map(str::to_owned)
            .into_iter()
            .chain(address.map(|address| address.to_string()))
            .collect();
        found.detail = Some(detail.join(", "));
        let id = machine.offers.values().find_map(|offer| offer.id.as_ref());
        found.tags.extend(id.map(|id| format!("id:{id}")));
        // The name first: the address may be another one tomorrow. The address for a computer that cannot look the name up.
        if let Some(host) = named {
            for (at, offer) in &machine.offers {
                found.ways.push(self.way(*at, host, offer.port, None));
            }
        }
        for (at, offer) in &machine.offers {
            if let Some(address) = offer.address {
                let host = match address {
                    IpAddr::V4(address) => address.to_string(),
                    IpAddr::V6(address) => format!("[{address}]"),
                };
                let name = Some(address.to_string());
                found.ways.push(self.way(*at, &host, offer.port, name));
            }
        }
        found
    }

    fn way(&self, at: usize, host: &str, port: u16, name: Option<String>) -> Reachable {
        let service = &self.services[at];
        Reachable {
            address: format!("{}://{host}:{port}", service.scheme),
            shows: service.shows.clone(),
            name,
            ..Reachable::default()
        }
    }
}

/// The first label of an announcement's name, which is what its machine calls itself: `Attic._rfb._tcp.local.` is `Attic`.
fn instance(fullname: &str) -> String {
    // The service's type begins at the last `._` but one: a name may hold dots and underscores of its own.
    let end = fullname.rmatch_indices("._").nth(1).map_or(0, |(at, _)| at);
    shown(&fullname[..end].replace("\\.", ".").replace("\\\\", "\\"))
}

/// `text` without what would change how the text around it is shown.
fn shown(text: &str) -> String {
    let hides = |c: char| {
        c.is_control()
            || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
    };
    text.chars()
        .filter(|c| !hides(*c))
        .collect::<String>()
        .trim()
        .to_owned()
}

/// Whether `id` can be somebody's: one word that is not long.
fn is_id(id: &str) -> bool {
    (1..=200).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_graphic())
}

/// Whether `host` can stand in an address as it is.
fn is_host(host: &str) -> bool {
    host.len() <= 253
        && host.split('.').all(|label| {
            !label.is_empty()
                && !label.starts_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        })
}

/// The address most likely to work from here. An IPv6 address that is only good on one link names no link, so it is none.
fn best(addresses: &[IpAddr]) -> Option<IpAddr> {
    let rank = |address: &IpAddr| match address {
        IpAddr::V4(v4) if v4.is_unspecified() || v4.is_multicast() || v4.is_broadcast() => None,
        IpAddr::V4(v4) if v4.is_loopback() => Some(3),
        IpAddr::V4(v4) if v4.is_link_local() => Some(2),
        IpAddr::V4(_) => Some(0),
        IpAddr::V6(v6) if v6.is_unspecified() || v6.is_multicast() || on_one_link(*v6) => None,
        IpAddr::V6(v6) if v6.is_loopback() => Some(4),
        IpAddr::V6(_) => Some(1),
    };
    addresses
        .iter()
        .filter_map(|address| Some((rank(address)?, *address)))
        .min()
        .map(|(_, address)| address)
}

fn on_one_link(address: Ipv6Addr) -> bool {
    address.segments()[0] & 0xffc0 == 0xfe80
}

#[cfg(test)]
mod tests {
    use super::*;

    const VNC: usize = 0;
    const SSH: usize = 1;

    fn known() -> Known {
        Known::new(crate::usual())
    }

    fn heard(fullname: &str, port: u16) -> Heard {
        Heard {
            fullname: fullname.to_owned(),
            host: "Attic.local.".to_owned(),
            port,
            addresses: vec!["fe80::1".parse().unwrap(), "192.0.2.7".parse().unwrap()],
            id: None,
        }
    }

    fn only(told: Vec<Told>) -> Found {
        match <[Told; 1]>::try_from(told) {
            Ok([Told::Found(found)]) => found,
            other => panic!("{other:?}"),
        }
    }

    fn addresses(found: &Found) -> Vec<&str> {
        found.ways.iter().map(|way| way.address.as_str()).collect()
    }

    #[test]
    fn a_machine_that_announces_two_services_is_found_once_with_both() {
        let mut known = known();
        let first = only(known.heard(SSH, &heard("Attic Mac._ssh._tcp.local.", 22)));
        let both = only(known.heard(VNC, &heard("Attic Mac._rfb._tcp.local.", 5900)));
        assert_eq!(first.id, both.id);
        assert_eq!(both.name, "Attic Mac");
        assert_eq!(both.detail.as_deref(), Some("attic.local, 192.0.2.7"));
        assert_eq!(
            addresses(&both),
            [
                "vnc://attic.local:5900",
                "ssh://attic.local:22",
                "vnc://192.0.2.7:5900",
                "ssh://192.0.2.7:22"
            ]
        );
        assert_eq!(both.ways[0].shows.as_deref(), Some("desktop"));
        assert_eq!(both.ways[2].name.as_deref(), Some("192.0.2.7"));

        let left = only(known.unheard(VNC, "Attic Mac._rfb._tcp.local."));
        assert_eq!(left, first);
        assert_eq!(
            known.unheard(SSH, "Attic Mac._ssh._tcp.local."),
            [Told::Gone(first.id)]
        );
        assert!(known.is_empty());
        assert!(known.unheard(SSH, "Attic Mac._ssh._tcp.local.").is_empty());
    }

    #[test]
    fn two_desktops_of_one_machine_are_two() {
        let mut known = known();
        let one = only(known.heard(VNC, &heard("ana._rfb._tcp.local.", 5901)));
        let two = only(known.heard(VNC, &heard("leo._rfb._tcp.local.", 5902)));
        assert_ne!(one.id, two.id);
    }

    #[test]
    fn an_announcement_that_moved_to_another_machine_leaves_the_first() {
        let mut known = known();
        let first = only(known.heard(VNC, &heard("Attic._rfb._tcp.local.", 5900)));
        let mut moved = heard("Attic._rfb._tcp.local.", 5900);
        moved.host = "barn.local.".to_owned();
        let told = known.heard(VNC, &moved);
        assert_eq!(told[0], Told::Gone(first.id));
        assert!(matches!(&told[1], Told::Found(found) if found.id == "barn.local/Attic"));
    }

    #[test]
    fn a_name_may_hold_dots_and_underscores_and_nothing_that_hides() {
        assert_eq!(instance("My\\.Mac._rfb._tcp.local."), "My.Mac");
        assert_eq!(instance("a._b._rfb._tcp.local."), "a._b");
        assert_eq!(instance("Ana\u{202e}\u{7}\n._rfb._tcp.local."), "Ana");
        assert_eq!(instance("_rfb._tcp.local."), "");
        assert_eq!(instance(""), "");
    }

    #[test]
    fn a_host_that_would_change_the_address_is_left_out_of_it() {
        for host in [
            "a@b.local",
            "a/b.local",
            "a b",
            "-o.local",
            "",
            "a..b",
            "é.local",
        ] {
            let mut known = known();
            let mut odd = heard("Attic._rfb._tcp.local.", 5900);
            odd.host = host.to_owned();
            let found = only(known.heard(VNC, &odd));
            assert_eq!(addresses(&found), ["vnc://192.0.2.7:5900"], "{host:?}");
            odd.addresses.clear();
            assert!(
                super::Known::new(crate::usual())
                    .heard(VNC, &odd)
                    .is_empty()
            );
        }
        assert!(
            known()
                .heard(VNC, &heard("Attic._rfb._tcp.local.", 0))
                .is_empty()
        );
    }

    #[test]
    fn the_address_that_works_from_most_places_is_taken() {
        let of = |texts: &[&str]| {
            let addresses: Vec<IpAddr> = texts.iter().map(|text| text.parse().unwrap()).collect();
            best(&addresses).map(|address| address.to_string())
        };
        assert_eq!(
            of(&["127.0.0.1", "169.254.1.1", "2001:db8::1", "192.0.2.7"]).as_deref(),
            Some("192.0.2.7")
        );
        assert_eq!(
            of(&["169.254.1.1", "2001:db8::1"]).as_deref(),
            Some("2001:db8::1")
        );
        assert_eq!(of(&["fe80::1", "0.0.0.0", "224.0.0.1", "ff02::1"]), None);
    }

    #[test]
    fn a_flood_of_machines_is_held_back_and_told_once() {
        let mut known = known();
        for number in 0..MOST {
            only(known.heard(VNC, &heard(&format!("m{number}._rfb._tcp.local."), 5900)));
        }
        assert_eq!(
            known.heard(VNC, &heard("one more._rfb._tcp.local.", 5900)),
            [Told::TooMany]
        );
        assert!(
            known
                .heard(VNC, &heard("another._rfb._tcp.local.", 5900))
                .is_empty()
        );
        only(known.heard(SSH, &heard("m1._ssh._tcp.local.", 22)));
    }
}
