//! PuTTY's sessions: from a `.reg` export, the registry, or the files PuTTY writes where there is no registry.

use std::collections::BTreeMap;

use guatiao::Value;

use super::{
    At, Error, Found, Taking, Tool, connection, eight_bits, host_name, is_key, is_secret, label,
    one_line, or_unnamed, shown,
};
use crate::record::Connection;

/// The settings that are read. One of them written another way than as a text or a number is told.
const READ: [&str; 14] = [
    "HostName",
    "PortNumber",
    "Protocol",
    "UserName",
    "SerialLine",
    "SerialSpeed",
    "SerialDataBits",
    "SerialParity",
    "SerialStopHalfbits",
    "SerialFlowControl",
    "PublicKeyFile",
    "ProxyMethod",
    "PortForwardings",
    "RemoteCommand",
];

/// A value of a session.
enum Stored {
    Text(String),
    Number(u32),
    /// Bytes, a list, or a line that does not read.
    Other,
}

type Values = BTreeMap<String, Stored>;

/// A serial setting: PuTTY's name, the provider's, the value of a number of PuTTY's, and why there is none.
type Line = (
    &'static str,
    &'static str,
    fn(u32) -> Option<Value>,
    &'static str,
);

const LINE: [Line; 5] = [
    (
        "SerialSpeed",
        "baud_rate",
        |speed| (speed > 0).then(|| i64::from(speed).into()),
        "it is no speed",
    ),
    (
        "SerialDataBits",
        "data_bits",
        |bits| (5..=8).contains(&bits).then(|| i64::from(bits).into()),
        "a line has 5 to 8 data bits",
    ),
    (
        "SerialParity",
        "parity",
        |parity| pick(&["none", "odd", "even"], parity),
        "only no, odd and even parity are opened",
    ),
    (
        "SerialStopHalfbits",
        "stop_bits",
        |halves| match halves {
            2 => Some(1_i64.into()),
            4 => Some(2_i64.into()),
            _ => None,
        },
        "only 1 and 2 stop bits are opened",
    ),
    (
        "SerialFlowControl",
        "flow_control",
        |flow| pick(&["none", "software", "hardware"], flow),
        "only no, XON/XOFF and RTS/CTS flow control are opened",
    ),
];

fn pick(names: &[&str], number: u32) -> Option<Value> {
    let name = names.get(usize::try_from(number).ok()?)?;
    Some((*name).into())
}

pub(super) fn is_export(text: &str) -> bool {
    ["Windows Registry Editor", "REGEDIT4", "[HKEY_"]
        .iter()
        .any(|start| text.starts_with(start))
}

/// Reads what regedit exports.
pub(super) fn export(text: &str) -> Result<Found, Error> {
    let mut reading = Reading::default();
    let mut current: Option<(&str, Values)> = None;
    for line in text.lines() {
        let line = line.trim();
        // Every line that opens a key ends the one before, also one that is damaged.
        if let Some(header) = line.strip_prefix('[') {
            if let Some((name, values)) = current.take() {
                reading.session(name, &values)?;
            }
            match header.strip_suffix(']') {
                Some(key) => current = session_of(key).map(|name| (name, Values::new())),
                None => {
                    if let Some(name) = session_of(header) {
                        reading.unreadable(name)?;
                    }
                }
            }
        } else if let Some((_, values)) = &mut current
            && let Some((name, value)) = value_of(line)
        {
            values.insert(name, value);
        }
    }
    if let Some((name, values)) = current {
        reading.session(name, &values)?;
    }
    reading.taking.done(Tool::Putty)
}

/// The name, still %-encoded, when `key` is that of one session.
fn session_of(key: &str) -> Option<&str> {
    let (rest, name) = key.rsplit_once('\\')?;
    let (_, parent) = rest.rsplit_once('\\')?;
    let is = !key.starts_with('-') && parent.eq_ignore_ascii_case("Sessions") && !name.is_empty();
    is.then_some(name)
}

/// `"Name"="text"` or `"Name"=dword:0000001f`. The lines that go on from a `hex:` one say nothing.
fn value_of(line: &str) -> Option<(String, Stored)> {
    let (name, rest) = quoted(line.strip_prefix('"')?)?;
    let rest = rest.strip_prefix('=')?;
    if rest == "-" {
        return None;
    }
    let stored = if let Some(rest) = rest.strip_prefix('"') {
        match quoted(rest) {
            Some((text, "")) => Stored::Text(text),
            _ => Stored::Other,
        }
    } else {
        rest.strip_prefix("dword:")
            .and_then(|hex| u32::from_str_radix(hex, 16).ok())
            .map_or(Stored::Other, Stored::Number)
    };
    Some((name, stored))
}

/// The text up to the closing quote, `\\` and `\"` read, and what follows the quote.
fn quoted(text: &str) -> Option<(String, &str)> {
    let mut out = String::new();
    let mut chars = text.char_indices();
    while let Some((at, one)) = chars.next() {
        match one {
            '"' => return Some((out, &text[at + 1..])),
            '\\' => out.push(chars.next()?.1),
            _ => out.push(one),
        }
    }
    None
}

/// A session's name, of which PuTTY writes some bytes as `%20`.
fn decoded(name: &str) -> String {
    let mut bytes = Vec::with_capacity(name.len());
    let mut rest = name.as_bytes();
    while let [first, after @ ..] = rest {
        let hex = |digit: &u8| char::from(*digit).to_digit(16);
        if *first == b'%'
            && let [high, low, after @ ..] = after
            && let (Some(high), Some(low)) = (hex(high), hex(low))
        {
            bytes.push(u8::try_from(high * 16 + low).unwrap_or(b'?'));
            rest = after;
        } else {
            bytes.push(*first);
            rest = after;
        }
    }
    or_unnamed(label(&eight_bits(&bytes)))
}

#[derive(Default)]
struct Reading {
    taking: Taking,
    /// How many sessions there were.
    number: usize,
}

impl Reading {
    fn unreadable(&mut self, raw: &str) -> Result<(), Error> {
        self.number += 1;
        let name = decoded(raw);
        let at = At {
            name: &name,
            number: self.number,
        };
        self.taking.left(at, "", "it does not read");
        self.taking.room()
    }

    fn session(&mut self, raw: &str, values: &Values) -> Result<(), Error> {
        let name = decoded(raw);
        // What a new session starts from, and no session itself.
        if name == "Default Settings" {
            return Ok(());
        }
        self.number += 1;
        let at = At {
            name: &name,
            number: self.number,
        };
        for (field, value) in values {
            if is_secret(field) && !matches!(value, Stored::Text(text) if text.is_empty()) {
                self.taking.password(at, field);
            } else if READ.contains(&field.as_str()) && matches!(value, Stored::Other) {
                self.taking
                    .left(at, field, "it is written in a way that is not read");
            }
        }
        match values.get("Protocol") {
            Some(Stored::Other) => {}
            _ => self.open(at, values),
        }
        self.taking.room()
    }

    fn open(&mut self, at: At<'_>, values: &Values) {
        let protocol = text(values, "Protocol").to_ascii_lowercase();
        let scheme = match protocol.as_str() {
            "" | "ssh" => "ssh",
            "telnet" => "telnet",
            "raw" => "socket",
            "serial" => return self.serial(at, values),
            other => {
                let words = format!("the protocol {} is not taken over", shown(other));
                return self.taking.left_with(at, "Protocol", words, other);
            }
        };
        self.network(at, values, scheme);
    }

    fn serial(&mut self, at: At<'_>, values: &Values) {
        let line = one_line(text(values, "SerialLine").trim());
        let Some(line) = line.filter(|line| !line.contains(['?', '#'])) else {
            return self
                .taking
                .left(at, "SerialLine", "no serial line is saved");
        };
        let mut connection = connection(at.name.to_owned(), "serial");
        if line.starts_with('/') {
            connection.path = Some(line.to_owned());
        } else {
            connection.address = Some(line.to_owned());
        }
        for (field, setting, value, words) in LINE {
            let Some(number) = number(values, field) else {
                continue;
            };
            match number.and_then(value) {
                Some(value) => drop(connection.options.insert(setting.to_owned(), value)),
                None => self.taking.left(at, field, words),
            }
        }
        self.taking.connection(connection);
    }

    fn network(&mut self, at: At<'_>, values: &Values, scheme: &str) {
        let written = text(values, "HostName").trim();
        if written.is_empty() {
            return self.taking.left(at, "HostName", "no host is saved");
        }
        let (mut user, host) = match written.rsplit_once('@') {
            Some((user, host)) => (user, host),
            None => (text(values, "UserName"), written),
        };
        if written.contains('@')
            && let Some((name, _)) = user.split_once(':')
        {
            self.taking.password(at, "HostName");
            user = name;
        }
        let Some(host) = host_name(without_port(host)) else {
            return self.taking.left(at, "HostName", "it is no host name");
        };
        let mut connection = connection(at.name.to_owned(), scheme);
        connection.address = Some(host.to_owned());
        match number(values, "PortNumber")
            .map(|port| port.and_then(|port| u16::try_from(port).ok()))
        {
            Some(Some(port)) => connection.port = Some(port).filter(|port| *port != 0),
            Some(None) => return self.taking.left(at, "PortNumber", "it is no port"),
            None => {}
        }
        if scheme == "ssh" {
            self.ssh(at, values, &mut connection, user);
        } else if !user.is_empty() {
            let words = "no user name is sent this way: the machine asks for it";
            self.taking.left(at, "UserName", words);
        }
        if number(values, "ProxyMethod").is_some_and(|method| method != Some(0)) {
            let words = "it goes through a proxy, which is not taken over";
            self.taking.left(at, "ProxyMethod", words);
        }
        self.taking.connection(connection);
    }

    fn ssh(&mut self, at: At<'_>, values: &Values, connection: &mut Connection, user: &str) {
        if !user.is_empty() {
            match one_line(user) {
                Some(user) => connection.username = Some(user.to_owned()),
                None => self.taking.left(at, "UserName", "it is no user name"),
            }
        }
        let key = text(values, "PublicKeyFile");
        if is_key(key) {
            self.taking
                .left(at, "PublicKeyFile", "keys are not taken over");
        } else if !key.is_empty() {
            match one_line(key) {
                Some(file) => {
                    let file = Value::from(file);
                    connection.options.insert("identity".to_owned(), file);
                }
                None => self
                    .taking
                    .left(at, "PublicKeyFile", "it is no file's name"),
            }
        }
        if !text(values, "PortForwardings").is_empty() {
            let words = "port forwardings are not taken over";
            self.taking.left(at, "PortForwardings", words);
        }
        if !text(values, "RemoteCommand").is_empty() {
            let words = "a command to run at the start is not taken over";
            self.taking.left(at, "RemoteCommand", words);
        }
    }
}

/// The text of `name`; empty when it is not there or is no text.
fn text<'a>(values: &'a Values, name: &str) -> &'a str {
    match values.get(name) {
        Some(Stored::Text(text)) => text,
        _ => "",
    }
}

/// The number of `name`, `Some(None)` for a text that is none. One that is neither is told already.
fn number(values: &Values, name: &str) -> Option<Option<u32>> {
    match values.get(name)? {
        Stored::Number(number) => Some(Some(*number)),
        Stored::Text(text) => Some(text.trim().parse().ok()),
        Stored::Other => None,
    }
}

/// `host` without a `:port` behind it, which PuTTY passes over too.
fn without_port(host: &str) -> &str {
    if host.starts_with('[')
        && let Some(end) = host.find(']')
    {
        return &host[..=end];
    }
    match host.split_once(':') {
        Some((name, rest)) if !rest.contains(':') => name,
        _ => host,
    }
}

#[cfg(windows)]
pub(super) fn here() -> Result<Found, Error> {
    registry(r"Software\SimonTatham\PuTTY\Sessions")
}

/// The sessions PuTTY keeps as keys below `path` in this user's part of the registry.
#[cfg(windows)]
fn registry(path: &str) -> Result<Found, Error> {
    use windows_registry::{CURRENT_USER, Type, Value as Held};

    /// `HRESULT_FROM_WIN32(ERROR_FILE_NOT_FOUND)`.
    const NOT_THERE: u32 = 0x8007_0002;

    fn stored(value: Held) -> Stored {
        match value.ty() {
            Type::String | Type::ExpandString => {
                String::try_from(value).map_or(Stored::Other, Stored::Text)
            }
            Type::U32 => u32::try_from(value).map_or(Stored::Other, Stored::Number),
            _ => Stored::Other,
        }
    }

    let mut reading = Reading::default();
    let sessions = match CURRENT_USER.open(path) {
        Ok(sessions) => sessions,
        Err(error) if error.code().0.cast_unsigned() == NOT_THERE => {
            return reading.taking.done(Tool::Putty);
        }
        Err(error) => return Err(std::io::Error::from(error).into()),
    };
    for name in sessions.keys().map_err(std::io::Error::from)? {
        let values = sessions.open(&name).and_then(|session| {
            let values = session.values()?;
            Ok(values
                .map(|(name, value)| (name, stored(value)))
                .collect::<Values>())
        });
        match values {
            Ok(values) => reading.session(&name, &values)?,
            Err(_) => reading.unreadable(&name)?,
        }
    }
    reading.taking.done(Tool::Putty)
}

#[cfg(not(windows))]
pub(super) fn here() -> Result<Found, Error> {
    match std::env::home_dir() {
        Some(home) => folder(&home.join(".putty").join("sessions")),
        None => Reading::default().taking.done(Tool::Putty),
    }
}

/// The sessions PuTTY keeps as files of `Key=value` lines in `folder`, each named for its session.
#[cfg(any(not(windows), test))]
fn folder(folder: &std::path::Path) -> Result<Found, Error> {
    use std::io::Read;

    /// The largest file of one session that is read, in bytes.
    const MOST: u64 = 64 * 1024;

    let mut reading = Reading::default();
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return reading.taking.done(Tool::Putty);
        }
        Err(error) => return Err(error.into()),
    };
    let mut files = Vec::new();
    for entry in entries {
        files.push(entry?.path());
        if files.len() > super::MAX_RECORDS {
            return Err(Error::TooMany);
        }
    }
    files.sort();
    for file in files.iter().filter(|file| file.is_file()) {
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        let mut bytes = Vec::new();
        let read =
            std::fs::File::open(file).and_then(|file| file.take(MOST + 1).read_to_end(&mut bytes));
        if read.is_err() || bytes.len() as u64 > MOST {
            reading.unreadable(&name)?;
            continue;
        }
        let values = eight_bits(&bytes)
            .lines()
            .filter_map(|line| line.split_once('='))
            .map(|(name, value)| (name.to_owned(), Stored::Text(value.to_owned())))
            .collect();
        reading.session(&name, &values)?;
    }
    reading.taking.done(Tool::Putty)
}

#[cfg(test)]
mod tests {
    use guatiao::ToValue;
    use guatiao_serde::Presentation;
    use guatiao_serde::text::json;

    use super::*;
    use crate::record::Record;

    fn texts(values: &[(&str, &str)]) -> Values {
        values
            .iter()
            .map(|(name, value)| ((*name).to_owned(), Stored::Text((*value).to_owned())))
            .collect()
    }

    fn connections(found: &Found) -> Vec<&Connection> {
        found
            .records
            .iter()
            .filter_map(|record| match record {
                Record::Connection(connection) => Some(connection),
                _ => None,
            })
            .collect()
    }

    /// As the registry gives them: numbers as numbers, the names still %-encoded.
    #[test]
    fn what_the_registry_holds_is_read() {
        let mut values = texts(&[
            ("HostName", "attic"),
            ("Protocol", "ssh"),
            ("ProxyPassword", "hunter2"),
        ]);
        values.insert("PortNumber".to_owned(), Stored::Number(2222));
        let mut reading = Reading::default();
        reading.session("Default%20Settings", &values).unwrap();
        reading.session("the%20attic", &values).unwrap();
        let found = reading.taking.done(Tool::Putty).unwrap();
        let [one] = connections(&found)[..] else {
            panic!("{found:?}");
        };
        assert_eq!(one.name, "the attic");
        assert_eq!(one.port, Some(2222));
        let [left] = &found.leftovers[..] else {
            panic!("{found:?}");
        };
        assert_eq!((left.field.as_str(), left.entry), ("ProxyPassword", 1));
        assert!(
            !json::to_string_pretty(&found.to_value().unwrap(), Presentation::new())
                .unwrap()
                .contains("hunter2")
        );
    }

    #[test]
    fn sessions_kept_as_files_are_read() {
        let home = tempfile::tempdir().expect("a folder");
        let none = folder(&home.path().join("sessions")).expect("none is no mistake");
        assert!(none.records.is_empty() && none.leftovers.is_empty());
        let write = |name: &str, text: &str| {
            std::fs::write(home.path().join(name), text).expect("written");
        };
        write(
            "b%20line",
            "Protocol=serial\nSerialLine=/dev/ttyUSB0\nSerialSpeed=9600\n",
        );
        write("a", "HostName=me@attic\nPortNumber=22\nProtocol=ssh\n");
        write("c", &"x".repeat(100_000));
        let found = folder(home.path()).expect("they read");
        let [first, second] = connections(&found)[..] else {
            panic!("{found:?}");
        };
        assert_eq!(
            (first.name.as_str(), first.username.as_deref()),
            ("a", Some("me"))
        );
        assert_eq!(second.name, "b line");
        assert_eq!(second.path.as_deref(), Some("/dev/ttyUSB0"));
        assert_eq!(second.options["baud_rate"], Value::from(9600_i64));
        assert_eq!(found.leftovers[0].section, "c");
    }
}
