//! A `.remmina` file: one connection, as lines of `key=value` below `[remmina]`.

use std::collections::BTreeMap;

use guatiao::Value;

use super::{
    At, Error, Found, MAX_DEPTH, Taking, Tool, connection, host_name, is_key, is_loopback,
    is_secret, label, one_line, or_unnamed, port_of, shown,
};

/// The group of the lines that are read.
const GROUP: &str = "[remmina]";

pub(super) fn is_file(text: &str) -> bool {
    text.lines().any(|line| line.trim() == GROUP)
}

pub(super) fn read(text: &str, file: &str) -> Result<Found, Error> {
    let mut values = BTreeMap::new();
    let mut reading = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            reading = line == GROUP;
        } else if reading
            && !line.starts_with('#')
            && let Some((key, value)) = line.split_once('=')
        {
            values.insert(key.trim_end(), unescaped(value.trim_start()));
        }
    }
    let get = |key: &str| values.get(key).map_or("", String::as_str);

    let mut name = label(get("name"));
    if name.is_empty() {
        name = or_unnamed(label(file.strip_suffix(".remmina").unwrap_or(file)));
    }
    let at = At {
        name: &name,
        number: 1,
    };
    let mut taking = Taking::default();
    for (key, value) in &values {
        // A lone dot says that the password is in the system's store, not in this file.
        if is_secret(key) && !["", "."].contains(&value.as_str()) {
            taking.password(at, key);
        }
    }
    open(&mut taking, at, get);
    taking.done(Tool::Remmina)
}

fn open<'a>(taking: &mut Taking, at: At<'_>, get: impl Fn(&str) -> &'a str) {
    let protocol = get("protocol");
    let scheme = match protocol.to_ascii_uppercase().as_str() {
        "SSH" | "SFTP" => "ssh",
        "VNC" => "vnc",
        "RDP" => "rdp",
        "" => return taking.left(at, "protocol", "no protocol is saved"),
        _ => {
            let words = format!("the protocol {} is not taken over", shown(protocol));
            return taking.left_with(at, "protocol", words, protocol);
        }
    };
    let server = get("server").trim();
    if server.is_empty() {
        return taking.left(at, "server", "no server is saved");
    }
    let Some((host, port)) = split(server) else {
        return taking.left(at, "server", "it is no host and port");
    };
    // VNC counts a low number as a display, whose port is 5900 and up.
    let port = match port {
        Some(display) if scheme == "vnc" && display < 100 => Some(5900 + display),
        port => port,
    };
    let tunnel = ["ssh_tunnel_enabled", "ssh_enabled"]
        .iter()
        .any(|key| get(key) == "1");
    let behind = ["ssh_tunnel_loopback", "ssh_loopback"]
        .iter()
        .any(|key| get(key) == "1");
    if tunnel && (behind || is_loopback(host)) {
        let words = "it is reached through an SSH tunnel, which is not taken over";
        return taking.left(at, "ssh_tunnel_enabled", words);
    }

    let mut connection = connection(at.name.to_owned(), scheme);
    connection.address = Some(host.to_owned());
    connection.port = port;
    let username = match get("username") {
        "" if scheme == "ssh" => get("ssh_username"),
        username => username,
    };
    if !username.is_empty() {
        match one_line(username) {
            Some(username) => connection.username = Some(username.to_owned()),
            None => taking.left(at, "username", "it is no user name"),
        }
    }
    if scheme == "rdp" && !get("domain").is_empty() {
        match one_line(get("domain")) {
            Some(domain) => {
                let domain = Value::from(domain);
                connection.options.insert("domain".to_owned(), domain);
            }
            None => taking.left(at, "domain", "it is no domain"),
        }
    }
    let key = get("ssh_privatekey");
    if scheme == "ssh" && is_key(key) {
        taking.left(at, "ssh_privatekey", "keys are not taken over");
    } else if scheme == "ssh" && !key.is_empty() {
        match one_line(key) {
            Some(file) => {
                let file = Value::from(file);
                connection.options.insert("identity".to_owned(), file);
            }
            None => taking.left(at, "ssh_privatekey", "it is no file's name"),
        }
    }
    if tunnel {
        let words = "it goes through an SSH tunnel, which is not taken over";
        taking.left(at, "ssh_tunnel_enabled", words);
    }
    let folders = get("group").split('/').map(label);
    let folders: Vec<_> = folders.filter(|name| !name.is_empty()).collect();
    if folders.len() > MAX_DEPTH {
        taking.left(at, "group", "it names too many folders inside one another");
    } else {
        for folder in folders {
            connection.parent = Some(taking.folder(folder, connection.parent.take(), None));
        }
    }
    taking.connection(connection);
}

/// `host`, `host:port`, `[v6]:port` or an IPv6 address alone.
fn split(server: &str) -> Option<(&str, Option<u16>)> {
    let (host, port) = if let Some(rest) = server.strip_prefix('[') {
        let (host, rest) = rest.split_once(']')?;
        let port = match rest {
            "" => "",
            rest => rest.strip_prefix(':')?,
        };
        (host, port)
    } else {
        match server.split_once(':') {
            Some((host, port)) if !port.contains(':') => (host, port),
            _ => (server, ""),
        }
    };
    Some((host_name(host)?, port_of(port).ok()?))
}

/// A value with its escapes read: `\s`, `\t`, `\n`, `\r` and `\\`.
fn unescaped(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(one) = chars.next() {
        if one != '\\' {
            out.push(one);
            continue;
        }
        match chars.next() {
            Some('s') => out.push(' '),
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('\\') => out.push('\\'),
            Some(other) => out.extend(['\\', other]),
            None => out.push('\\'),
        }
    }
    out
}
