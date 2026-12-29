//! What a connection opens with: its own statements, its source's, its host's and folders', and those of profiles.

use bohio_app_collection::{
    Connection, Folder, Host, Kind, Match, Profile, Record, Resolved, Shelf, Source, Stated,
};
use guatiao::Value;

fn text(value: &str) -> Option<String> {
    Some(value.to_owned())
}

/// `lab` holds `rack`, which holds the host `web`, which holds the connection `web-ssh`.
struct Lab {
    lab: Folder,
    rack: Folder,
    host: Host,
    connection: Connection,
    profiles: Vec<Profile>,
    sources: Vec<Source>,
}

impl Lab {
    fn new() -> Self {
        let (mut lab, mut rack) = (Folder::default(), Folder::default());
        (lab.id, lab.name) = ("f-lab".into(), "lab".into());
        (rack.id, rack.name, rack.parent) = ("f-rack".into(), "rack".into(), text("f-lab"));
        let mut host = Host::default();
        (host.id, host.address, host.parent) =
            ("web".into(), text("web.corp.example"), text("f-rack"));
        let mut connection = Connection::default();
        (connection.id, connection.scheme, connection.parent) =
            ("web-ssh".into(), "ssh".into(), text("web"));
        Self {
            lab,
            rack,
            host,
            connection,
            profiles: Vec::new(),
            sources: Vec::new(),
        }
    }

    fn profile(&mut self, id: &str, priority: i64, matches: Match) -> &mut Profile {
        let mut profile = Profile::default();
        (profile.id, profile.priority, profile.matches) = (id.into(), priority, matches);
        profile.username = text(id);
        self.profiles.push(profile);
        self.profiles.last_mut().expect("it was added")
    }

    fn shelf(&self) -> Shelf {
        let mut records = vec![
            Record::Folder(self.lab.clone()),
            Record::Folder(self.rack.clone()),
            Record::Host(self.host.clone()),
            Record::Connection(self.connection.clone()),
        ];
        records.extend(self.profiles.iter().cloned().map(Record::Profile));
        records.extend(self.sources.iter().cloned().map(Record::Source));
        records.into_iter().collect()
    }

    fn opens(&self) -> Resolved {
        self.shelf().connection("web-ssh").expect("it is there")
    }
}

fn host_is(pattern: &str) -> Match {
    let mut matches = Match::default();
    matches.host = text(pattern);
    matches
}

fn from<T: Clone>(stated: &Option<Stated<T>>) -> (T, Kind, &str) {
    let stated = stated.as_ref().expect("somebody states it");
    (stated.value.clone(), stated.by.kind, &stated.by.id)
}

#[test]
fn the_nearest_statement_counts_and_says_whose_it_is() {
    let mut lab = Lab::new();
    lab.lab.username = text("outer");
    lab.lab.via = text("gate");
    assert_eq!(
        from(&lab.opens().username),
        ("outer".into(), Kind::Folder, "f-lab")
    );
    lab.rack.username = text("inner");
    assert_eq!(
        from(&lab.opens().username),
        ("inner".into(), Kind::Folder, "f-rack")
    );
    lab.host.username = text("host");
    assert_eq!(
        from(&lab.opens().username),
        ("host".into(), Kind::Host, "web")
    );
    lab.connection.username = text("");
    let opens = lab.opens();
    assert_eq!(
        from(&opens.username),
        (String::new(), Kind::Connection, "web-ssh")
    );
    assert_eq!(from(&opens.via), ("gate".into(), Kind::Folder, "f-lab"));
    assert_eq!(
        from(&opens.address),
        ("web.corp.example".into(), Kind::Host, "web")
    );
}

#[test]
fn a_connection_states_its_own_relay_and_going_direct() {
    let mut lab = Lab::new();
    lab.host.via = text("gate");
    lab.connection.via = text("");
    assert_eq!(
        from(&lab.opens().via),
        (String::new(), Kind::Connection, "web-ssh")
    );
    lab.connection.via = text("other");
    lab.connection.driver = text("openssh");
    let opens = lab.opens();
    assert_eq!(
        from(&opens.via),
        ("other".into(), Kind::Connection, "web-ssh")
    );
    assert_eq!(
        from(&opens.driver),
        ("openssh".into(), Kind::Connection, "web-ssh")
    );
}

#[test]
fn options_and_secrets_come_one_by_one() {
    let mut lab = Lab::new();
    let option = |value: &str| Value::from(value);
    lab.lab.options.insert("agent".into(), option("outer"));
    lab.lab.options.insert("cipher".into(), option("outer"));
    lab.lab.secrets.insert("password".into(), "vault:1".into());
    lab.host.options.insert("agent".into(), option("host"));
    lab.connection
        .secrets
        .insert("key".into(), "vault:2".into());
    let opens = lab.opens();
    assert_eq!(opens.options["agent"].value, option("host"));
    assert_eq!(opens.options["cipher"].by.id, "f-lab");
    assert_eq!(opens.secrets["password"].value, "vault:1");
    assert_eq!(opens.secrets["key"].by.kind, Kind::Connection);
}

#[test]
fn a_folder_reaches_a_connection_filed_in_it_without_a_host() {
    let mut lab = Lab::new();
    lab.lab.username = text("outer");
    lab.connection.parent = text("f-rack");
    assert_eq!(
        from(&lab.opens().username),
        ("outer".into(), Kind::Folder, "f-lab")
    );
    assert_eq!(lab.opens().address, None);
}

#[test]
fn a_profile_counts_by_its_priority() {
    let mut lab = Lab::new();
    lab.host.username = text("host");
    lab.connection.username = text("own");
    lab.profile("low", 0, host_is("*.corp.example"));
    assert_eq!(from(&lab.opens().username).0, "own");
    lab.connection.username = None;
    assert_eq!(from(&lab.opens().username).0, "host");
    lab.profile("middle", 200, host_is("*.corp.example"));
    assert_eq!(
        from(&lab.opens().username),
        ("middle".into(), Kind::Profile, "middle")
    );
    lab.connection.username = text("own");
    assert_eq!(from(&lab.opens().username).0, "own");
    lab.profile("rule", 300, host_is("*.corp.example"));
    assert_eq!(from(&lab.opens().username).0, "rule");
}

#[test]
fn a_tie_between_profiles_goes_to_the_more_specific_then_to_the_lower_id() {
    let mut lab = Lab::new();
    lab.profile("b", 5, host_is("*"));
    lab.profile("a", 5, host_is("*"));
    assert_eq!(from(&lab.opens().username).0, "a");
    let mut both = host_is("*");
    both.scheme = text("ss?");
    lab.profile("z", 5, both);
    assert_eq!(from(&lab.opens().username).0, "z");
}

#[test]
fn an_address_a_port_and_a_path_of_a_profile_only_fill_in() {
    let mut lab = Lab::new();
    let mut matches = Match::default();
    matches.scheme = text("ssh");
    let profile = lab.profile("rule", 900, matches);
    (profile.address, profile.port, profile.path) = (text("else.where"), Some(2222), text("/x"));
    let opens = lab.opens();
    assert_eq!(from(&opens.address).0, "web.corp.example");
    assert_eq!(from(&opens.port), (2222, Kind::Profile, "rule"));
    assert_eq!(from(&opens.path).0, "/x");
    lab.host.address = None;
    lab.connection.port = Some(22);
    let opens = lab.opens();
    assert_eq!(from(&opens.address).0, "else.where");
    assert_eq!(from(&opens.port), (22, Kind::Connection, "web-ssh"));
}

#[test]
fn a_profile_applies_only_where_all_it_asks_for_holds() {
    let asks = |ask: fn(&mut Match)| {
        let mut lab = Lab::new();
        lab.connection.tags = vec!["linux".into(), "lab".into()];
        let mut matches = Match::default();
        ask(&mut matches);
        lab.profile("rule", 0, matches);
        lab.opens().username.is_some()
    };
    assert!(!asks(|_| {}), "a rule without a condition");
    assert!(asks(|m| m.tags = vec!["lab".into(), "linux".into()]));
    assert!(!asks(|m| m.tags = vec!["lab".into(), "windows".into()]));
    assert!(asks(|m| m.folder = text("lab/rack")));
    assert!(!asks(|m| m.folder = text("lab")));
    assert!(asks(|m| m.folder = text("lab/*")));
    assert!(asks(|m| m.folder = text("lab/rack/*")));
    assert!(!asks(|m| m.folder = text("la/*")));
    assert!(asks(|m| m.host = text("WEB.corp.*")));
    assert!(asks(|m| m.host = text("w?b.*.example")));
    assert!(!asks(|m| m.host = text("*.corp")));
    assert!(!asks(|m| m.host = text("corp.example")));
    assert!(asks(|m| m.scheme = text("ssh")));
    assert!(!asks(|m| {
        m.host = text("*");
        m.scheme = text("vnc");
    }));
    assert!(asks(|m| m.kind = Some(Kind::Connection)));
    assert!(!asks(|m| m.kind = Some(Kind::Host)));
}

#[test]
fn a_look_alike_name_is_not_the_host() {
    let mut lab = Lab::new();
    lab.profile("rule", 0, host_is("*.corp.example"));
    lab.host.address = text("web.corp.example.evil.test");
    assert_eq!(lab.opens().username, None);
}

#[test]
fn what_a_source_found_signs_in_with_the_account_of_that_source_alone() {
    let mut lab = Lab::new();
    for id in ["pve/one", "pve/two"] {
        let mut source = Source::default();
        (source.id, source.provider, source.username) = (id.into(), "pve".into(), text(id));
        source
            .secrets
            .insert("password".into(), format!("vault:{id}"));
        lab.sources.push(source);
    }
    lab.host.username = text("host");
    lab.connection.source = text("pve/two");
    let opens = lab.opens();
    assert_eq!(
        from(&opens.username),
        ("pve/two".into(), Kind::Source, "pve/two")
    );
    assert_eq!(opens.secrets["password"].value, "vault:pve/two");
    lab.connection.source = text("pve/gone");
    assert_eq!(from(&lab.opens().username).0, "host");
}

#[test]
fn a_host_and_a_source_get_what_profiles_give_them() {
    let mut lab = Lab::new();
    let of = |kind| {
        let mut matches = Match::default();
        matches.kind = Some(kind);
        matches
    };
    lab.profile("for-hosts", 0, of(Kind::Host));
    lab.profile("for-sources", 0, of(Kind::Source));
    let mut source = Source::default();
    (source.id, source.provider) = ("pve/one".into(), "pve".into());
    lab.sources.push(source);
    let shelf = lab.shelf();
    let host = shelf.host("web").expect("the host");
    assert_eq!(from(&host.username).0, "for-hosts");
    assert_eq!(from(&host.address).0, "web.corp.example");
    let source = shelf.source("pve/one").expect("the source");
    assert_eq!(from(&source.username).0, "for-sources");
    assert_eq!(source.scheme, "pve");
}

#[test]
fn folders_in_a_circle_end() {
    let mut lab = Lab::new();
    lab.lab.parent = text("f-rack");
    lab.lab.username = text("outer");
    assert_eq!(from(&lab.opens().username).0, "outer");
}
