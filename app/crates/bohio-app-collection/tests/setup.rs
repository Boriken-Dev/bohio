//! `bohio-app.cfg` says where the collection and the vaults are.

use std::fs;

use bohio_app_collection::{Collection, Setup};

#[test]
fn it_names_a_file_beside_it_or_another_location() {
    let folder = tempfile::tempdir().expect("a folder");
    let file = folder.path().join("bohio-app.cfg");
    let usual = folder.path().join("usual.sqlite3");
    let place = |text: &str| {
        fs::write(&file, text).expect("written");
        let setup = Setup::read(&file).expect("it reads");
        setup.collection(&usual).expect("a location")
    };
    assert_eq!(place("").file_path(), Some(usual.as_path()));
    let shared = folder.path().join("team/shared.sqlite3");
    let named = place("collection = 'team/shared.sqlite3'");
    assert_eq!(named.file_path(), Some(shared.as_path()));
    assert_eq!(
        place("#!json\n{\"collection\": \"team/shared.sqlite3\"}"),
        named
    );
    let whole = format!("collection = '{}'", shared.display());
    assert_eq!(place(&whole).file_path(), Some(shared.as_path()));
    let server = place("collection = 'postgres://db.lan/app'");
    assert_eq!(server.as_str(), "postgres://db.lan/app");

    Collection::open(named).expect("its folder is made");
    assert!(shared.is_file());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&shared).expect("it is there").permissions();
        assert_eq!(mode.mode() & 0o777, 0o600);
    }
}

#[test]
fn what_it_does_not_know_is_told_with_the_file() {
    let folder = tempfile::tempdir().expect("a folder");
    let file = folder.path().join("bohio-app.cfg");
    for wrong in ["colection = 'x'", "collection = 7", "= x"] {
        fs::write(&file, wrong).expect("written");
        let words = Setup::read(&file).expect_err(wrong).to_string();
        assert!(words.contains("bohio-app.cfg"), "{words}");
    }
}

#[test]
fn it_names_vaults_with_what_their_providers_take_and_prints_none_of_it() {
    let folder = tempfile::tempdir().expect("a folder");
    let file = folder.path().join("bohio-app.cfg");
    let text = "vault_libraries = ['more']\n\
                [vault.home]\nprovider = 'file'\npath = 'home.sealed'\nunlock_with = 'secret:own/home#password'\n\
                [vault.own]\nprovider = 'system'\n";
    fs::write(&file, text).expect("written");
    let setup = Setup::read(&file).expect("it reads");
    assert_eq!(setup.vault_libraries, [folder.path().join("more")]);
    assert_eq!(setup.vault.keys().collect::<Vec<_>>(), ["home", "own"]);
    let home = &setup.vault["home"];
    assert_eq!(home.provider, "file");
    assert_eq!(
        home.unlock_with.as_deref(),
        Some("secret:own/home#password")
    );
    assert_eq!(home.settings.len(), 1);
    assert!(home.settings.get("path").is_some());
    assert!(!format!("{setup:?}").contains("home.sealed"));

    fs::write(&file, "[vault.home]\npath = 'home.sealed'\n").expect("written");
    assert!(Setup::read(&file).is_err(), "a vault without a provider");
}
