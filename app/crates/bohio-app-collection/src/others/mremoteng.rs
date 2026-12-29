//! mRemoteNG's `confCons.xml`: a tree of `Node`s, containers and the connections in them.
//!
//! The file is read as a stream, so nothing in it is followed by recursion and no entity of a DTD is expanded.

use std::collections::BTreeMap;

use guatiao::Value;
use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, XmlVersion};

use super::{
    At, Error, Found, MAX_DEPTH, Taking, Tool, connection, host_name, is_loopback, is_secret,
    label, one_line, or_unnamed, port_of, shown,
};

/// The most elements inside one another: the folders, the root, and a connection with what it may hold.
const MAX_NESTING: usize = MAX_DEPTH + 4;
/// The most characters of the names a leftover gives an entry by.
const MAX_PATH: usize = 512;

/// The attributes that are read, beside those that hold a password.
const READ: [&str; 14] = [
    "Name",
    "Type",
    "Hostname",
    "Protocol",
    "Port",
    "Username",
    "Domain",
    "InheritUsername",
    "InheritDomain",
    "InheritPort",
    "InheritProtocol",
    "SSHTunnelConnectionName",
    "RDGatewayUsageMethod",
    "FullFileEncryption",
];

/// The attributes of an element.
#[derive(Default)]
struct Node {
    values: BTreeMap<&'static str, String>,
    /// The names of the passwords that are saved in it.
    secrets: Vec<String>,
    /// An attribute does not read.
    broken: bool,
}

impl Node {
    fn of(element: &BytesStart<'_>) -> Self {
        let mut node = Self::default();
        // Telling one name from another again would take time by the square of their number.
        for attribute in element.attributes().with_checks(false) {
            let Ok(attribute) = attribute else {
                node.broken = true;
                break;
            };
            let name = attribute.key.0;
            if is_secret(name) {
                if !attribute.value.is_empty() {
                    node.secrets.push(name.to_owned());
                }
            } else if let Some(read) = READ.into_iter().find(|read| *read == name) {
                match attribute.normalized_value(XmlVersion::Implicit1_0) {
                    Ok(value) => drop(node.values.insert(read, value.into_owned())),
                    Err(_) => node.broken = true,
                }
            }
        }
        node
    }

    fn get(&self, name: &str) -> &str {
        self.values.get(name).map_or("", String::as_str)
    }

    fn is(&self, name: &str) -> bool {
        self.get(name).eq_ignore_ascii_case("true")
    }
}

/// What a node has that the nodes in it can take from it. Each is one line of a bounded length, or empty.
#[derive(Clone, Default)]
struct Passed {
    username: String,
    domain: String,
    port: String,
    protocol: String,
}

/// An element that holds nodes.
#[derive(Clone, Default)]
struct Inside {
    /// The folder its nodes are in.
    folder: Option<String>,
    /// The names of the folders, joined by `/`.
    path: String,
    /// What a node can inherit; the file itself has nothing.
    passed: Option<Passed>,
    /// A folder around states a user name, which a connection without one must not get.
    named: bool,
}

#[derive(Default)]
struct Reading {
    taking: Taking,
    /// How many nodes there were.
    number: usize,
}

pub(super) fn read(text: &str) -> Result<Found, Error> {
    let mut reader = Reader::from_str(text);
    reader.config_mut().expand_empty_elements = true;
    let mut reading = Reading::default();
    // What each open element holds nodes as, when it does.
    let mut open: Vec<Option<Inside>> = Vec::new();
    let mut rooted = false;
    loop {
        let event = reader.read_event();
        // What is no XML before the file's own element is nobody's file; after it, this one's and damaged.
        let damaged = |at: u64| {
            if !rooted {
                return Error::Unknown;
            }
            let at = usize::try_from(at).unwrap_or(usize::MAX);
            let before = &text.as_bytes()[..at.min(text.len())];
            let line = before.iter().filter(|byte| **byte == b'\n').count() + 1;
            Error::Damaged { line }
        };
        match event {
            Err(_) => return Err(damaged(reader.error_position())),
            Ok(Event::DocType(_)) => return Err(damaged(reader.buffer_position())),
            Ok(Event::Start(element)) if open.is_empty() => {
                if rooted {
                    return Err(damaged(reader.buffer_position()));
                }
                if element.local_name().as_ref() != "Connections" {
                    return Err(Error::Unknown);
                }
                if Node::of(&element).is("FullFileEncryption") {
                    return Err(Error::Encrypted);
                }
                rooted = true;
                open.push(Some(Inside::default()));
            }
            Ok(Event::Start(element)) => {
                if open.len() >= MAX_NESTING {
                    return Err(Error::TooDeep);
                }
                let around = open.last().and_then(Option::as_ref);
                let inside = match around {
                    Some(around) if element.local_name().as_ref() == "Node" => {
                        reading.node(around, &Node::of(&element))
                    }
                    _ => None,
                };
                reading.taking.room()?;
                open.push(inside);
            }
            Ok(Event::End(_)) => drop(open.pop()),
            Ok(Event::Eof) => {
                if !rooted || !open.is_empty() {
                    return Err(damaged(reader.buffer_position()));
                }
                return reading.taking.done(Tool::MRemoteNg);
            }
            Ok(_) => {}
        }
    }
}

impl Reading {
    /// Reads one node, and answers what it holds nodes as.
    fn node(&mut self, around: &Inside, node: &Node) -> Option<Inside> {
        self.number += 1;
        let folder = node.get("Type").eq_ignore_ascii_case("Container");
        let mut name = label(node.get("Name"));
        if name.is_empty() {
            name = label(node.get("Hostname"));
        }
        if name.is_empty() && folder {
            name = "Folder".to_owned();
        }
        let name = or_unnamed(name);
        let mut path = around.path.clone();
        if !path.is_empty() {
            path.push('/');
        }
        path.push_str(&name);
        if let Some((end, _)) = path.char_indices().nth(MAX_PATH) {
            path.truncate(end);
        }
        let at = At {
            name: &path,
            number: self.number,
        };
        for secret in &node.secrets {
            self.taking.password(at, secret);
        }
        if node.broken {
            self.taking.left(at, "", "it does not read");
            // What is in it is read all the same, as if it were where this one is.
            return Some(around.clone());
        }
        let own = |name: &str, inherit: &str, passed: fn(&Passed) -> &String| {
            let inherited = around.passed.as_ref().filter(|_| node.is(inherit));
            inherited.map_or_else(|| node.get(name), |passed_on| passed(passed_on))
        };
        let username = own("Username", "InheritUsername", |passed| &passed.username);
        let domain = own("Domain", "InheritDomain", |passed| &passed.domain);
        let port = own("Port", "InheritPort", |passed| &passed.port);
        let protocol = own("Protocol", "InheritProtocol", |passed| &passed.protocol);

        if folder {
            let stated = one_line(username);
            if stated.is_none() && !username.is_empty() {
                self.taking.left(at, "Username", "it is no user name");
            }
            let passed = Passed {
                username: stated.unwrap_or_default().to_owned(),
                domain: one_line(domain).unwrap_or_default().to_owned(),
                port: one_line(port).unwrap_or_default().to_owned(),
                protocol: one_line(protocol).unwrap_or_default().to_owned(),
            };
            let stated = stated
                .map(str::to_owned)
                .or_else(|| around.named.then(String::new));
            let named = around.named || !passed.username.is_empty();
            let id = self.taking.folder(name, around.folder.clone(), stated);
            return Some(Inside {
                folder: Some(id),
                path,
                passed: Some(passed),
                named,
            });
        }
        if !["", "Connection"]
            .iter()
            .any(|kind| node.get("Type").eq_ignore_ascii_case(kind))
        {
            let words = "it is neither a folder nor a connection";
            self.taking.left_with(at, "Type", words, node.get("Type"));
            return None;
        }
        self.connection(at, around, node, name, [protocol, port, username, domain]);
        None
    }

    fn connection(
        &mut self,
        at: At<'_>,
        around: &Inside,
        node: &Node,
        name: String,
        [protocol, port, username, domain]: [&str; 4],
    ) {
        let spelled: String = protocol
            .chars()
            .filter(|one| !one.is_whitespace())
            .map(|one| one.to_ascii_lowercase())
            .collect();
        let scheme = match spelled.as_str() {
            "ssh" | "ssh1" | "ssh2" | "sshversion1" | "sshversion2" => "ssh",
            "rdp" => "rdp",
            "vnc" => "vnc",
            "telnet" => "telnet",
            "raw" | "rawsocket" => "socket",
            "" => return self.taking.left(at, "Protocol", "no protocol is saved"),
            _ => {
                let words = format!("the protocol {} is not taken over", shown(protocol));
                return self.taking.left_with(at, "Protocol", words, protocol);
            }
        };
        let host = node.get("Hostname").trim();
        if host.is_empty() {
            return self.taking.left(at, "Hostname", "no host is saved");
        }
        let Some(host) = host_name(host) else {
            return self.taking.left(at, "Hostname", "it is no host name");
        };
        let tunnel = !node.get("SSHTunnelConnectionName").is_empty();
        if tunnel && is_loopback(host) {
            let words = "it is reached through an SSH tunnel, which is not taken over";
            return self.taking.left(at, "SSHTunnelConnectionName", words);
        }
        let Ok(port) = port_of(port) else {
            return self.taking.left(at, "Port", "it is no port");
        };
        let mut connection = connection(name, scheme);
        connection.address = Some(host.to_owned());
        connection.port = port;
        connection.parent.clone_from(&around.folder);
        let account = !["telnet", "socket"].contains(&scheme);
        if username.is_empty() {
            connection.username = (account && around.named).then(String::new);
        } else if !account {
            let words = "no user name is sent this way: the machine asks for it";
            self.taking.left(at, "Username", words);
        } else if let Some(username) = one_line(username) {
            connection.username = Some(username.to_owned());
        } else {
            self.taking.left(at, "Username", "it is no user name");
        }
        if tunnel {
            let words = "it goes through an SSH tunnel, which is not taken over";
            self.taking.left(at, "SSHTunnelConnectionName", words);
        }
        if scheme == "rdp" {
            match one_line(domain) {
                Some(domain) => {
                    let domain = Value::from(domain);
                    connection.options.insert("domain".to_owned(), domain);
                }
                None if domain.is_empty() => {}
                None => self.taking.left(at, "Domain", "it is no domain"),
            }
            let gateway = node.get("RDGatewayUsageMethod");
            if !gateway.is_empty() && !gateway.eq_ignore_ascii_case("Never") {
                let words = "it goes through a gateway, which is not taken over";
                self.taking.left(at, "RDGatewayUsageMethod", words);
            }
        }
        self.taking.connection(connection);
    }
}
