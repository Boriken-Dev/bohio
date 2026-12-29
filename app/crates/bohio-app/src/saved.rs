//! A saved connection, and the request it opens with.

use std::collections::BTreeMap;

use bohio_app_collection::{Connection, Kind, RecordForm, Resolved, Stated, Typed, new_id};
use guatiao::{FromValue, Map, Schema, ToValue, Value};
use guatiao_intake::Form;

use crate::address;
use crate::app::Error;
use crate::here;
use crate::model::{Forms, Open, Surface};

/// The protocol of a connection to a node.
pub(crate) const SCHEME: &str = "bohio";
/// The setting that says what to open there.
const SHOW: &str = "show";

/// What a connection to a node is set to, beside its address.
#[derive(ToValue, FromValue, Schema, Form, Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct NodeOptions {
    /// What to open there; a terminal when absent.
    #[schema(title = "Opens")]
    pub show: Option<Surface>,
    /// How the node is reached; `tcp` when absent.
    #[schema(title = "Reached by")]
    pub carrier: Option<Carrier>,
    /// The id the node must prove. Without one the person is asked whether to trust the node.
    #[schema(title = "Id of the machine")]
    pub node: Option<String>,
}

/// What a link to a node runs over.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Copy, PartialEq, Eq)]
#[map(rename_all = "lowercase")]
#[non_exhaustive]
pub enum Carrier {
    /// A plain connection
    Tcp,
    /// A WebSocket
    Ws,
    /// A WebSocket over TLS
    Wss,
    /// WebTransport
    WebTransport,
}

/// How every record is filled in, and the settings of each protocol this version opens.
pub(crate) fn forms() -> Result<Forms, String> {
    let kinds = [
        ("folder", Kind::Folder),
        ("host", Kind::Host),
        ("connection", Kind::Connection),
        ("profile", Kind::Profile),
        ("source", Kind::Source),
    ];
    let mut records = BTreeMap::new();
    for (name, kind) in kinds {
        let form = RecordForm::of_kind(kind).map_err(|error| error.to_string())?;
        records.insert(name.to_owned(), form);
    }
    let node = RecordForm::of::<NodeOptions>().map_err(|error| error.to_string())?;
    let mut settings: BTreeMap<_, _> = here::forms()?.into_iter().collect();
    settings.insert(SCHEME.to_owned(), node);
    let seekers = crate::search::forms()?.into_iter().collect();
    Ok(Forms {
        records,
        settings,
        seekers,
    })
}

/// A whole address taken apart. One that names what carries a link to a node is the address of a node.
pub(crate) fn typed(text: &str) -> Result<Typed, String> {
    let mut typed = Typed::read(text)?;
    let carrier = CARRIERS
        .into_iter()
        .find(|known| typed.scheme.as_deref() == Some(name_of(*known)));
    if let Some(carrier) = carrier {
        typed.scheme = Some(SCHEME.to_owned());
        if carrier != Carrier::Tcp {
            typed
                .options
                .insert("carrier".to_owned(), name_of(carrier).into());
        }
    }
    Ok(typed)
}

/// What a kept connection that resolves to `resolved` opens, without opening it.
///
/// # Errors
///
/// [`Error::BadRequest`] with why, when this version cannot open it.
pub fn request_of(resolved: &Resolved) -> Result<Open, Error> {
    request(resolved).map_err(Error::BadRequest)
}

/// What `resolved` opens.
///
/// # Errors
///
/// Why it cannot be opened, for a person.
pub(crate) fn request(resolved: &Resolved) -> Result<Open, String> {
    let own = here::opens(&resolved.scheme);
    if resolved.scheme != SCHEME && !own {
        return Err(format!(
            "this version of Bohío does not open {} connections",
            resolved.scheme
        ));
    }
    // Going another way than the one asked for would show a machine where nobody meant it to.
    let stated = |asked: &Option<Stated<String>>| {
        let asked = asked.as_ref().map(|asked| asked.value.clone());
        asked.filter(|asked| !asked.is_empty())
    };
    let refused = |what| Err(format!("this version of Bohío does not open one {what}"));
    if stated(&resolved.via).is_some() {
        return refused("through a relay");
    }
    if stated(&resolved.driver).is_some_and(|id| !here::opened_by(&resolved.scheme, &id)) {
        return refused("with another provider");
    }
    if own {
        return request_here(resolved);
    }
    let mut options = Map::new();
    for (name, option) in &resolved.options {
        if ["carrier", "node", SHOW].contains(&name.as_str()) {
            options.set(name, option.value.clone());
        } else if option.by.kind == Kind::Connection {
            return Err(format!("a connection to a node has no setting {name}"));
        }
    }
    let options = NodeOptions::from_value(&Value::from(options))
        .map_err(|error| format!("the settings of the connection do not read: {error}"))?;
    let host = resolved
        .address
        .as_ref()
        .ok_or_else(|| "the connection has no address".to_owned())?;
    let carrier = options.carrier.unwrap_or(Carrier::Tcp);
    let address = address::join(
        name_of(carrier),
        &host.value,
        resolved.port.as_ref().map(|port| port.value),
        resolved.path.as_ref().map_or("", |path| &path.value),
    );
    let mut open = Open::new(address, options.show.unwrap_or_else(|| here::usual(SCHEME)));
    open.node = options.node;
    Ok(open)
}

/// What `resolved` opens, a machine without Bohío.
fn request_here(resolved: &Resolved) -> Result<Open, String> {
    let scheme = &resolved.scheme;
    let settings = resolved.options.iter().filter(|(name, _)| *name != SHOW);
    let settings = settings.map(|(name, option)| {
        let stated = option.by.kind == Kind::Connection;
        (name, &option.value, stated)
    });
    let settings = here::fitting(scheme, settings)?;
    let path = resolved.path.as_ref().map_or("", |path| &path.value);
    let address = match &resolved.address {
        Some(host) => {
            let port = resolved.port.as_ref().map(|port| port.value);
            address::join(scheme, &host.value, port, path)
        }
        None if !path.is_empty() => format!("{scheme}://{path}"),
        None => return Err("the connection has no address".to_owned()),
    };
    let surface = match resolved.options.get(SHOW) {
        Some(show) => Surface::from_value(&show.value)
            .map_err(|error| format!("the settings of the connection do not read: {error}"))?,
        None => here::usual(scheme),
    };
    let mut open = Open::new(address, surface);
    open.username = resolved.username.as_ref().map(|user| user.value.clone());
    open.settings = settings;
    Ok(open)
}

/// The connection that opens what `open` does, a machine without Bohío.
fn connection_here(scheme: &str, open: &Open) -> Result<Connection, String> {
    let typed = Typed::read(&open.address)?;
    let mut connection = Connection::default();
    connection.id = new_id();
    connection.scheme = scheme.to_owned();
    connection.name = typed
        .address
        .clone()
        .or_else(|| typed.path.clone())
        .ok_or("the address names no machine")?;
    connection.address = typed.address;
    connection.port = typed.port;
    connection.path = typed.path;
    connection.username = open.username.clone().or(typed.username);
    connection.options = typed.options;
    connection.options.extend(open.settings.clone());
    if open.surface != here::usual(scheme) {
        let show = open.surface.to_value().map_err(|error| error.to_string())?;
        connection.options.insert(SHOW.to_owned(), show);
    }
    Ok(connection)
}

/// The connection that opens what `open` does.
///
/// # Errors
///
/// Why its address does not read, for a person.
pub(crate) fn connection(open: &Open) -> Result<Connection, String> {
    if let Some(scheme) = address::own_scheme(&open.address) {
        return connection_here(&scheme, open);
    }
    let (carrier, host, port, path) = address::split(&open.address)?;
    let mut connection = Connection::default();
    connection.id = new_id();
    connection.name.clone_from(&host);
    connection.scheme = SCHEME.to_owned();
    connection.address = Some(host);
    connection.port = port;
    connection.path = Some(path).filter(|path| !path.is_empty());
    let options = NodeOptions {
        carrier: CARRIERS
            .into_iter()
            .find(|known| name_of(*known) == carrier && *known != Carrier::Tcp),
        node: open.node.clone(),
        show: Some(open.surface.clone()),
    };
    let options = options.to_value().map_err(|error| error.to_string())?;
    let options = Map::try_from(options).map_err(|_| "the settings are no table".to_owned())?;
    connection.options = options
        .iter()
        .filter(|entry| !matches!(entry.value().tag(), Ok(guatiao::Tag::GUATIAO_NULL)))
        .map(|entry| (entry.key().to_owned(), entry.value().clone()))
        .collect::<BTreeMap<_, _>>();
    Ok(connection)
}

const CARRIERS: [Carrier; 4] = [
    Carrier::Tcp,
    Carrier::Ws,
    Carrier::Wss,
    Carrier::WebTransport,
];

fn name_of(carrier: Carrier) -> &'static str {
    match carrier {
        Carrier::Tcp => "tcp",
        Carrier::Ws => "ws",
        Carrier::Wss => "wss",
        Carrier::WebTransport => "webtransport",
    }
}

#[cfg(test)]
mod tests {
    use bohio_app_collection::{Record, Shelf};

    use super::*;

    #[test]
    fn an_address_that_names_a_carrier_is_a_nodes() {
        let it = typed("wss://there/hut").unwrap();
        assert_eq!(it.scheme.as_deref(), Some(SCHEME));
        assert_eq!(it.path.as_deref(), Some("/hut"));
        let options = NodeOptions::from_value(&it.options.to_value().unwrap()).unwrap();
        assert_eq!(options.carrier, Some(Carrier::Wss));
        assert!(typed("tcp://there:7620").unwrap().options.is_empty());
        assert_eq!(typed("ssh://there").unwrap().scheme.as_deref(), Some("ssh"));
    }

    fn opens(connection: &Connection) -> Result<Open, String> {
        let shelf: Shelf = [Record::Connection(connection.clone())]
            .into_iter()
            .collect();
        request(&shelf.connection(&connection.id).expect("it is there"))
    }

    #[test]
    fn a_saved_request_opens_the_same() {
        let desktop = Surface::Desktop {
            display: Some("2".to_owned()),
        };
        for (typed, full) in [
            ("node.lan", "tcp://node.lan"),
            ("node.lan:7621", "tcp://node.lan:7621"),
            ("fd00::7", "tcp://[fd00::7]"),
            ("[fd00::7]:7621", "tcp://[fd00::7]:7621"),
            ("wss://node.lan/link", "wss://node.lan/link"),
            ("ws://node.lan:81/a/b", "ws://node.lan:81/a/b"),
            ("webtransport://node.lan", "webtransport://node.lan"),
            ("node.lan:7621#attic", "tcp://node.lan:7621#attic"),
            ("wss://node.lan/link#a/b", "wss://node.lan/link#a/b"),
        ] {
            let asked = Open::new(typed, desktop.clone()).node("sha256:1");
            let kept = connection(&asked).expect(typed);
            assert_eq!(
                opens(&kept),
                Ok(Open::new(full, desktop.clone()).node("sha256:1"))
            );
        }
        let kept = connection(&Open::new("[fd00::7]:7621", here::usual(SCHEME))).expect("it reads");
        assert_eq!(kept.address.as_deref(), Some("fd00::7"));
        assert_eq!(kept.port, Some(7621));
        assert_eq!(kept.options.keys().collect::<Vec<_>>(), ["show"]);
    }

    /// The settings are ones the providers take, and the addresses ones they read.
    #[test]
    fn what_is_taken_from_another_tool_opens() {
        let reg = br#"Windows Registry Editor Version 5.00
[HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\Sessions\key]
"HostName"="me@2001:db8::7"
"Protocol"="ssh"
"PublicKeyFile"="C:\\keys\\mine.ppk"
[HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\Sessions\com]
"Protocol"="serial"
"SerialLine"="COM3"
"SerialSpeed"=dword:00002580
"SerialDataBits"=dword:00000007
"SerialParity"=dword:00000001
"SerialStopHalfbits"=dword:00000004
"SerialFlowControl"=dword:00000002
[HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\Sessions\high]
"Protocol"="serial"
"SerialLine"="\\\\.\\COM10"
[HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\Sessions\tty]
"Protocol"="serial"
"SerialLine"="/dev/ttyUSB0"
"SerialFlowControl"=dword:00000000
[HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\Sessions\raw]
"HostName"="attic"
"Protocol"="raw"
"PortNumber"=dword:00001b5b
"#;
        let xml = br#"<Connections>
<Node Name="lab" Type="Container" Username="root">
<Node Name="switch" Type="Connection" Hostname="switch.lan" Protocol="Telnet" Port="23" />
<Node Name="screen" Type="Connection" Hostname="screen.lan" Protocol="VNC" Port="5900" />
<Node Name="nobody" Type="Connection" Hostname="web.lan" Protocol="SSH2" Username="" />
</Node>
</Connections>"#;
        let remmina = b"[remmina]\nprotocol=SFTP\nserver=files:22\nssh_privatekey=~/.ssh/key\n";
        let records: Vec<Record> = [&reg[..], xml, remmina]
            .into_iter()
            .flat_map(|file| {
                let found = bohio_app_collection::others::read(file, "x").expect("it reads");
                assert!(found.leftovers.is_empty(), "{:?}", found.leftovers);
                found.records
            })
            .collect();
        let shelf: Shelf = records.into_iter().collect();
        assert_eq!(shelf.connections.len(), 9);
        for one in shelf.connections.values() {
            let name = &one.name;
            let resolved = shelf.connection(&one.id).expect("it is there");
            let open = request(&resolved).expect(name);
            here::Target::new(&one.scheme, open).map(drop).expect(name);
        }
    }

    #[test]
    fn a_record_of_an_earlier_version_opens() {
        let import = bohio_app_collection::import::text(
            br#"
[[connections]]
id = "line"
scheme = "rfc2217"
backend = "serial"
address = "attic"
options = { baud = 9600, bits = "7", flow = "hardware" }

[[connections]]
id = "typed"
scheme = "rfc2217"
address = "attic"
options = { bits = "many" }

[[connections]]
id = "shell"
scheme = "ssh+openssh"
address = "attic"
options = { keyfile = "", term = "vt220" }

[[connections]]
id = "console"
scheme = "vnc+idrac"
address = "192.0.2.10"
rest = "?tls-verify=insecure"
username = "root"
provider_id = "idrac/i1/vnc+idrac://192.0.2.10"

[[provider]]
id = "idrac"
instance_id = "i1"
options = { host = "192.0.2.10", tls-verify = "insecure", username = "root" }
"#,
            "config.toml",
        );
        let shelf: Shelf = import.expect("it reads").records.into_iter().collect();
        let opens = |id: &str| request(&shelf.connection(id).expect("it is there"));
        let line = opens("line").expect("it opens");
        assert_eq!(line.address, "rfc2217://attic");
        let settings = [
            ("baud_rate", Value::from(9600)),
            ("data_bits", Value::from(7)),
            ("flow_control", Value::from("hardware")),
        ];
        let settings = settings.map(|(name, value)| (name.to_owned(), value));
        assert_eq!(line.settings, settings.into_iter().collect());
        assert!(opens("typed").unwrap_err().contains("data_bits"));
        let shell = opens("shell").expect("it opens");
        assert_eq!(shell.address, "ssh://attic");
        assert_eq!(shell.settings.keys().collect::<Vec<_>>(), ["client"]);
        let Surface::Terminal { term, .. } = shell.surface else {
            panic!("{:?}", shell.surface);
        };
        assert_eq!(term.as_deref(), Some("vt220"));
        let console = opens("console").expect("it opens");
        assert_eq!(console.address, "vnc+idrac://192.0.2.10");
        assert_eq!(console.username.as_deref(), Some("root"));
        let tls = ("tls".to_owned(), Value::from("insecure"));
        assert_eq!(console.settings, [tls].into_iter().collect());
        assert!(matches!(
            console.surface,
            Surface::Desktop { display: None }
        ));
    }

    #[test]
    fn what_it_cannot_do_is_refused_rather_than_done_otherwise() {
        let good = connection(&Open::new("node.lan", here::usual(SCHEME))).expect("it reads");
        let refused = |change: fn(&mut Connection)| {
            let mut wrong = good.clone();
            change(&mut wrong);
            opens(&wrong).expect_err("it is refused")
        };
        assert!(refused(|c| c.scheme = "gopher".to_owned()).contains("gopher"));
        assert!(refused(|c| c.via = Some("gate".to_owned())).contains("relay"));
        assert!(refused(|c| c.address = None).contains("address"));
        assert!(
            refused(|c| drop(c.options.insert("shel".to_owned(), Value::from("sh"))))
                .contains("shel")
        );
        assert!(
            refused(|c| drop(c.options.insert("carrier".to_owned(), Value::from("stdio"))))
                .contains("settings")
        );
        let mut direct = good;
        direct.via = Some(String::new());
        assert!(opens(&direct).is_ok());
    }
}
