//! One `[vault.NAME]` of `bohio-app.cfg` is changed in place, and the rest of what the person wrote stays.

use std::fs;
use std::path::Path;

use bohio_app_collection::{NotToml, Setup, VaultChangeError, VaultFiles, VaultTable};
use guatiao::Value;

const WRITTEN: &str = "\
# Mine.
collection = 'team.sqlite3' # beside this file

# The vault of home.
[vault.home]
provider = \"file\" # sealed
# Where it is.
path = 'home.sealed'
locks_after_secs = 60

# The vault of work.
[vault.work]
provider = \"file\"
path = 'work.sealed'
# The end.
";

fn table(provider: &str, settings: &[(&str, Value)]) -> VaultTable {
    let mut table = VaultTable::default();
    table.provider = provider.to_owned();
    for (key, value) in settings {
        table.settings.set(key, value.clone());
    }
    table
}

fn home(path: &str) -> VaultTable {
    table(
        "file",
        &[
            ("path", Value::from(path)),
            ("locks_after_secs", Value::from(60_i64)),
        ],
    )
}

/// The user's file alone, holding `text`.
fn written(folder: &Path, text: &str) -> VaultFiles {
    let own = folder.join("bohio-app.cfg");
    fs::write(&own, text).expect("written");
    VaultFiles { system: None, own }
}

fn change(
    files: &VaultFiles,
    was: Option<&str>,
    now: Option<(&str, &VaultTable)>,
) -> Result<(), VaultChangeError> {
    let revision = files.revision().expect("it reads");
    files.change(&revision, was, now, NotToml::Refuse)
}

fn text(files: &VaultFiles) -> String {
    fs::read_to_string(&files.own).expect("it is there")
}

#[test]
fn a_table_is_changed_and_everything_around_it_stays() {
    let folder = tempfile::tempdir().expect("a folder");
    let files = written(folder.path(), WRITTEN);
    change(&files, Some("home"), Some(("home", &home("moved.sealed")))).expect("changed");
    assert_eq!(
        text(&files),
        WRITTEN.replace("'home.sealed'", "\"moved.sealed\"")
    );

    // A setting that goes takes its line, a new one is written at the end of its table.
    let mut next = table("file", &[("path", Value::from("moved.sealed"))]);
    next.settings.set("create", Value::from(true));
    next.unlock_with = Some("secret:work/home#password".to_owned());
    change(&files, Some("home"), Some(("home", &next))).expect("changed");
    let after = text(&files);
    assert!(!after.contains("locks_after_secs"), "{after}");
    let stays = [
        "# Mine.\ncollection = 'team.sqlite3' # beside this file\n",
        "# The vault of home.\n[vault.home]\nprovider = \"file\" # sealed\n# Where it is.\npath",
        "unlock_with = \"secret:work/home#password\"\ncreate = true\n",
        "\n# The vault of work.\n[vault.work]\nprovider = \"file\"\npath = 'work.sealed'\n# The end.\n",
    ];
    for stays in stays {
        assert!(after.contains(stays), "{stays:?} in {after}");
    }
}

#[test]
fn a_table_is_added_renamed_and_removed() {
    let folder = tempfile::tempdir().expect("a folder");
    let files = written(folder.path(), WRITTEN);
    let attic = table("system", &[]);
    change(&files, None, Some(("attic", &attic))).expect("added");
    let added = text(&files);
    assert_eq!(
        added,
        WRITTEN.replace(
            "# The end.",
            "\n[vault.attic]\nprovider = \"system\"\n# The end."
        )
    );
    assert!(matches!(
        change(&files, None, Some(("work", &attic))),
        Err(VaultChangeError::Taken(_))
    ));
    assert!(matches!(
        change(&files, Some("home"), Some(("work", &attic))),
        Err(VaultChangeError::Taken(_))
    ));

    change(&files, Some("home"), Some(("den", &home("home.sealed")))).expect("renamed");
    let renamed = text(&files);
    assert_eq!(renamed, added.replace("[vault.home]", "[vault.den]"));

    change(&files, Some("den"), None).expect("removed");
    let removed = text(&files);
    let gone = "[vault.den]\nprovider = \"file\" # sealed\n# Where it is.\npath = 'home.sealed'\nlocks_after_secs = 60\n";
    assert!(!removed.contains("vault.den"), "{removed}");
    assert!(!removed.contains("# Where it is."), "{removed}");
    // The comment of its own goes with it.
    assert!(!removed.contains("# The vault of home."), "{removed}");
    assert!(
        removed.contains("# The vault of work.\n[vault.work]"),
        "{removed}"
    );
    assert!(renamed.contains(gone));
    assert!(matches!(
        change(&files, Some("den"), None),
        Err(VaultChangeError::NotThere(_))
    ));

    change(&files, Some("work"), None).expect("removed");
    change(&files, Some("attic"), None).expect("removed");
    let none = text(&files);
    assert!(!none.contains("[vault"), "{none}");
    for kept in ["# Mine.", "collection", "# beside this file", "# The end."] {
        assert!(none.contains(kept), "{kept} in {none}");
    }
    assert!(Setup::read(&files.own).expect("it reads").vault.is_empty());
}

#[test]
fn a_file_that_is_not_there_is_made_with_its_folder() {
    let folder = tempfile::tempdir().expect("a folder");
    let files = VaultFiles {
        system: None,
        own: folder.path().join("more/bohio-app.cfg"),
    };
    assert_eq!(files.revision().expect("nothing to read"), "");
    assert!(matches!(
        change(&files, Some("home"), None),
        Err(VaultChangeError::NotThere(_))
    ));
    assert!(!files.own.exists());
    change(&files, None, Some(("home", &home("home.sealed")))).expect("added");
    let read = Setup::read(&files.own).expect("it reads");
    assert_eq!(read.vault["home"].provider, "file");
    assert_eq!(read.vault["home"].settings.len(), 2);
    let beside = fs::read_dir(files.own.parent().expect("a folder")).expect("listed");
    let mut names: Vec<_> = beside
        .map(|each| each.expect("listed").file_name())
        .collect();
    names.sort();
    assert_eq!(names, [".bohio-app.cfg.lock", "bohio-app.cfg"]);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let held = fs::metadata(&files.own).expect("it is there");
        assert_eq!(held.permissions().mode() & 0o777, 0o600);
    }
}

#[test]
fn what_was_written_meanwhile_is_not_lost() {
    let folder = tempfile::tempdir().expect("a folder");
    let files = written(folder.path(), WRITTEN);
    let read = files.revision().expect("it reads");
    let by_hand = WRITTEN.replace("locks_after_secs = 60", "locks_after_secs = 90");
    fs::write(&files.own, &by_hand).expect("written");
    for (was, now) in [
        (Some("home"), Some(("home", &home("moved.sealed")))),
        (Some("work"), None),
        (None, Some(("attic", &table("system", &[])))),
    ] {
        assert!(matches!(
            files.change(&read, was, now, NotToml::WriteWhole),
            Err(VaultChangeError::Changed(_))
        ));
        assert_eq!(text(&files), by_hand);
    }
    // Made meanwhile, where there was none.
    let fresh = VaultFiles {
        system: None,
        own: folder.path().join("fresh.cfg"),
    };
    fs::write(&fresh.own, "collection = 'x'\n").expect("written");
    let added = fresh.change("", None, Some(("home", &home("a"))), NotToml::Refuse);
    assert!(matches!(added, Err(VaultChangeError::Changed(_))));
}

#[test]
fn a_file_that_does_not_read_is_refused_with_its_path_and_shows_none_of_it() {
    let folder = tempfile::tempdir().expect("a folder");
    let added = table("system", &[]);
    for (name, content) in [
        ("broken.cfg", "[vault.home]\npassword = \"hunter2\n"),
        (
            "twice.cfg",
            "[vault.a]\nprovider = 'hunter2'\nprovider = 'hunter2'\n",
        ),
        ("odd.cfg", "vault = 'hunter2'\n"),
        ("broken.json", "{\"vault\": {\"a\": \"hunter2\""),
    ] {
        let files = VaultFiles {
            system: None,
            own: folder.path().join(name),
        };
        fs::write(&files.own, content).expect("written");
        for otherwise in [NotToml::Refuse, NotToml::WriteWhole] {
            let revision = files.revision().expect("it reads");
            let why = files
                .change(&revision, None, Some(("attic", &added)), otherwise)
                .expect_err(name)
                .to_string();
            assert!(why.contains(name), "{why}");
            assert!(!why.contains("hunter2"), "{why}");
            assert_eq!(text(&files), content);
        }
    }
}

#[test]
fn a_file_that_is_not_toml_is_refused_and_written_whole_only_when_asked() {
    let folder = tempfile::tempdir().expect("a folder");
    let added = table("system", &[]);
    let json = "{\"collection\": \"x\", \"vault\": {\"home\": {\"provider\": \"file\", \"path\": \"a\"}}}\n";
    let marked = format!("#!json\n{json}");
    let yaml = "#!yaml\n# Mine.\ncollection: x\nvault:\n  home:\n    provider: file\n    path: a\n";
    for (name, content, first) in [
        ("bohio-app.json", json, "{"),
        ("json.cfg", marked.as_str(), "#!json\n"),
        ("yaml.cfg", yaml, "#!yaml\n"),
    ] {
        let files = VaultFiles {
            system: None,
            own: folder.path().join(name),
        };
        fs::write(&files.own, content).expect("written");
        assert!(!files.is_toml().expect("it reads"), "{name}");
        let why = change(&files, None, Some(("attic", &added))).expect_err(name);
        assert!(matches!(why, VaultChangeError::NotToml(_)), "{why}");
        assert!(why.to_string().contains(name), "{why}");
        assert_eq!(text(&files), content);

        let whole = |was: Option<&str>, now: Option<(&str, &VaultTable)>| {
            let revision = files.revision().expect("it reads");
            files.change(&revision, was, now, NotToml::WriteWhole)
        };
        whole(None, Some(("attic", &added))).expect("added");
        assert!(text(&files).starts_with(first), "{}", text(&files));
        whole(
            Some("home"),
            Some(("den", &table("file", &[("path", Value::from("b"))]))),
        )
        .expect("changed");
        whole(Some("attic"), None).expect("removed");
        let read = Setup::read(&files.own).expect("it reads");
        assert_eq!(read.vault.keys().collect::<Vec<_>>(), ["den"], "{name}");
        assert_eq!(
            read.collection,
            Setup::read(&files.own).expect("it reads").collection
        );
        assert!(read.collection.is_some(), "what else is in it stays");
    }
}

#[test]
fn what_a_file_of_comments_holds_stays_above_the_first_table() {
    let folder = tempfile::tempdir().expect("a folder");
    let files = written(folder.path(), "# Mine.\n# Nothing yet.\n");
    assert!(files.is_toml().expect("it reads"));
    change(&files, None, Some(("attic", &table("system", &[])))).expect("added");
    assert_eq!(
        text(&files),
        "# Mine.\n# Nothing yet.\n\n[vault.attic]\nprovider = \"system\"\n"
    );
}

#[test]
fn a_table_of_the_systems_file_is_not_changed() {
    let folder = tempfile::tempdir().expect("a folder");
    let system = folder.path().join("system.cfg");
    let theirs = "[vault.shared]\nprovider = \"system\"\n[vault.both]\nprovider = \"system\"\n";
    fs::write(&system, theirs).expect("written");
    let mut files = written(
        folder.path(),
        "[vault.both]\nprovider = 'file'\npath = 'a'\n",
    );
    files.system = Some(system.clone());
    let attic = table("system", &[]);
    for now in [None, Some(("shared", &attic)), Some(("mine", &attic))] {
        let why = change(&files, Some("shared"), now).expect_err("theirs");
        assert!(matches!(why, VaultChangeError::Systems { .. }), "{why}");
        assert!(why.to_string().contains("system.cfg"), "{why}");
    }
    assert!(matches!(
        change(&files, None, Some(("shared", &attic))),
        Err(VaultChangeError::Taken(_))
    ));
    // The user's table over one of the system's is the user's to take away.
    change(&files, Some("both"), None).expect("removed");
    assert_eq!(fs::read_to_string(&system).expect("there"), theirs);
}

#[test]
fn what_does_not_read_as_asked_is_put_back() {
    let folder = tempfile::tempdir().expect("a folder");
    let files = written(folder.path(), WRITTEN);
    // A setting of this name reads as the table's own key, not as a setting.
    let odd = table("file", &[("unlock_with", Value::from("secret:work/a#b"))]);
    let why = change(&files, Some("home"), Some(("home", &odd))).expect_err("refused");
    assert!(why.to_string().contains("as it was"), "{why}");
    assert_eq!(text(&files), WRITTEN);
}

#[test]
fn a_file_keeps_its_line_ends_and_its_mark() {
    let folder = tempfile::tempdir().expect("a folder");
    let theirs = format!("\u{feff}{}", WRITTEN.replace('\n', "\r\n"));
    let files = written(folder.path(), &theirs);
    change(&files, Some("home"), Some(("home", &home("moved.sealed")))).expect("changed");
    assert_eq!(
        text(&files),
        theirs.replace("'home.sealed'", "\"moved.sealed\"")
    );
}
