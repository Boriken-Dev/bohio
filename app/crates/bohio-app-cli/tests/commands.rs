//! The commands that read and write what is kept, as the program is run.

mod support;

use std::collections::BTreeMap;

use bohio_app_collection::{Match, Profile, Record, Shelf, Trusted};
use coqui_peer::PeerId;
use guatiao::{Timestamp, Value};

use support::*;

/// An id as an app shows of itself.
fn id() -> String {
    let identity = cabuya::auth::Identity::generate(cabuya::auth::Method::DEFAULT).expect("a key");
    let id: PeerId = identity.peer_id();
    id.to_string()
}

#[test]
fn what_reads_says_that_nothing_is_kept_and_makes_nothing() {
    let home = Home::new();
    for args in [
        &["list"][..],
        &["list", "--resolve"],
        &["guests"],
        &["guests", "list"],
        &["trusted"],
    ] {
        let said = home.binary(args);
        assert_eq!(said.status, 0, "{args:?}: {said:?}");
        assert_eq!(said.err, "nothing is kept yet\n", "{args:?}");
        assert_eq!(said.out, "", "{args:?}");
    }
    let said = home.binary(&["list", "--format", "json"]);
    assert_eq!(said.status, 0);
    assert!(said.out.contains("\"connections\": []"), "{said:?}");
    for args in [
        &["trusted", "forget", "ssh://x:22"][..],
        &["guests", "remove", "x"],
    ] {
        assert_eq!(home.binary(args).status, 2, "{args:?}");
    }
    assert!(home.is_empty(), "nothing was made");
}

#[test]
fn a_folder_that_is_not_there_is_not_made() {
    let home = Home::new();
    let gone = home.file("gone");
    let said = home
        .command(&["list"])
        .env("BOHIO_APP_HOME", &gone)
        .output()
        .expect("it runs");
    assert!(said.status.success());
    assert!(!gone.exists());
}

#[test]
fn wrong_use_is_two_and_about_says_the_build_only() {
    let home = Home::new();
    for args in [
        &["fly"][..],
        &["connect"],
        &["list", "--format", "xml"],
        &["guests", "allow", "x"],
    ] {
        assert_eq!(home.binary(args).status, 2, "{args:?}");
    }
    let help = home.binary(&["--help"]);
    assert_eq!(help.status, 0);
    assert!(help.out.contains("BOHIO_APP_HOME"), "{help:?}");

    let about = home.binary(&["about"]);
    assert_eq!(about.status, 0);
    assert!(
        about
            .out
            .starts_with(concat!("bohio-app-cli ", env!("CARGO_PKG_VERSION")))
    );
    assert!(about.out.contains(std::env::consts::ARCH));
    let here = home.path().to_str().expect("a path");
    assert!(!about.out.contains(here), "{about:?}");

    let licences = home.binary(&["licences"]);
    assert_eq!(licences.status, 0);
    assert!(
        licences.out.contains("Permission is hereby granted") && licences.out.contains("crossterm"),
        "{licences:?}"
    );
    assert!(home.is_empty());
}

/// A collection with a folder in a folder, a host, and connections that inherit from them.
fn kept() -> Home {
    let home = Home::new();
    home.keep(folder("prod", "Prod", None));
    home.keep(folder("web", "Web", Some("prod")));
    let mut front = host("front", "front-1", "front.example", Some("web"));
    front.tags = vec!["edge".to_owned()];
    front.username = Some("ana".to_owned());
    // Written by hand where a reference belongs.
    front
        .options
        .insert("api_token".to_owned(), Value::from("t0ken-by-hand"));
    front.secrets = BTreeMap::from([("password".to_owned(), "secret:home/front#pw".to_owned())]);
    home.keep(Record::Host(front));
    let mut shell = connection("c-shell", "shell", "ssh", Some("front"));
    shell.port = Some(2222);
    shell.tags = vec!["ops".to_owned()];
    shell.options.insert("agent".to_owned(), Value::from(false));
    home.keep(Record::Connection(shell));
    let mut screen = connection("c-screen", "screen\u{1b}[2J", "vnc", None);
    screen.address = Some("10.0.0.9".to_owned());
    home.keep(Record::Connection(screen));
    home
}

#[test]
fn list_says_what_is_kept_and_never_a_password() {
    let home = kept();
    let said = home.binary(&["list"]);
    assert_eq!(said.status, 0, "{said:?}");
    let shell = said
        .out
        .lines()
        .find(|line| line.starts_with("shell "))
        .expect("the connection");
    for word in [
        "Prod / Web / front-1",
        "ops,edge",
        "ssh://ana@front.example:2222",
        "kept",
    ] {
        assert!(shell.contains(word), "{word}: {said:?}");
    }
    assert!(!said.out.contains('\u{1b}'), "{said:?}");

    let resolved = home.binary(&["list", "--resolve"]);
    for words in [
        "from host front-1",
        "from connection shell",
        "kept, from host front-1",
        "a terminal",
        "a screen",
    ] {
        assert!(resolved.out.contains(words), "{words}: {resolved:?}");
    }

    let json = home.binary(&["list", "--resolve", "--format", "json"]);
    assert!(json.out.contains("\"id\": \"c-shell\""), "{json:?}");
    assert!(json.out.contains("\"password\": true"), "{json:?}");

    for said in [&said, &resolved, &json] {
        // Where the password is kept is not said either.
        assert!(!said.out.contains("secret:"), "{said:?}");
        assert!(!said.out.contains("home/front"), "{said:?}");
        assert!(!said.out.contains("t0ken-by-hand"), "{said:?}");
    }
    assert!(resolved.out.contains("(not shown)"), "{resolved:?}");
}

#[test]
fn list_takes_tags_and_a_folder_by_name_or_id() {
    let home = kept();
    let names = |args: &[&str]| {
        let said = home.binary(args);
        assert_eq!(said.status, 0, "{said:?}");
        let ids = ["c-shell", "c-screen"];
        ids.into_iter()
            .filter(|id| said.out.contains(&format!("\"id\": \"{id}\"")))
            .collect::<Vec<_>>()
    };
    let json = ["list", "--format", "json"];
    let with = |more: &[&'static str]| [&json[..], more].concat();
    assert_eq!(names(&with(&["--tag", "edge"])), ["c-shell"]);
    assert_eq!(
        names(&with(&["--tag", "edge", "--tag", "ops"])),
        ["c-shell"]
    );
    assert!(names(&with(&["--tag", "edge", "--tag", "none"])).is_empty());
    assert_eq!(names(&with(&["--folder", "Prod"])), ["c-shell"]);
    assert_eq!(names(&with(&["--folder", "web"])), ["c-shell"]);
    let unknown = home.binary(&["list", "--folder", "Nowhere"]);
    assert_eq!(unknown.status, 2, "{unknown:?}");
}

#[test]
fn a_config_names_another_place() {
    let home = kept();
    let other = home.file("other.cfg");
    std::fs::write(&other, "collection = 'other.sqlite3'\n").expect("written");
    let other = other.to_str().expect("a path");
    let said = home.binary(&["list", "--config", other]);
    assert_eq!(said.status, 0, "{said:?}");
    assert_eq!(said.out, "");
    assert!(!home.file("other.sqlite3").exists());
    let missing = home.binary(&["list", "--config", "no-such.cfg"]);
    assert_eq!(missing.status, 1, "{missing:?}");
}

#[test]
fn guests_are_let_in_given_folders_and_turned_away() {
    let home = kept();
    let app = id();
    assert_eq!(home.binary(&["guests"]).status, 0);
    let wrong = home.binary(&["guests", "allow", "not-an-id", "--name", "X"]);
    assert_eq!(wrong.status, 2, "{wrong:?}");
    let nowhere = home.binary(&[
        "guests", "allow", &app, "--name", "Laptop", "--folder", "No",
    ]);
    assert_eq!(nowhere.status, 2, "{nowhere:?}");
    assert_eq!(home.collection().shared().expect("shared").guests, []);

    let allowed = home.binary(&[
        "guests", "allow", &app, "--name", "Laptop", "--folder", "Web",
    ]);
    assert_eq!(allowed.status, 0, "{allowed:?}");
    let shared = home.collection().shared().expect("shared");
    assert_eq!(shared.guests[0].name, "Laptop");
    assert_eq!(shared.shares[0].record.as_deref(), Some("web"));
    assert_eq!(shared.shares[0].rights, ["operator"]);
    let since = shared.guests[0].at;

    // Again, by another name: the same guest, since when it was, with the same share.
    let again = home.binary(&["guests", "allow", &app, "--name", "Desk", "--folder", "web"]);
    assert_eq!(again.status, 0, "{again:?}");
    let shared = home.collection().shared().expect("shared");
    assert_eq!(shared.guests.len(), 1);
    assert_eq!(shared.guests[0].at, since);
    assert_eq!(shared.shares.len(), 1);

    let listed = home.binary(&["guests", "list"]);
    for words in ["Desk", app.as_str(), "operator on the folder Web"] {
        assert!(listed.out.contains(words), "{words}: {listed:?}");
    }
    let removed = home.binary(&["guests", "remove", &app]);
    assert_eq!(removed.status, 0, "{removed:?}");
    assert_eq!(home.collection().shared().expect("shared").guests, []);
    assert_eq!(home.binary(&["guests", "remove", &app]).status, 2);
}

#[test]
fn trusted_machines_are_listed_and_forgotten() {
    let home = Home::new();
    let at = Timestamp::from_unix(0, 0).expect("a time");
    let machine = "ssh://box.example:22";
    home.collection()
        .trust(&Trusted::new(machine, "ed25519", "sha256:abc", at))
        .expect("trusted");
    let listed = home.binary(&["trusted"]);
    assert!(listed.out.contains(machine), "{listed:?}");
    assert!(listed.out.contains("sha256:abc"), "{listed:?}");
    assert_eq!(home.binary(&["trusted", "forget", "ssh://box"]).status, 2);
    let forgotten = home.binary(&["trusted", "forget", machine]);
    assert_eq!(forgotten.status, 0, "{forgotten:?}");
    assert_eq!(home.collection().all_trusted().expect("read"), []);
}

#[test]
fn connect_says_what_it_does_not_do() {
    let home = kept();
    // Nothing here is a console.
    let said = home.binary(&["connect", "shell"]);
    assert_eq!(said.status, 2, "{said:?}");
    assert!(said.err.contains("--terminal"), "{said:?}");

    let screen = home.binary(&["connect", "--terminal", "--id", "c-screen"]);
    assert_eq!(screen.status, 1, "{screen:?}");
    assert!(screen.err.contains("app"), "{screen:?}");
    assert!(!screen.err.contains('\u{1b}'), "{screen:?}");
    let address = home.binary(&["connect", "--terminal", "vnc://10.0.0.9"]);
    assert_eq!(address.status, 1, "{address:?}");

    let secret = home.binary(&["connect", "--terminal", "ssh://ana:hunter2@box.example"]);
    assert_eq!(secret.status, 2, "{secret:?}");
    let bare = home.binary(&["connect", "--terminal", "ana:hunter2@box.example"]);
    assert_eq!(bare.status, 2, "{bare:?}");
    for said in [&secret, &bare] {
        assert!(!format!("{said:?}").contains("hunter2"), "{said:?}");
    }

    let unknown = home.binary(&["connect", "--terminal", "no such thing"]);
    assert_eq!(unknown.status, 2, "{unknown:?}");
    assert!(
        unknown.err.contains("no connection is named"),
        "{unknown:?}"
    );
    let id = home.binary(&["connect", "--terminal", "--id", "nope"]);
    assert_eq!(id.status, 2, "{id:?}");

    home.keep(Record::Connection({
        let mut twin = connection("c-twin", "shell", "ssh", None);
        twin.address = Some("twin.example".to_owned());
        twin
    }));
    let several = home.binary(&["connect", "--terminal", "shell"]);
    assert_eq!(several.status, 2, "{several:?}");
    for word in ["c-shell", "c-twin", "--id"] {
        assert!(several.err.contains(word), "{word}: {several:?}");
    }
    let other = home.binary(&["connect", "--terminal", "--id", "c-twin", "web"]);
    assert_eq!(other.status, 2, "{other:?}");
}

#[test]
fn protocols_are_told_and_the_settings_of_one_as_a_schema() {
    let home = Home::new();
    let said = home.binary(&["protocols"]);
    assert_eq!(said.status, 0, "{said:?}");
    let row = |scheme: &str| {
        let line = said
            .out
            .lines()
            .find(|line| line.split_whitespace().next() == Some(scheme))
            .expect(scheme);
        line.split_whitespace().skip(1).collect::<Vec<_>>()
    };
    assert_eq!(row("ssh"), ["terminal", "22"]);
    assert_eq!(row("telnet"), ["terminal", "23", "yes"]);
    assert_eq!(row("nt"), ["either", "3389"]);
    assert_eq!(row("ipmi"), ["terminal", "623"]);
    assert_eq!(row("serial"), ["terminal"]);

    let json = home.binary(&["protocols", "--format", "json"]);
    for words in ["\"scheme\": \"vnc\"", "\"screen\": true", "\"port\": 5900"] {
        assert!(json.out.contains(words), "{words}: {json:?}");
    }

    let schema = home.binary(&["schema", "ssh"]);
    assert_eq!(schema.status, 0, "{schema:?}");
    assert!(schema.out.contains("\"properties\""), "{schema:?}");
    assert!(schema.out.contains("\"known_hosts\""), "{schema:?}");
    for left_out in ["\"host\":", "\"port\":", "\"user\":", "\"password\":"] {
        assert!(!schema.out.contains(left_out), "{left_out}: {schema:?}");
    }
    let unknown = home.binary(&["schema", "gopher"]);
    assert_eq!(unknown.status, 2, "{unknown:?}");
    assert!(unknown.err.contains("ssh"), "{unknown:?}");
    assert_eq!(unknown.out, "");
    assert!(home.is_empty());
}

/// A profile for what `matches` says, naming the user `user`.
fn profile(id: &str, priority: i64, matches: Match, user: Option<&str>) -> Profile {
    let mut row = Profile::default();
    row.id = id.to_owned();
    row.name = id.to_owned();
    row.priority = priority;
    row.matches = matches;
    row.username = user.map(str::to_owned);
    row
}

#[test]
fn profiles_are_told_by_priority_with_what_each_gives() {
    let home = kept();
    let mut tagged = Match::default();
    tagged.tags = vec!["ops".to_owned()];
    let mut office = profile("office", 200, tagged, Some("root"));
    office.secrets = BTreeMap::from([("password".to_owned(), "secret:home/office#pw".to_owned())]);
    home.keep(Record::Profile(office));
    let mut front = Match::default();
    front.host = Some("front.*".to_owned());
    // Outranked by the host, which names a user too.
    let mut low = profile("low", 1, front, Some("nobody"));
    low.options
        .insert("compression".to_owned(), Value::from(true));
    low.options
        .insert("api_token".to_owned(), Value::from("t0ken-low"));
    home.keep(Record::Profile(low));
    let mut none = Match::default();
    none.host = Some("nothing.*".to_owned());
    home.keep(Record::Profile(profile("idle", 0, none, Some("ghost"))));

    let all = home.binary(&["profiles"]);
    assert_eq!(all.status, 0, "{all:?}");
    let at = |words: &str| {
        all.out
            .find(words)
            .unwrap_or_else(|| panic!("{words}: {all:?}"))
    };
    assert!(at("office  (priority 200)") < at("low  (priority 1)"));
    assert!(at("low  (priority 1)") < at("idle  (priority 0)  applies to no kept connection"));
    assert_eq!(all.out.matches("no kept connection").count(), 1, "{all:?}");
    for words in ["tags ops", "host front.*", "nobody", "ghost", "compression"] {
        at(words);
    }

    let one = home.binary(&["profiles", "--for", "shell"]);
    assert_eq!(one.status, 0, "{one:?}");
    for words in ["office", "root", "password", "low", "compression"] {
        assert!(one.out.contains(words), "{words}: {one:?}");
    }
    for words in ["nobody", "idle", "ghost"] {
        assert!(!one.out.contains(words), "{words}: {one:?}");
    }

    let json = home.binary(&["profiles", "--for", "c-shell", "--format", "json"]);
    assert!(json.out.contains("\"secrets\""), "{json:?}");
    for said in [&all, &one, &json] {
        assert!(!said.out.contains("secret:"), "{said:?}");
        assert!(!said.out.contains("t0ken-low"), "{said:?}");
    }
    assert_eq!(home.binary(&["profiles", "--for", "nope"]).status, 2);
}

#[test]
fn a_connection_is_added_renamed_and_moved() {
    let home = Home::new();
    for args in [
        &["add", "ssh://ana:hunter2@box.example"][..],
        &["add", "gopher://box.example"],
        &["add", "box.example", "--in", "Nowhere"],
        &["rename", "x", "y"],
        &["remove", "x", "--yes"],
    ] {
        let said = home.binary(args);
        assert_eq!(said.status, 2, "{args:?}: {said:?}");
        assert!(!said.err.contains("hunter2"), "{said:?}");
    }
    assert!(home.is_empty(), "nothing was made");

    home.keep(folder("prod", "Prod", None));
    home.keep(Record::Host(host(
        "front",
        "front-1",
        "front.example",
        None,
    )));
    let done = |args: &[&str]| {
        let said = home.binary(args);
        assert_eq!(said.status, 0, "{args:?}: {said:?}");
    };
    let shelf = || Shelf::from(home.collection().contents().expect("read"));
    let one = |name: &str| {
        let shelf = shelf();
        let found = shelf.connections.values().find(|row| row.name == name);
        found.expect(name).clone()
    };

    done(&["add", "ssh://ana@box.example:2222"]);
    let added = one("box.example");
    assert_eq!((added.scheme.as_str(), added.port), ("ssh", Some(2222)));
    assert_eq!(added.username.as_deref(), Some("ana"));
    assert_eq!(added.parent, None);
    done(&["add", "node.example", "--name", "node", "--in", "Prod"]);
    let node = one("node");
    assert_eq!(node.scheme, "bohio");
    assert_eq!(node.parent.as_deref(), Some("prod"));

    done(&["rename", "box.example", "box"]);
    done(&["move", "box", "--in", "front-1"]);
    assert_eq!(one("box").parent.as_deref(), Some("front"));
    done(&["move", &added.id]);
    assert_eq!(one("box").parent, None);
    done(&["move", "front-1", "--in", "prod"]);
    assert_eq!(shelf().hosts["front"].parent.as_deref(), Some("prod"));
    assert_eq!(home.binary(&["move", "Prod", "--in", "front-1"]).status, 2);
    assert_eq!(home.binary(&["move", "Prod", "--in", "Prod"]).status, 1);
    assert_eq!(home.binary(&["rename", "box", " "]).status, 2);

    done(&["rename", "node", "box"]);
    let several = home.binary(&["rename", "box", "other"]);
    assert_eq!(several.status, 2, "{several:?}");
    assert!(several.err.contains(&added.id), "{several:?}");
}

#[test]
fn remove_asks_and_takes_what_the_app_does() {
    let home = kept();
    let shelf = || Shelf::from(home.collection().contents().expect("read"));

    // With no terminal it needs `--yes`.
    let said = home.binary(&["remove", "Prod"]);
    assert_eq!(said.status, 2, "{said:?}");
    assert!(said.err.contains("--yes"), "{said:?}");

    let mut no = Person::answering(["no"]);
    let said = run(&home, &["remove", "Web"], Some(&mut no), typed(""));
    assert_eq!(said.status, 1, "{said:?}");
    assert!(
        no.heard.contains("moves out of it: front-1."),
        "{}",
        no.heard
    );
    let mut gave_up = Person::default();
    let said = run(&home, &["remove", "Web"], Some(&mut gave_up), typed(""));
    assert_eq!(said.status, 130, "{said:?}");
    assert!(shelf().folders.contains_key("web"));

    let mut yes = Person::answering(["yes"]);
    let said = run(&home, &["remove", "Web"], Some(&mut yes), typed(""));
    assert_eq!(said.status, 0, "{said:?}");
    assert_eq!(shelf().hosts["front"].parent.as_deref(), Some("prod"));

    let mut yes = Person::answering(["y"]);
    let said = run(&home, &["remove", "front-1"], Some(&mut yes), typed(""));
    assert_eq!(said.status, 0, "{said:?}");
    assert!(yes.heard.contains("removed too: shell."), "{}", yes.heard);
    assert!(!shelf().connections.contains_key("c-shell"));

    assert_eq!(home.binary(&["remove", "c-screen", "--yes"]).status, 0);
    assert!(shelf().connections.is_empty());
}
