//! An earlier version's file, taken over.

use std::collections::BTreeMap;

use bohio_app_collection::import::{self, Import};
use bohio_app_collection::{Collection, Kind, Leftover, Record, Shelf};
use coqui_db::Location;
use guatiao::{Map, ToValue, Value};
use guatiao_serde::Presentation;
use guatiao_serde::text::json;

const FILE: &str = r#"
version = 1
unlock-policy = "session"
lock-on-system-lock = true
keep-history = false
color = "green"

[[folders]]
id = "f"
name = "Lab"
username = "root"
secret = "enc:v1:FOLDER"
note = "mine"

[[hosts]]
id = "h"
name = "Web"
address = "web.lan"
parent_id = "f"
proxy = "none"
tags = ["linux"]

[[hosts.sessions]]
id = "s"
name = "Shell"
scheme = "ssh"
port = 2222
tags = ["inline"]
options = { agent = true, batey-backend = "openssh" }

[[connections]]
id = "c"
name = "Console"
scheme = "vnc"
address = "bmc.lan"
port = 0
rest = "/websockify?x=1"
provider_id = "pve/lab/qemu/100"
parent_id = "h"
username = ""
secret = "enc:v1:CONNECTION"
proxy = "gate"
options = { quality = { value = 7, sensitive = false }, token = { value = "enc:v1:TOKEN", sensitive = true } }

[[connections]]
id = "broken"
name = "No protocol"
secret = "enc:v1:BROKEN"

[[profile]]
id = "p"
name = "Corp"
priority = 300
match-tags = ["linux"]
match-uri = "*.lan"
match-kind = "provider"
username = "admin"
password = "enc:v1:PROFILE"

[[provider]]
id = "pve"
instance_id = "lab"
label = "Cluster"
[provider.options]
host = "pve.lan"
tls-verify = "custom-ca"
tls-ca = "/etc/pve-root-ca.pem"
username = "me@pam"
password = { value = "enc:v1:PROVIDER", sensitive = true }

[[history]]
id = "o"
connection_id = "c"
name = "Console"
scheme = "vnc"
address = "bmc.lan"
opened_at = "2026-08-19T10:11:12.123456Z"
outcome = "opened"

[security]
version = 1
salt = "SALT"
"#;

/// All that `it` holds as text. Its debug text does not show what a value is.
fn whole(it: &impl ToValue) -> String {
    let value = it.to_value().expect("a value");
    json::to_string_pretty(&value, Presentation::new()).expect("a text")
}

fn all_of(import: &Import) -> String {
    [
        whole(&import.records),
        whole(&import.openings),
        whole(&import.choices),
        whole(&import.leftovers),
    ]
    .concat()
}

fn read(text: &str) -> Import {
    import::text(text.as_bytes(), "config.toml").expect("it reads")
}

fn left<'a>(import: &'a Import, section: &str, field: &str) -> &'a Leftover {
    import
        .leftovers
        .iter()
        .find(|left| left.section == section && left.field == field)
        .unwrap_or_else(|| panic!("{section} {field} is not told: {:#?}", import.leftovers))
}

#[test]
fn everything_has_a_place_or_is_told() {
    let import = read(FILE);
    let shelf: Shelf = import.records.iter().cloned().collect();

    let folder = &shelf.folders["f"];
    assert_eq!(
        (folder.name.as_str(), folder.username.as_deref()),
        ("Lab", Some("root"))
    );
    let host = &shelf.hosts["h"];
    assert_eq!(host.address.as_deref(), Some("web.lan"));
    assert_eq!(host.parent.as_deref(), Some("f"));
    assert_eq!(host.via.as_deref(), Some(""), "none goes direct");

    let session = &shelf.connections["s"];
    assert_eq!(session.parent.as_deref(), Some("h"));
    assert_eq!(
        (session.address.as_deref(), session.port),
        (None, Some(2222))
    );
    assert_eq!(session.tags, ["inline"]);
    assert_eq!(session.driver, None);
    assert_eq!(session.options["client"], Value::from("openssh"));
    assert_eq!(session.options.len(), 2);

    let console = &shelf.connections["c"];
    assert_eq!(
        (console.port, console.path.as_deref()),
        (None, Some("/websockify?x=1"))
    );
    assert_eq!(console.username.as_deref(), Some(""));
    assert_eq!(console.via.as_deref(), Some("gate"));
    assert_eq!(console.options["quality"], Value::from(7));
    assert_eq!(console.source.as_deref(), Some("pve/lab"));
    assert_eq!(console.found.as_deref(), Some("qemu/100"));

    let profile = &shelf.profiles["p"];
    assert_eq!(
        (profile.priority, profile.matches.kind),
        (300, Some(Kind::Source))
    );
    assert_eq!(profile.matches.host.as_deref(), Some("*.lan"));

    let source = &shelf.sources["pve/lab"];
    assert_eq!(source.name, "Cluster");
    assert_eq!(source.username.as_deref(), Some("me@pam"));
    assert_eq!(source.provider, "proxmox");
    assert_eq!(
        source.options.keys().collect::<Vec<_>>(),
        ["ca_file", "host", "tls"]
    );
    assert_eq!(source.options["tls"], Value::from("ca"));
    // The console signs in with the source that found it, unless it says otherwise, as it does.
    let opens = shelf.connection("c").expect("it is there");
    assert_eq!(opens.username.expect("stated").by.kind, Kind::Connection);

    assert_eq!(import.openings.len(), 1);
    assert_eq!(
        import.openings[0].at.to_string(),
        "2026-08-19T10:11:12.123456Z"
    );
    assert!(!import.choices.keep_history);
    assert_eq!(import.choices.unlock.as_deref(), Some("session"));
    assert_eq!(import.choices.lock_with_system, Some(true));

    assert_eq!(left(&import, "color", "").value, Some(Value::from("green")));
    assert_eq!(
        left(&import, "folders", "note").value,
        Some(Value::from("mine"))
    );
    let broken = left(&import, "connections", "scheme");
    assert_eq!((broken.entry, broken.words.as_str()), (2, "it is missing"));
    assert!(broken.value.is_some());
    let secrets = [
        ("folders", "secret"),
        ("connections", "secret"),
        ("connections", "options.token"),
        ("profile", "password"),
        ("provider", "options.password"),
        ("security", ""),
    ];
    for (section, field) in secrets {
        assert_eq!(left(&import, section, field).value, None);
    }
    assert_eq!(import.leftovers.len(), secrets.len() + 3);
    let all = all_of(&import);
    assert!(!all.contains("enc:v1:") && !all.contains("SALT"), "{all}");
}

#[test]
fn settings_have_the_names_of_today() {
    let import = read(
        r#"
[[connections]]
id = "ssh"
scheme = "ssh+rust"
address = "attic"
options = { keyfile = "C:/keys/id", known-hosts = "", term = "vt220", askpass = true }

[[connections]]
id = "openssh"
scheme = "ssh+openssh"
address = "attic"
options = { ssh_exe = "C:/ssh.exe", term = "xterm-256color" }

[[connections]]
id = "line"
scheme = "rfc2217"
backend = "serial"
address = "attic"
options = { baud = 9600, bits = "7", parity = "even", stop = "2", flow = "hardware" }

[[connections]]
id = "screen"
scheme = "vnc+rust"
backend = "vnc-rust"
address = "attic"
options = { tls-verify = "custom-ca", tls-ca = "C:/ca.pem", shared = false }

[[connections]]
id = "asked"
scheme = "vnc"
address = "attic"
options = { tls-verify = "ask", tls-ca = "" }

[[connections]]
id = "console"
scheme = "vnc+idrac"
address = "attic"
rest = "?tls-verify=insecure&password=hunter2"

[[connections]]
id = "windows"
scheme = "rdp"
backend = "rdp"
address = "attic"
options = { domain = "LAB", auth = "userpass", "auth.mode" = "kerberos", "auth.kdc" = "dc.lan", audio = "true", width = "1280" }

[[connections]]
id = "windows sso"
scheme = "rdp"
address = "attic"
options = { auth = "sso", "auth.mode" = "ntlm", "auth.kdc" = "dc.lan", tls-verify = "insecure" }

[[connections]]
id = "page"
scheme = "https"
address = "attic"
rest = "?tls-verify=insecure"

[[connections]]
id = "putty"
scheme = "ssh+putty"
address = "attic"

[[connections]]
id = "phone"
scheme = "adb"
backend = "scrcpy"
address = "R5CX"
options = { max-size = "0", scrcpy-server = "C:/scrcpy-server", scrcpy-version = "4.0" }

[[connections]]
id = "phone shell"
scheme = "adb+shell"
backend = "adb-shell"
address = "R5CX"
options = { adb = "C:/adb.exe", shell-protocol = "auto", term = "xterm-256color" }

[[profile]]
id = "p"
options = { baud = 19200, term = "vt100", tls-verify = "insecure" }
"#,
    );
    let shelf: Shelf = import.records.iter().cloned().collect();
    let of = |id: &str| {
        let it = &shelf.connections[id];
        (it.scheme.clone(), it.driver.clone(), whole(&it.options))
    };
    let told = |id: &str, scheme: &str, options: &[(&str, Value)]| {
        let options = options.iter();
        let options = options.map(|(name, value)| ((*name).to_owned(), value.clone()));
        let options = whole(&options.collect::<BTreeMap<_, _>>());
        assert_eq!(of(id), (scheme.to_owned(), None, options), "{id}");
    };
    let mut show = Map::new();
    show.set("surface", Value::from("terminal"));
    show.set("term", Value::from("vt220"));
    told(
        "ssh",
        "ssh",
        &[
            ("identity", "C:/keys/id".into()),
            ("show", Value::from(show)),
        ],
    );
    told(
        "openssh",
        "ssh",
        &[
            ("client", "openssh".into()),
            ("ssh_program", "C:/ssh.exe".into()),
        ],
    );
    told(
        "line",
        "rfc2217",
        &[
            ("baud_rate", 9600.into()),
            ("data_bits", "7".into()),
            ("flow_control", "hardware".into()),
            ("parity", "even".into()),
            ("stop_bits", "2".into()),
        ],
    );
    told(
        "screen",
        "vnc",
        &[
            ("ca_file", "C:/ca.pem".into()),
            ("shared", false.into()),
            ("tls", "ca".into()),
        ],
    );
    told("asked", "vnc", &[]);
    told("console", "vnc+idrac", &[("tls", "insecure".into())]);
    assert_eq!(shelf.connections["console"].path, None);
    told(
        "phone",
        "adb",
        &[
            ("server_file", "C:/scrcpy-server".into()),
            ("server_version", "4.0".into()),
        ],
    );
    told("phone shell", "adb+shell", &[("adb", "C:/adb.exe".into())]);
    told(
        "windows",
        "rdp",
        &[
            ("auth", "kerberos".into()),
            ("domain", "LAB".into()),
            ("kdc", "dc.lan".into()),
            ("sound", "true".into()),
            ("width", "1280".into()),
        ],
    );
    let plain = [("auth", "ntlm".into()), ("tls", "insecure".into())];
    told("windows sso", "rdp", &plain);
    told("page", "https", &[]);
    let page = &shelf.connections["page"];
    assert_eq!(page.path.as_deref(), Some("?tls-verify=insecure"));
    let putty = &shelf.connections["putty"];
    assert_eq!(
        (putty.scheme.as_str(), putty.driver.as_deref()),
        ("ssh", Some("putty"))
    );
    // A profile is for several protocols: what it says of them stays as it was.
    let profile = &shelf.profiles["p"].options;
    assert_eq!(
        profile.keys().collect::<Vec<_>>(),
        ["baud_rate", "term", "tls-verify"]
    );
    let left = left(&import, "connections", "options.askpass");
    assert_eq!((left.entry, &left.value), (1, &Some(Value::from(true))));
    assert_eq!(
        self::left(&import, "connections", "rest.password").value,
        None
    );
    let single = self::left(&import, "connections", "options.auth");
    assert_eq!(single.value, Some(Value::from("sso")));
    self::left(&import, "connections", "options.auth.kdc");
    assert_eq!(import.leftovers.len(), 5);
    assert!(!all_of(&import).contains("hunter2"));
}

#[test]
fn taking_it_over_twice_changes_nothing() {
    let import = read(FILE);
    let collection = Collection::open(Location::memory()).expect("a collection");
    assert_eq!(collection.take_over(&import).expect("taken over"), 7);
    let first = collection.contents().expect("it reads");
    assert_eq!(collection.take_over(&import).expect("again"), 0);
    assert_eq!(collection.contents().expect("it reads"), first);
    assert_eq!(collection.history().expect("it reads"), import.openings);
    assert_eq!(collection.choices().expect("it reads"), import.choices);
    assert_eq!(collection.leftovers().expect("it reads"), import.leftovers);
    collection.clear_leftovers().expect("seen");
    assert!(collection.leftovers().expect("it reads").is_empty());
}

#[test]
fn records_that_do_not_fit_together_are_untangled_and_told() {
    let import = read(
        r#"
folders = [
  { id = "a", name = "A", parent_id = "b" },
  { id = "b", name = "B", parent_id = "a" },
  { id = "c", name = "C", parent_id = "gone" },
]
hosts = [{ id = "a", name = "same id" }]
connections = [
  { id = "x", scheme = "ssh", parent_id = "gone", provider_id = "pve/1" },
  "not an entry",
]
"#,
    );
    let collection = Collection::open(Location::memory()).expect("a collection");
    collection.take_over(&import).expect("taken over");
    let shelf: Shelf = collection.contents().expect("it reads").into();
    assert_eq!(shelf.folders.len(), 3);
    assert_eq!(shelf.folders["a"].parent, None);
    assert_eq!(shelf.folders["b"].parent.as_deref(), Some("a"));
    assert_eq!(shelf.connections["x"].parent, None);
    // Whoever saves them again is not refused.
    for kept in collection.contents().expect("it reads").records {
        collection
            .save(&kept.record, Some(kept.revision))
            .expect("it fits");
    }
    assert!(left(&import, "hosts a", "").value.is_some());
    for of in ["folders a", "folders c", "connections x"] {
        assert!(left(&import, of, "parent_id").value.is_some());
    }
    assert_eq!(
        left(&import, "connections", "provider_id").value,
        Some(Value::from("pve/1"))
    );
    assert_eq!(left(&import, "connections", "").entry, 2);
}

#[test]
fn json_and_yaml_read_the_same() {
    let toml = read("[[folders]]\nid = 'f'\nname = 'Lab'\n");
    let json = br#"{"folders": [{"id": "f", "name": "Lab", "username": null}]}"#;
    let yaml = b"folders:\n  - id: f\n    name: Lab\n";
    assert_eq!(import::text(json, "config.json").expect("JSON"), toml);
    assert_eq!(import::text(yaml, "config.yaml").expect("YAML"), toml);
    assert!(matches!(toml.records[..], [Record::Folder(_)]));
    assert_eq!(read(""), Import::default(), "a file with nothing in it");
    assert!(import::text(b"= broken", "config.toml").is_err());
}

/// The file named by `BOHIO_APP_IMPORT`, for a look at a real one: it prints what was left over, never a value.
#[test]
#[ignore = "needs a file of the person's own"]
fn a_real_file_is_taken_over() {
    let path = std::env::var_os("BOHIO_APP_IMPORT").expect("BOHIO_APP_IMPORT names the file");
    let import = import::file(path.as_ref()).expect("it reads");
    let collection = Collection::open(Location::memory()).expect("a collection");
    let new = collection.take_over(&import).expect("taken over");
    println!(
        "{} records, {} openings, {new} new",
        import.records.len(),
        import.openings.len()
    );
    for left in collection.leftovers().expect("it reads") {
        println!(
            "left: {} {} {:?}: {}",
            left.section, left.entry, left.field, left.words
        );
    }
    let shelf: Shelf = collection.contents().expect("it reads").into();
    for id in shelf.connections.keys() {
        let opens = shelf.connection(id).expect("it is there");
        println!(
            "a {} connection opens with an address {}, a user name {}, settings {:?}",
            opens.scheme,
            opens.address.is_some(),
            opens.username.is_some(),
            opens.options.keys().collect::<Vec<_>>()
        );
    }
}

#[test]
fn a_server_console_keeps_its_settings_and_its_wait_stays_in_milliseconds() {
    let import = read(
        r#"
[[connections]]
id = "said"
scheme = "ipmi"
backend = "ipmi"
address = "bmc"
username = "admin"
rest = "?cipher-suite=17&privilege=administrator&timeout=2500&retries=3&password=hunter2"

[[connections]]
id = "stated"
scheme = "ipmi"
address = "bmc"
options = { cipher-suite = "3", timeout = 1500, privilege = "Admin" }

[[connections]]
id = "other"
scheme = "ssh"
address = "attic"
options = { timeout = 30 }
"#,
    );
    let shelf: Shelf = import.records.iter().cloned().collect();
    let option = |id: &str, name: &str| shelf.connections[id].options.get(name).cloned();
    let said = &shelf.connections["said"];
    assert_eq!(
        (
            said.scheme.as_str(),
            said.driver.as_deref(),
            said.path.as_deref()
        ),
        ("ipmi", None, None)
    );
    assert_eq!(said.username.as_deref(), Some("admin"));
    assert_eq!(option("said", "cipher_suite"), Some("17".into()));
    assert_eq!(option("said", "privilege"), Some("administrator".into()));
    assert_eq!(option("said", "timeout"), Some("2500ms".into()));
    assert_eq!(option("said", "retries"), Some("3".into()));
    assert_eq!(option("stated", "cipher_suite"), Some("3".into()));
    assert_eq!(option("stated", "timeout"), Some("1500ms".into()));
    assert_eq!(option("stated", "privilege"), Some("administrator".into()));
    assert_eq!(option("other", "timeout"), Some(30.into()));
    assert_eq!(left(&import, "connections", "rest.password").value, None);
    assert!(!all_of(&import).contains("hunter2"));
}
