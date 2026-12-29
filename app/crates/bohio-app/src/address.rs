//! Where a node is.

use bohio_app_collection::{Typed, fragment, fragment_of};
use bohio_client::dial::Endpoint;
use bohio_proto::gateway::is_id;

use crate::here;

/// The port Bohío's documentation and example configuration listen on.
const PORT: u16 = 7620;

/// The carriers a person's address may name. `stdio` runs a program and `serial` and `pipe` open a device of this
/// machine, which an address that came from somebody else must not do.
const CARRIERS: [&str; 4] = ["tcp", "ws", "wss", "webtransport"];

/// `text` as the address of a node and, when a `#` follows that, the id of the machine that node leads to.
pub(crate) fn behind(text: &str) -> Result<(String, Option<String>), String> {
    let text = text.trim();
    let machine = fragment_of(text)?;
    if machine.as_deref().is_some_and(|machine| !is_id(machine)) {
        return Err("the address names no machine after its #".to_owned());
    }
    let node = text.split_once('#').map_or(text, |(node, _)| node);
    Ok((node.to_owned(), machine))
}

/// The address of the machine `id` that the node at `node` leads to.
pub(crate) fn leading(node: &str, id: &str) -> Result<String, String> {
    Ok(format!("{node}{}", fragment(id)?))
}

/// The endpoint of the node `text` names. A name is resolved here, so this can wait for the network.
pub(crate) fn endpoint(text: &str) -> Result<Endpoint, String> {
    if behind(text)?.1.is_some() {
        return Err("only the node before it leads to that machine".to_owned());
    }
    let full = full(text)?;
    Endpoint::parse(&full).map_err(|error| format!("{} cannot be reached: {error}", text.trim()))
}

/// Whether `text` reads as an address, without touching the network.
pub(crate) fn check(text: &str) -> Result<(), String> {
    full(text).map(drop)
}

/// The protocol `text` names when that is one this program opens itself.
pub(crate) fn own_scheme(text: &str) -> Option<String> {
    let (scheme, _) = text.trim().split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    here::opens(&scheme).then_some(scheme)
}

/// Where a machine takes TCP connections.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Place {
    /// Its name or its IP address, without brackets.
    pub(crate) host: String,
    pub(crate) port: u16,
}

/// Where what `text` names takes TCP connections, without touching the network.
///
/// # Errors
///
/// Why it takes none, for a person.
pub(crate) fn place(text: &str) -> Result<Place, String> {
    let (host, port, usual) = match own_scheme(text) {
        Some(scheme) => {
            let typed = Typed::read(text)?;
            let host = typed.address.unwrap_or_default();
            (host, typed.port, here::tcp_port(&scheme))
        }
        None => {
            if behind(text)?.1.is_some() {
                return Err("only the machine that leads to it can tell".to_owned());
            }
            let (carrier, host, port, _) = split(text)?;
            let usual = match carrier.as_str() {
                "tcp" => Some(PORT),
                "ws" => Some(80),
                "wss" => Some(443),
                _ => None,
            };
            (host, port, usual)
        }
    };
    let usual = usual.ok_or("only opening it tells whether it answers")?;
    let port = port.unwrap_or(usual);
    Ok(Place { host, port })
}

/// `text` as its carrier, its host without brackets, the port when it names one, and its path.
pub(crate) fn split(text: &str) -> Result<(String, String, Option<u16>, String), String> {
    check(text)?;
    let text = text.trim();
    let (text, machine) = text.split_at(text.find('#').unwrap_or(text.len()));
    let (carrier, rest) = text.split_once("://").unwrap_or(("tcp", text));
    let (host, path) = match rest.find('/') {
        Some(at) => rest.split_at(at),
        None => (rest, ""),
    };
    let (host, port) = match host.strip_prefix('[').and_then(|host| host.split_once(']')) {
        Some((host, port)) => (host, port.strip_prefix(':')),
        None if host.matches(':').count() == 1 => {
            let (host, port) = host.split_once(':').unwrap_or((host, ""));
            (host, Some(port))
        }
        None => (host, None),
    };
    let port = port
        .map(|port| port.parse().map_err(|_| format!("{port} is not a port")))
        .transpose()?;
    let path = format!("{path}{machine}");
    Ok((carrier.to_owned(), host.to_owned(), port, path))
}

/// The address of what [`split`] took apart.
pub(crate) fn join(carrier: &str, host: &str, port: Option<u16>, path: &str) -> String {
    let host = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_owned()
    };
    let port = port.map_or_else(String::new, |port| format!(":{port}"));
    format!("{carrier}://{host}{port}{path}")
}

/// `text` with its carrier and port, and always the same for one machine behind a node.
pub(crate) fn full(text: &str) -> Result<String, String> {
    match behind(text)? {
        (node, Some(machine)) => leading(&full_node(&node)?, &machine),
        (node, None) => full_node(&node),
    }
}

fn full_node(text: &str) -> Result<String, String> {
    let (carrier, rest) = text.split_once("://").unwrap_or(("tcp", text));
    if !CARRIERS.contains(&carrier) {
        let known: Vec<_> = CARRIERS.into_iter().chain(here::schemes()).collect();
        let known = known.join(", ");
        return Err(format!("{carrier}:// is not one of {known}"));
    }
    let (host, path) = match rest.find('/') {
        Some(at) => rest.split_at(at),
        None => (rest, ""),
    };
    if host.is_empty() || host.starts_with(':') {
        return Err("the address names no host".to_owned());
    }
    let path = if carrier == "tcp" { "" } else { path };
    // A web address has a port by its scheme.
    let own_port = matches!(carrier, "ws" | "wss");
    let colons = host.matches(':').count();
    let bracketed = host.starts_with('[');
    let has_port = if bracketed {
        !host.ends_with(']')
    } else {
        colons == 1
    };
    let host = if !bracketed && colons > 1 {
        format!("[{host}]")
    } else {
        host.to_owned()
    };
    Ok(if has_port || own_port {
        format!("{carrier}://{host}{path}")
    } else {
        format!("{carrier}://{host}:{PORT}{path}")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_is_where_tcp_connections_are_taken() {
        for (text, host, port) in [
            ("node", "node", 7620),
            ("node:9", "node", 9),
            ("ws://node/bohio", "node", 80),
            ("wss://node", "node", 443),
            ("ssh://node", "node", 22),
            ("ssh://[fd00::7]", "fd00::7", 22),
            ("ssh://[fd00::7]:2222", "fd00::7", 2222),
            ("[fd00::7]:9", "fd00::7", 9),
            ("vnc+pve://pve/node/100", "pve", 8006),
        ] {
            let host = host.to_owned();
            assert_eq!(place(text), Ok(Place { host, port }), "{text}");
        }
        for text in [
            "webtransport://node",
            "ipmi://node",
            "adb://R5CT",
            "serial://COM3",
            "node#attic",
        ] {
            assert!(place(text).is_err(), "{text}");
        }
    }

    #[test]
    fn a_machine_behind_a_node_is_not_taken_for_the_node() {
        let both = |node: &str, machine: &str| Ok((node.to_owned(), Some(machine.to_owned())));
        assert_eq!(behind("node:9#a/b%23c"), both("node:9", "a/b#c"));
        assert_eq!(behind("node"), Ok(("node".to_owned(), None)));
        for wrong in ["node#", "node#%0a", "node#%zz"] {
            assert!(full(wrong).is_err(), "{wrong}");
        }
        assert!(endpoint("tcp://127.0.0.1:9#attic").is_err());
        let (_, _, port, path) = split("ws://node:81/a#b/c").unwrap();
        assert_eq!((port, path.as_str()), (Some(81), "/a#b/c"));
    }

    #[test]
    fn an_address_gets_the_carrier_and_port_it_lacks() {
        for (text, wanted) in [
            ("node", "tcp://node:7620"),
            (" node.example.net:22 ", "tcp://node.example.net:22"),
            ("10.0.0.1/", "tcp://10.0.0.1:7620"),
            ("fe80::1", "tcp://[fe80::1]:7620"),
            ("[fe80::1]", "tcp://[fe80::1]:7620"),
            ("[fe80::1]:9", "tcp://[fe80::1]:9"),
            ("ws://node/bohio", "ws://node/bohio"),
            ("wss://node:443/a/b", "wss://node:443/a/b"),
            ("webtransport://node", "webtransport://node:7620"),
            ("node#attic", "tcp://node:7620#attic"),
            ("ws://node/a#b%2Fc", "ws://node/a#b/c"),
            ("ws://node/a#b/c", "ws://node/a#b/c"),
        ] {
            assert_eq!(full(text).as_deref(), Ok(wanted), "{text}");
        }
    }

    #[test]
    fn an_address_that_would_run_or_open_something_here_is_refused() {
        for text in [
            "stdio://sh -c x",
            "serial://COM3",
            "pipe://bohio",
            "file:///a",
        ] {
            assert!(endpoint(text).unwrap_err().contains("is not one of"));
        }
        for text in ["", "  ", "tcp://", ":7620", "ws:///path"] {
            assert!(endpoint(text).unwrap_err().contains("no host"), "{text:?}");
        }
    }
}
