//! What other tools keep, read into records and kept.

use bohio_app_collection::others::{self, Error, Found, Tool};
use bohio_app_collection::{
    Collection, Connection, Folder, Host, Leftover, Profile, Record, Shelf, Source,
};
use coqui_db::Location;
use guatiao::{ToValue, Value};
use guatiao_serde::Presentation;
use guatiao_serde::text::json;

const PUTTY: &str = r#"Windows Registry Editor Version 5.00

[HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\Sessions]

[HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\Sessions\lab%20box]
"HostName"="203.0.113.7"
"Protocol"="ssh"
"PortNumber"=dword:00000816
"UserName"="operator"

[HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\Sessions\old-switch]
"HostName"="203.0.113.9"
"Protocol"="telnet"
"PortNumber"=dword:00000017

[HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\Sessions\console]
"HostName"=""
"Protocol"="serial"
"SerialLine"="COM3"

[HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\Sessions\weird]
"HostName"="203.0.113.10"
"Protocol"="supdup"
"#;

const MREMOTE: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<mrng:Connections xmlns:mrng="http://mremoteng.org" Name="Connections" EncryptionEngine="AES" FullFileEncryption="false" ConfVersion="2.6">
  <Node Name="Folder A" Type="Container" Expanded="true">
    <Node Name="db &amp; app" Type="Connection" Hostname="203.0.113.20" Protocol="SSH2" Port="22" Username="admin" Password="GARBLEDCIPHERTEXT=" />
    <Node Name="win box" Type="Connection" Hostname="203.0.113.21" Protocol="RDP" Port="3389" Username="" />
  </Node>
  <Node Name="ancient" Type="Connection" Hostname="203.0.113.22" Protocol="ICA" Port="1494" />
  <Node Name="hostless" Type="Connection" Hostname="" Protocol="SSH2" />
</mrng:Connections>
"#;

const REMMINA: &str = "[remmina]
name=front vnc
protocol=VNC
server=203.0.113.30:5901
username=viewer
password=.
";

fn read(text: &str) -> Found {
    others::read(text.as_bytes(), "a.remmina").expect("it reads")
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

fn folders(found: &Found) -> Vec<&Folder> {
    found
        .records
        .iter()
        .filter_map(|record| match record {
            Record::Folder(folder) => Some(folder),
            _ => None,
        })
        .collect()
}

fn named<'a>(found: &'a Found, name: &str) -> &'a Connection {
    let mut all = connections(found).into_iter();
    all.find(|one| one.name == name)
        .unwrap_or_else(|| panic!("no {name}: {found:?}"))
}

/// The address of what each connection opens.
fn uris(found: &Found) -> Vec<String> {
    let shelf: Shelf = found.records.iter().cloned().collect();
    connections(found)
        .iter()
        .map(|one| {
            let resolved = shelf.connection(&one.id).expect("it is there");
            resolved.uri().expect("it has an address")
        })
        .collect()
}

/// Where each leftover is: its entry's name and the field.
/// All that `it` holds as text. Its debug text does not show what a value is.
fn whole(it: &impl ToValue) -> String {
    let value = it.to_value().expect("a value");
    json::to_string_pretty(&value, Presentation::new()).expect("a text")
}

fn left(found: &Found) -> Vec<(&str, &str)> {
    found
        .leftovers
        .iter()
        .map(|left| (left.section.as_str(), left.field.as_str()))
        .collect()
}

fn words<'a>(found: &'a Found, name: &str, field: &str) -> &'a str {
    let is = |one: &&Leftover| one.section == name && one.field == field;
    let one = found.leftovers.iter().find(is);
    &one.unwrap_or_else(|| panic!("no {name} {field}: {found:?}"))
        .words
}

fn utf16(text: &str) -> Vec<u8> {
    let text = format!("\u{feff}{}", text.replace('\n', "\r\n"));
    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

fn session(name: &str, lines: &str) -> String {
    format!(r"[HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\Sessions\{name}]") + "\n" + lines + "\n"
}

fn export(sessions: &[String]) -> String {
    "Windows Registry Editor Version 5.00\n\n".to_owned() + &sessions.concat()
}

#[test]
fn a_putty_export_is_read_as_regedit_writes_it_and_in_eight_bits() {
    for bytes in [utf16(PUTTY), PUTTY.as_bytes().to_vec()] {
        let found = others::read(&bytes, "sessions.txt").expect("it reads");
        assert_eq!(found.tool, Tool::Putty);
        assert_eq!(
            uris(&found),
            [
                "ssh://operator@203.0.113.7:2070",
                "telnet://203.0.113.9:23",
                "serial://COM3",
            ]
        );
        assert_eq!(connections(&found)[0].name, "lab box");
        assert_eq!(left(&found), [("weird", "Protocol")]);
        assert!(words(&found, "weird", "Protocol").contains("supdup"));
        assert_eq!(found.leftovers[0].value, Some(Value::from("supdup")));
        assert_eq!(found.leftovers[0].entry, 4);
        for one in connections(&found) {
            assert_eq!(one.tags, ["imported"]);
            assert!(!one.id.is_empty() && one.secrets.is_empty());
        }
    }
}

#[test]
fn every_setting_of_a_putty_session_that_has_a_place_is_taken() {
    let text = export(&[
        session(
            "Default%20Settings",
            r#""HostName"="nobody"
"Protocol"="ssh""#,
        ),
        session(
            "key",
            r#""HostName"="root@[2001:db8::7]"
"UserName"="other"
"PublicKeyFile"="C:\\keys\\mine.ppk"
"Protocol"="ssh""#,
        ),
        session(
            "line",
            r#""Protocol"="serial"
"SerialLine"="/dev/ttyUSB0"
"SerialSpeed"=dword:00002580
"SerialDataBits"=dword:00000007
"SerialParity"=dword:00000002
"SerialStopHalfbits"=dword:00000004
"SerialFlowControl"=dword:00000001
"HostName"="not used"
"PublicKeyFile"="not used""#,
        ),
        session(
            "odd%20line",
            r#""Protocol"="serial"
"SerialLine"="COM4"
"SerialParity"=dword:00000003
"SerialStopHalfbits"=dword:00000003
"SerialFlowControl"=dword:00000003"#,
        ),
        session(
            "bytes",
            r#""HostName"="attic:99"
"PortNumber"=dword:00001b5b
"Protocol"="raw"
"UserName"="me""#,
        ),
    ]);
    let found = read(&text);
    let key = named(&found, "key");
    assert_eq!(key.address.as_deref(), Some("2001:db8::7"));
    assert_eq!(key.username.as_deref(), Some("root"));
    assert_eq!(key.options["identity"], Value::from(r"C:\keys\mine.ppk"));
    assert_eq!(key.options.len(), 1);

    let line = named(&found, "line");
    assert_eq!(line.path.as_deref(), Some("/dev/ttyUSB0"));
    assert_eq!(line.address, None);
    let options: Vec<_> = line
        .options
        .iter()
        .map(|(name, value)| (name.as_str(), value.clone()))
        .collect();
    assert_eq!(
        options,
        [
            ("baud_rate", Value::from(9600_i64)),
            ("data_bits", Value::from(7_i64)),
            ("flow_control", Value::from("software")),
            ("parity", Value::from("even")),
            ("stop_bits", Value::from(2_i64)),
        ]
    );

    let odd = named(&found, "odd line");
    assert_eq!(odd.address.as_deref(), Some("COM4"));
    assert!(odd.options.is_empty(), "{odd:?}");

    let bytes = named(&found, "bytes");
    assert_eq!(bytes.scheme, "socket");
    assert_eq!(
        (bytes.address.as_deref(), bytes.port),
        (Some("attic"), Some(7003))
    );
    assert_eq!(bytes.username, None);

    assert_eq!(connections(&found).len(), 4, "the defaults are no session");
    assert_eq!(
        left(&found),
        [
            ("odd line", "SerialParity"),
            ("odd line", "SerialStopHalfbits"),
            ("odd line", "SerialFlowControl"),
            ("bytes", "UserName"),
        ]
    );
}

#[test]
fn what_putty_holds_that_has_no_place_is_told_without_its_passwords() {
    let text = export(&[session(
        "through",
        r#""HostName"="me:hunter1@attic"
"Protocol"="ssh"
"ProxyMethod"=dword:00000002
"ProxyHost"="proxy"
"ProxyPassword"="hunter2"
"Password"=hex(1):68,00,75,00,6e,00,74,00,65,00,72,00,33,00,\
  00,00
"PortForwardings"="L8080=hunter4:80"
"RemoteCommand"="login hunter5""#,
    )]);
    let found = read(&text);
    assert_eq!(uris(&found), ["ssh://me@attic"]);
    assert_eq!(
        left(&found),
        [
            ("through", "Password"),
            ("through", "ProxyPassword"),
            ("through", "HostName"),
            ("through", "PortForwardings"),
            ("through", "RemoteCommand"),
            ("through", "ProxyMethod"),
        ]
    );
    for field in ["Password", "ProxyPassword", "HostName"] {
        assert_eq!(
            words(&found, "through", field),
            "passwords are not taken over"
        );
    }
    assert!(found.leftovers.iter().all(|left| left.value.is_none()));
    assert!(!whole(&found).contains("hunter"), "{found:?}");
}

#[test]
fn a_key_where_a_key_files_name_belongs_is_not_taken() {
    let text = export(&[session(
        "a",
        r#""HostName"="attic"
"PublicKeyFile"="-----BEGIN PRIVATE KEY----- hunter2""#,
    )]);
    let found = read(&text);
    assert!(connections(&found)[0].options.is_empty());
    assert_eq!(left(&found), [("a", "PublicKeyFile")]);
    assert!(!whole(&found).contains("hunter2"));
}

#[test]
fn a_damaged_session_costs_only_itself() {
    let text = export(&[
        session(
            "first",
            r#""HostName"="one"
"Protocol"="ssh""#,
        ),
        r#"[HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\Sessions\cut
"HostName"="not the first one's"
"#
        .to_owned(),
        session(
            "no%20host",
            r#""HostName"="unterminated
"Protocol"="ssh""#,
        ),
        session(
            "no%20port",
            r#""HostName"="two"
"PortNumber"=dword:00010000"#,
        ),
        session(
            "spaces",
            r#""HostName"="not a host"
"Protocol"="ssh""#,
        ),
        session(
            "last",
            r#""HostName"="three"
"#,
        ),
    ]);
    let found = read(&text);
    assert_eq!(uris(&found), ["ssh://one", "ssh://three"]);
    assert_eq!(
        left(&found),
        [
            ("cut", ""),
            ("no host", "HostName"),
            ("no host", "HostName"),
            ("no port", "PortNumber"),
            ("spaces", "HostName"),
        ]
    );
}

#[test]
fn bytes_that_are_not_utf_8_are_read() {
    let mut bytes =
        b"REGEDIT4\r\n\r\n[HKEY_USERS\\x\\Software\\PuTTY\\Sessions\\caf%E9]\r\n".to_vec();
    bytes.extend(b"\"HostName\"=\"attic\"\r\n\"UserName\"=\"Jos\xe9\"\r\n");
    let found = others::read(&bytes, "old.reg").expect("it reads");
    assert_eq!(connections(&found)[0].name, "caf\u{e9}");
    assert_eq!(
        connections(&found)[0].username.as_deref(),
        Some("Jos\u{e9}")
    );
}

#[test]
fn mremoteng_keeps_its_tree_and_no_password() {
    let found = read(MREMOTE);
    assert_eq!(found.tool, Tool::MRemoteNg);
    assert_eq!(
        uris(&found),
        ["ssh://admin@203.0.113.20:22", "rdp://203.0.113.21:3389"]
    );
    let [folder] = folders(&found)[..] else {
        panic!("{found:?}");
    };
    assert_eq!((folder.name.as_str(), &folder.parent), ("Folder A", &None));
    assert_eq!(named(&found, "db & app").parent.as_ref(), Some(&folder.id));
    assert_eq!(named(&found, "win box").parent.as_ref(), Some(&folder.id));
    assert_eq!(
        left(&found),
        [
            ("Folder A/db & app", "Password"),
            ("ancient", "Protocol"),
            ("hostless", "Hostname"),
        ]
    );
    assert!(words(&found, "ancient", "Protocol").contains("ICA"));
    assert!(!whole(&found).contains("GARBLED"));
    let again = others::read(&utf16(MREMOTE), "confCons.xml").expect("it reads");
    assert_eq!(uris(&again), uris(&found));
}

#[test]
fn a_node_takes_from_its_folder_what_it_inherits() {
    let found = read(
        r#"<Connections ConfVersion="2.5">
  <Node Name="site" Type="Container" Username="root" Port="2022" Protocol="SSH2" Password="hunter1">
    <Node Name="inherits" Type="Connection" Hostname="a" Username="stale" Port="1" Protocol="RDP"
          InheritUsername="true" InheritPort="true" InheritProtocol="True" />
    <Node Name="own" Type="Connection" Hostname="b" Username="me" Port="22" Protocol="SSH1" />
    <Node Name="nobody" Type="Connection" Hostname="c" Username="" Protocol="VNC" />
    <Node Name="deeper" Type="Container" InheritUsername="true" InheritPort="true" InheritProtocol="true">
      <Node Name="twice" Type="Connection" Hostname="d" InheritUsername="true" InheritPort="true"
            InheritProtocol="true" />
      <Node Name="serialised" Type="Connection" Hostname="e" Protocol="Telnet" InheritUsername="true" />
    </Node>
    <Node Name="apart" Type="Container">
      <Node Name="raw" Type="Connection" Hostname="f" Protocol="RawSocket" Port="7" />
    </Node>
  </Node>
  <Node Name="at the top" Type="Connection" Hostname="g" Username="u" Protocol="RAW" InheritPort="true" Port="9" />
</Connections>"#,
    );
    let shelf: Shelf = found.records.iter().cloned().collect();
    let user = |name: &str| {
        let resolved = shelf.connection(&named(&found, name).id).expect("there");
        resolved.username.map(|user| user.value)
    };
    let inherits = named(&found, "inherits");
    assert_eq!(
        (inherits.scheme.as_str(), inherits.port),
        ("ssh", Some(2022))
    );
    assert_eq!(user("inherits").as_deref(), Some("root"));
    assert_eq!(user("own").as_deref(), Some("me"));
    assert_eq!(user("nobody").as_deref(), Some(""), "not the folder's");
    let twice = named(&found, "twice");
    assert_eq!((twice.scheme.as_str(), twice.port), ("ssh", Some(2022)));
    assert_eq!(twice.username.as_deref(), Some("root"));
    let raw = named(&found, "raw");
    assert_eq!((raw.scheme.as_str(), &raw.username), ("socket", &None));
    assert_eq!(named(&found, "at the top").port, Some(9));

    let folder = |name: &str| {
        let mut all = folders(&found).into_iter();
        all.find(|folder| folder.name == name).expect("a folder")
    };
    assert_eq!(folder("site").username.as_deref(), Some("root"));
    assert_eq!(folder("deeper").username.as_deref(), Some("root"));
    assert_eq!(folder("apart").username.as_deref(), Some(""));
    assert_eq!(folder("deeper").parent.as_ref(), Some(&folder("site").id));
    assert_eq!(
        left(&found),
        [
            ("site", "Password"),
            ("site/deeper/serialised", "Username"),
            ("at the top", "Username"),
        ]
    );
}

/// The domain that the connection `name` signs in with.
fn domain(found: &Found, name: &str) -> Option<String> {
    let value = named(found, name).options.get("domain")?;
    guatiao::value::TryAsRef::<str>::try_as_ref(value).map(str::to_owned)
}

#[test]
fn the_domain_of_an_account_is_kept_and_inherited() {
    let found = read(
        r#"<Connections>
  <Node Name="office" Type="Container" Domain="CORP">
    <Node Name="takes" Type="Connection" Hostname="a" Protocol="RDP" Domain="old" InheritDomain="true" />
    <Node Name="own" Type="Connection" Hostname="b" Protocol="RDP" Domain="LAB" />
    <Node Name="none" Type="Connection" Hostname="c" Protocol="RDP" />
    <Node Name="shell" Type="Connection" Hostname="d" Protocol="SSH2" InheritDomain="true" />
  </Node>
</Connections>"#,
    );
    let of = |name: &str| domain(&found, name);
    assert_eq!(of("takes").as_deref(), Some("CORP"));
    assert_eq!(of("own").as_deref(), Some("LAB"));
    assert_eq!([of("none"), of("shell")], [None, None]);
    assert!(found.leftovers.is_empty(), "{found:?}");

    let found = read("[remmina]\nname=n\nprotocol=RDP\nserver=a\ndomain=CORP\n");
    assert_eq!(domain(&found, "n").as_deref(), Some("CORP"));
}

#[test]
fn what_an_mremoteng_node_holds_that_has_no_place_is_told() {
    let found = read(
        r#"<Connections>
  <Node Name="far" Type="Connection" Hostname="attic" Protocol="RDP" Domain="CORP"
        RDGatewayUsageMethod="Always" RDGatewayPassword="hunter1" VNCProxyPassword="hunter2"
        InheritPassword="false" />
  <Node Name="behind" Type="Connection" Hostname="localhost" Protocol="SSH2" SSHTunnelConnectionName="jump" />
  <Node Name="through" Type="Connection" Hostname="inner" Protocol="SSH2" SSHTunnelConnectionName="jump" />
  <Node Name="many" Type="Connection" Hostname="h" Protocol="SSH2" Port="70000" />
  <Node Name="url" Type="Connection" Hostname="https://me:hunter3@h/" Protocol="HTTPS" />
  <Node Name="colon" Type="Connection" Hostname="me:hunter4" Protocol="SSH2" />
  <Node Name="printer" Type="PuttySession" Hostname="h" />
</Connections>"#,
    );
    assert_eq!(uris(&found), ["rdp://attic", "ssh://inner"]);
    assert_eq!(domain(&found, "far").as_deref(), Some("CORP"));
    assert_eq!(
        left(&found),
        [
            ("far", "RDGatewayPassword"),
            ("far", "VNCProxyPassword"),
            ("far", "RDGatewayUsageMethod"),
            ("behind", "SSHTunnelConnectionName"),
            ("through", "SSHTunnelConnectionName"),
            ("many", "Port"),
            ("url", "Protocol"),
            ("colon", "Hostname"),
            ("printer", "Type"),
        ]
    );
    assert!(!whole(&found).contains("hunter"), "{found:?}");
}

#[test]
fn a_node_that_does_not_read_costs_only_itself() {
    let found = read(
        r#"<Connections>
  <Node Name="broken" Type="Container" Username="&unknown;">
    <Node Name="kept" Type="Connection" Hostname="a" Protocol="SSH2" />
  </Node>
  <Node Name="bare &" Type="Connection" Hostname="b" Protocol="SSH2" />
  <Node Name="unquoted" Type=Connection />
  <Node Name="last" Type="Connection" Hostname="c" Protocol="SSH2" />
</Connections>"#,
    );
    assert_eq!(uris(&found), ["ssh://a", "ssh://c"]);
    assert_eq!(found.leftovers.len(), 3, "{found:?}");
    assert!(folders(&found).is_empty());
    assert_eq!(named(&found, "kept").parent, None);
}

#[test]
fn an_encrypted_mremoteng_file_says_what_to_do() {
    let text = r#"<?xml version="1.0" encoding="utf-8"?>
<mrng:Connections xmlns:mrng="http://mremoteng.org" FullFileEncryption="true" ConfVersion="2.6">
GARBLED
</mrng:Connections>
"#;
    let error = others::read(text.as_bytes(), "confCons.xml").expect_err("it is encrypted");
    assert!(matches!(error, Error::Encrypted), "{error}");
    let words = error.to_string();
    assert!(words.contains("without full file encryption"), "{words}");
    assert!(!words.contains("GARBLED"));
}

#[test]
fn a_file_that_is_damaged_or_of_nobody_is_refused_without_quoting_it() {
    let fails = |text: &str| others::read(text.as_bytes(), "x").expect_err(text);
    for (text, line) in [
        ("<Connections>\n<Node Name=\"hunter2\">\n</Connections>", 3),
        ("<Connections>\n<Node/>\n", 3),
        ("<Connections/>\n<Connections/>", 2),
        ("<Connections>\n<!DOCTYPE x>\n</Connections>", 2),
    ] {
        let error = fails(text);
        assert!(
            matches!(error, Error::Damaged { line: at } if at == line),
            "{text}: {error:?}"
        );
        assert!(!format!("{error} {error:?}").contains("hunter2"));
    }
    let billion = r#"<!DOCTYPE l [<!ENTITY a "aaaaaaaaaa">]><Connections/>"#;
    for text in [
        "",
        "hello",
        "<html></html>",
        "<?xml version=\"1.0\"?>",
        "<<<",
        billion,
        "[other]\nname=x",
    ] {
        assert!(matches!(fails(text), Error::Unknown), "{text}");
    }
    let deep = "<Connections>".to_owned() + &"<Node Type=\"Container\">".repeat(100);
    assert!(matches!(fails(&deep), Error::TooDeep));
}

#[test]
fn a_file_cut_anywhere_is_read_or_refused() {
    for whole in [
        PUTTY,
        MREMOTE,
        REMMINA,
        "full address:s:[::1]:3389\r\nusername:s:a\r\n",
    ] {
        for bytes in [whole.as_bytes().to_vec(), utf16(whole)] {
            for end in 0..bytes.len() {
                let _ = others::read(&bytes[..end], "x");
                let _ = others::read(&bytes[end..], "x");
            }
        }
    }
}

#[test]
fn a_file_that_holds_too_much_is_refused() {
    let large = vec![b' '; 32 * 1024 * 1024 + 1];
    assert!(matches!(others::read(&large, "x"), Err(Error::TooLarge)));
    let many = "<Node Type=\"Connection\" Hostname=\"a\" Protocol=\"SSH2\"/>".repeat(10_001);
    let text = format!("<Connections>{many}</Connections>");
    assert!(matches!(
        others::read(text.as_bytes(), "x"),
        Err(Error::TooMany)
    ));
    // As many passwords as a file may hold are told one by one, so they are bounded too.
    let many: String = (0..50_000)
        .map(|number| format!("\"{number}password\"=\"x\"\n"))
        .collect();
    let text = export(&[session("a", &many)]);
    assert!(matches!(
        others::read(text.as_bytes(), "x"),
        Err(Error::TooMany)
    ));
    // Attributes by the hundred thousand in one element are read in one pass.
    let attributes: String = (0..200_000)
        .map(|number| format!(" a{number}=\"\""))
        .collect();
    let text = format!("<Connections><Node{attributes}/></Connections>");
    assert_eq!(read(&text).leftovers.len(), 1);
}

#[test]
fn a_file_is_read_from_where_it_is() {
    let folder = tempfile::tempdir().expect("a folder");
    let file = folder.path().join("front.remmina");
    std::fs::write(&file, "[remmina]\nprotocol=VNC\nserver=attic\n").expect("written");
    let found = others::file(&file).expect("it reads");
    assert_eq!(connections(&found)[0].name, "front");
    let missing = others::file(&folder.path().join("none"));
    assert!(matches!(missing, Err(Error::File(_))));
}

#[test]
fn a_file_of_remote_desktop_is_one_connection() {
    let file = "screen mode id:i:2\r\nuse multimon:i:1\r\ndesktopwidth:i:1920\r\ndesktopheight:i:9000\r\naudiomode:i:0\r\n\
                full address:s:win.lan:3390\r\nusername:s:LAB\\ana\r\npassword 51:b:01000000D08C\r\n\
                gatewayhostname:s:gate.lan\r\ngatewayusagemethod:i:1\r\nalternate shell:s:\r\n";
    for bytes in [file.as_bytes().to_vec(), utf16(file)] {
        let found = others::read(&bytes, "office.rdp").expect("it reads");
        assert_eq!(found.tool, Tool::RemoteDesktop);
        let one = named(&found, "office");
        assert_eq!(uris(&found), ["rdp://LAB%5Cana@win.lan:3390"]);
        assert_eq!(one.options.get("width"), Some(&Value::from(1920_i64)));
        assert_eq!(one.options.get("sound"), Some(&Value::from(true)));
        assert_eq!(one.options.len(), 2, "{one:?}");
        let mut left: Vec<_> = left(&found).into_iter().map(|(_, field)| field).collect();
        left.sort_unstable();
        let told = [
            "desktopheight",
            "gatewayhostname",
            "password 51",
            "use multimon",
        ];
        assert_eq!(left, told);
        assert!(!whole(&found).contains("D08C"));
    }
    let program = "full address:s:a\nremoteapplicationmode:i:1\n";
    assert!(read(program).records.is_empty());
}

#[test]
fn a_remmina_file_is_one_connection() {
    let found = read(REMMINA);
    assert_eq!(found.tool, Tool::Remmina);
    assert_eq!(uris(&found), ["vnc://viewer@203.0.113.30:5901"]);
    assert_eq!(connections(&found)[0].name, "front vnc");
    assert_eq!(connections(&found)[0].tags, ["imported"]);
    assert!(found.leftovers.is_empty(), "{found:?}");
}

#[test]
fn what_a_remmina_file_says_of_its_server() {
    for (protocol, server, uri) in [
        ("VNC", "attic", "vnc://attic"),
        ("VNC", "attic:1", "vnc://attic:5901"),
        ("SSH", "attic:22", "ssh://attic:22"),
        ("SFTP", "[2001:db8::1]:2222", "ssh://[2001:db8::1]:2222"),
        ("SSH", "2001:db8::1", "ssh://[2001:db8::1]"),
        ("RDP", "[2001:db8::1]", "rdp://[2001:db8::1]"),
    ] {
        let found = read(&format!(
            "[remmina]\nprotocol={protocol}\nserver={server}\n"
        ));
        assert_eq!(uris(&found), [uri], "{server}");
    }
    for (lines, field) in [
        ("protocol=SPICE\nserver=a", "protocol"),
        ("server=a", "protocol"),
        ("protocol=VNC", "server"),
        ("protocol=VNC\nserver=a:port", "server"),
        ("protocol=VNC\nserver=me:hunter2@a", "server"),
        ("protocol=VNC\nserver=unix:///tmp/x", "server"),
        (
            "protocol=SSH\nserver=localhost\nssh_tunnel_enabled=1",
            "ssh_tunnel_enabled",
        ),
    ] {
        let found = read(&format!("[remmina]\nname=n\n{lines}\n"));
        assert!(found.records.is_empty(), "{lines}: {found:?}");
        assert_eq!(left(&found), [("n", field)], "{lines}");
        assert!(!whole(&found).contains("hunter2"));
    }
    let found = read("[remmina]\nprotocol=SPICE\nserver=a\n");
    assert!(words(&found, "a", "protocol").contains("SPICE"));
}

#[test]
fn a_remmina_group_becomes_folders_and_its_secrets_stay() {
    let found = read(
        r"[remmina]
name=a\sb
group=lab/racks
protocol=SSH
server=attic
ssh_username=root
ssh_privatekey=/home/me/.ssh/id_ed25519
password=aGVsbG8gaHVudGVyMg==
ssh_tunnel_password=c2VjcmV0
ssh_passphrase=
ssh_tunnel_enabled=1
ssh_tunnel_server=jump
disablepasswordstoring=1
",
    );
    let [lab, racks] = folders(&found)[..] else {
        panic!("{found:?}");
    };
    assert_eq!((lab.name.as_str(), &lab.parent), ("lab", &None));
    assert_eq!(
        (racks.name.as_str(), racks.parent.as_ref()),
        ("racks", Some(&lab.id))
    );
    let one = named(&found, "a b");
    assert_eq!(one.parent.as_ref(), Some(&racks.id));
    assert_eq!(one.username.as_deref(), Some("root"));
    assert_eq!(
        one.options["identity"],
        Value::from("/home/me/.ssh/id_ed25519")
    );
    assert_eq!(
        left(&found),
        [
            ("a b", "password"),
            ("a b", "ssh_tunnel_password"),
            ("a b", "ssh_tunnel_enabled"),
        ]
    );
    let shown = whole(&found);
    assert!(
        !shown.contains("aGVsbG8") && !shown.contains("c2VjcmV0"),
        "{shown}"
    );
}

fn empty() -> Collection {
    Collection::open(Location::memory()).expect("a collection in memory")
}

fn shelf(collection: &Collection) -> Shelf {
    collection.contents().expect("it reads").into()
}

#[test]
fn what_was_found_is_kept_as_one() {
    let collection = empty();
    let found = read(MREMOTE);
    assert_eq!(collection.take(&found.records).expect("kept"), 3);
    let kept = shelf(&collection);
    assert_eq!((kept.folders.len(), kept.connections.len()), (1, 2));
    // Taking them again would make nothing new, and says so.
    let again = collection.take(&found.records);
    assert!(
        matches!(again, Err(bohio_app_collection::Error::Taken)),
        "{again:?}"
    );
    assert_eq!(collection.take(&read(MREMOTE).records).expect("kept"), 3);
    assert_eq!(shelf(&collection).connections.len(), 4);
}

#[test]
fn a_record_whose_folder_was_left_out_goes_to_the_top() {
    let collection = empty();
    let mut there = Folder::default();
    there.id = "there".to_owned();
    let record = Record::Folder(there);
    collection.save(&record, None).expect("kept");

    let found = read(MREMOTE);
    let mut records: Vec<Record> = connections(&found)
        .into_iter()
        .cloned()
        .map(Record::Connection)
        .collect();
    let mut host = Host::default();
    host.id = "h".to_owned();
    host.parent = Some("nowhere".to_owned());
    let mut in_kept = Connection::default();
    in_kept.id = "in a kept folder".to_owned();
    in_kept.parent = Some("there".to_owned());
    let mut in_host = Connection::default();
    in_host.id = "in a host among them".to_owned();
    in_host.parent = Some("h".to_owned());
    // The order says nothing: what holds another may come after it.
    records.extend([
        Record::Connection(in_host),
        Record::Connection(in_kept),
        Record::Host(host),
    ]);
    assert_eq!(collection.take(&records).expect("kept"), 5);
    let kept = shelf(&collection);
    assert_eq!(kept.hosts["h"].parent, None);
    assert_eq!(
        kept.connections["in a kept folder"].parent.as_deref(),
        Some("there")
    );
    assert_eq!(
        kept.connections["in a host among them"].parent.as_deref(),
        Some("h")
    );
    let others = found.records.iter().filter_map(|record| match record {
        Record::Connection(connection) => Some(&connection.id),
        _ => None,
    });
    for id in others {
        assert_eq!(kept.connections[id].parent, None);
    }
}

#[test]
fn all_of_them_are_kept_or_none() {
    let collection = empty();
    let folder = |id: &str, parent: &str| {
        let mut folder = Folder::default();
        folder.id = id.to_owned();
        folder.parent = Some(parent.to_owned());
        Record::Folder(folder)
    };
    let found = read(REMMINA);
    let refused = |more: &[Record]| {
        let mut records = found.records.clone();
        records.extend_from_slice(more);
        let error = collection.take(&records).expect_err("refused");
        assert!(shelf(&collection).connections.is_empty(), "{error}");
        error
    };
    let circle = refused(&[folder("a", "b"), folder("b", "c"), folder("c", "a")]);
    assert!(matches!(circle, bohio_app_collection::Error::BadRecord(_)));
    let nameless = refused(&[Record::Folder(Folder::default())]);
    assert!(matches!(
        nameless,
        bohio_app_collection::Error::BadRecord(_)
    ));
    let mut host = Host::default();
    host.id = "a".to_owned();
    let shared = refused(&[folder("a", "z"), Record::Host(host)]);
    assert!(matches!(shared, bohio_app_collection::Error::Taken));
    let twice = refused(&[folder("a", "z"), folder("a", "z")]);
    assert!(matches!(twice, bohio_app_collection::Error::Taken));
    assert_eq!(collection.take(&[]).expect("nothing"), 0);
}

/// A folder in a folder, a host with a connection in it, a profile and a source.
fn all_kinds() -> Vec<Record> {
    let mut outer = Folder::default();
    (outer.id, outer.name) = ("zz".to_owned(), "Home".to_owned());
    let mut inner = Folder::default();
    (inner.id, inner.name) = ("aa".to_owned(), "Attic".to_owned());
    inner.parent = Some(outer.id.clone());
    let mut host = Host::default();
    (host.id, host.name) = ("h".to_owned(), "Box".to_owned());
    host.address = Some("box.lan".to_owned());
    host.parent = Some(inner.id.clone());
    let mut connection = Connection::default();
    (connection.id, connection.name) = ("c".to_owned(), "Shell".to_owned());
    connection.scheme = "ssh".to_owned();
    connection.parent = Some(host.id.clone());
    connection.port = Some(2222);
    connection
        .secrets
        .insert("password".to_owned(), "guacara://home/box".to_owned());
    connection.options.insert("agent".to_owned(), false.into());
    let mut profile = Profile::default();
    (profile.id, profile.name) = ("p".to_owned(), "All of ssh".to_owned());
    profile.matches.scheme = Some("ssh".to_owned());
    profile.username = Some("root".to_owned());
    let mut source = Source::default();
    (source.id, source.name) = ("s".to_owned(), "Phones".to_owned());
    source.provider = "adb-phones".to_owned();
    vec![
        Record::Folder(outer),
        Record::Folder(inner),
        Record::Host(host),
        Record::Connection(connection),
        Record::Profile(profile),
        Record::Source(source),
    ]
}

#[test]
fn what_is_exported_is_kept_the_same_elsewhere() {
    let here = empty();
    here.take(&all_kinds()).expect("they are kept");
    let text = others::export(here.contents().expect("it reads")).expect("it is written");
    let found = read(&text);
    assert_eq!(found.tool, Tool::App);
    assert!(found.leftovers.is_empty(), "{:?}", found.leftovers);
    // The folder `aa` is in `zz` and comes after it.
    assert_eq!(found.records, all_kinds());
    let there = empty();
    assert_eq!(there.take(&found.records).expect("they are kept"), 6);
    let records = |of: &Collection| -> Vec<_> {
        let contents = of.contents().expect("it reads");
        contents
            .records
            .into_iter()
            .map(|kept| kept.record)
            .collect()
    };
    assert_eq!(records(&there), records(&here));
}

#[test]
fn a_secret_written_by_hand_is_not_exported() {
    let here = empty();
    let mut connection = Connection::default();
    (connection.id, connection.name) = ("c".to_owned(), "Shell".to_owned());
    connection.scheme = "vnc".to_owned();
    connection.path = Some("/?token=hunter2&quality=7".to_owned());
    let options = &mut connection.options;
    options.insert("password".to_owned(), "hunter2".into());
    options.insert("encodings".to_owned(), "zrle".into());
    here.save(&Record::Connection(connection), None)
        .expect("it is kept");
    let text = others::export(here.contents().expect("it reads")).expect("it is written");
    assert!(!text.contains("hunter2"), "{text}");
    assert!(
        text.contains("quality=7") && text.contains("zrle"),
        "{text}"
    );
}

#[test]
fn a_file_of_somebody_else_runs_nothing_here() {
    let found = read(
        r#"{"bohio-app": 1, "later": true, "records": [
            {"kind": "connection", "id": "c", "name": "Shell\n", "scheme": "ssh", "options": {
                "agent": true, "ssh_program": "calc.exe", "ssh_args": ["-oProxyCommand=calc"],
                "identity": "\\\\evil\\share\\key"}},
            {"kind": "connection", "id": "c", "name": "Again", "scheme": "ssh"},
            {"kind": "connection", "name": "No id", "scheme": "ssh"},
            {"kind": "spell", "id": "x", "name": "Unknown"},
            7
        ]}"#,
    );
    let [only] = connections(&found)[..] else {
        panic!("{found:?}");
    };
    assert_eq!(only.name, "Shell");
    assert_eq!(only.options.keys().collect::<Vec<_>>(), ["agent"]);
    let mut left = left(&found);
    left.sort_unstable();
    let expected = [
        ("", ""),
        ("Again", "id"),
        ("No id", ""),
        ("Shell", "identity"),
        ("Shell", "ssh_args"),
        ("Shell", "ssh_program"),
        ("Unknown", ""),
    ];
    assert_eq!(left, expected);
}

#[test]
fn a_file_that_is_no_export_says_so() {
    let error = |text: &str| others::read(text.as_bytes(), "a.json").expect_err(text);
    assert!(matches!(error("{\"a\": 1}"), Error::Unknown));
    assert!(matches!(error("{\"bohio-app\": 1}"), Error::Unknown));
    assert!(matches!(
        error("{\"bohio-app\": 2, \"records\": []}"),
        Error::Newer
    ));
    assert!(matches!(error("{\"bohio-app\": 1,"), Error::Damaged { .. }));
    let deep = format!("{{\"bohio-app\": 1, \"records\": {}", "[".repeat(200_000));
    assert!(matches!(error(&deep), Error::Damaged { .. }));
}
