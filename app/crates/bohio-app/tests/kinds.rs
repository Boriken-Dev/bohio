//! The committed documents are what this build describes: the app's Dart code is generated from them.

use std::path::Path;

use bohio_app::NodeOptions;
use bohio_app::kinds::KINDS;
use bohio_app::model::{
    Forms, Found, History, News, Open, Protocols, Reply, Served, Serving, Settings, Sound,
    TrustedMachines, VaultActing, VaultAction, VaultAnswer, VaultForm, VaultKeeping, VaultList,
    VaultLogin, VaultLogins, VaultOutcome, VaultProvider, VaultProviders, VaultRow, VaultSaving,
    VaultShut, VaultState, VaultUnlocking,
};
use bohio_app_collection::{Choices, Contents, Resolved, Shared, Typed};
use guatiao::library::kind::kind_document;
use guatiao::{Alloc, List, Map, Schema, TryAsMut, TryAsRef, Value};
use guatiao_serde::Presentation;
use guatiao_serde::text::json;

fn held(name: &str, value: &Value) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("describes")
        .join(name);
    let mut fresh = json::to_string_pretty(value, Presentation::new()).expect("written");
    fresh.push('\n');
    if std::env::var_os("GUATIAO_WRITE_HEADER").is_some() {
        std::fs::write(&path, &fresh).expect("the document is written");
    }
    let committed = std::fs::read_to_string(&path).expect("the document is committed");
    assert!(
        committed.replace("\r\n", "\n") == fresh,
        "{name} is not what this build describes. Write it again, and the app's code from it:\n  \
         GUATIAO_WRITE_HEADER=1 cargo test -p bohio-app --test kinds\n  \
         dart run tool/generate.dart (in app)"
    );
}

fn schema<T: Schema>() -> Value {
    T::schema_in(Alloc::rust()).expect("it describes itself")
}

/// What describes a type itself, without the words of the place it stands in.
fn shape(node: &Value) -> Option<Map> {
    let mut map = TryAsRef::<Map>::try_as_ref(node)?.clone();
    // A type described alone also says `properties`, empty where it has none.
    let bare = map.get("properties").and_then(TryAsRef::<Map>::try_as_ref);
    if bare.is_some_and(|held| held.iter().next().is_none()) {
        map.remove("properties");
    }
    for words in ["$schema", "title", "description"] {
        map.remove(words);
    }
    Some(map)
}

/// Puts a `$ref` where `node` holds, below itself, the schema of a type `named` already.
fn named_once(node: &mut Value, named: &[(&str, Map)]) {
    if let Some(list) = TryAsMut::<List>::try_as_mut(node) {
        for item in list.iter_mut() {
            replaced(item, named);
        }
    } else if let Some(map) = TryAsMut::<Map>::try_as_mut(node) {
        for (_, member) in map.iter_mut() {
            replaced(member, named);
        }
    }
}

fn replaced(node: &mut Value, named: &[(&str, Map)]) {
    // What it holds first: a named type says `$ref` where it holds another.
    named_once(node, named);
    let found = shape(node).and_then(|here| named.iter().find(|(_, known)| *known == here));
    let Some((name, _)) = found else {
        return;
    };
    let mut reference = Map::new();
    reference.set("$ref", format!("#/$defs/{name}").as_str());
    if let Some(words) = TryAsRef::<Map>::try_as_ref(node).and_then(|map| map.get("description")) {
        reference.set("description", words.clone());
    }
    *node = Value::from(reference);
}

/// The types of the vaults in one document, each under `$defs` once, so that the app has one class for each. The root is
/// the list, and a type stands after those it holds.
fn vaults() -> Value {
    let types = [
        ("VaultState", schema::<VaultState>()),
        ("VaultAction", schema::<VaultAction>()),
        ("VaultRow", schema::<VaultRow>()),
        ("VaultProvider", schema::<VaultProvider>()),
        ("VaultProviders", schema::<VaultProviders>()),
        ("VaultForm", schema::<VaultForm>()),
        ("VaultSaving", schema::<VaultSaving>()),
        ("VaultUnlocking", schema::<VaultUnlocking>()),
        ("VaultKeeping", schema::<VaultKeeping>()),
        ("VaultLogin", schema::<VaultLogin>()),
        ("VaultShut", schema::<VaultShut>()),
        ("VaultLogins", schema::<VaultLogins>()),
        ("VaultActing", schema::<VaultActing>()),
        ("VaultOutcome", schema::<VaultOutcome>()),
        ("VaultAnswer", schema::<VaultAnswer>()),
    ];
    let mut named: Vec<(&str, Map)> = Vec::new();
    let mut defs = Map::new();
    for (name, mut described) in types {
        named_once(&mut described, &named);
        named.push((name, shape(&described).expect("a schema is a map")));
        if let Some(map) = TryAsMut::<Map>::try_as_mut(&mut described) {
            map.remove("$schema");
        }
        defs.set(name, described);
    }
    let mut list = schema::<VaultList>();
    named_once(&mut list, &named);
    TryAsMut::<Map>::try_as_mut(&mut list)
        .expect("a schema is a map")
        .set("$defs", defs);
    list
}

#[test]
fn the_committed_documents_are_what_this_build_describes() {
    let kinds = json::from_str(&kind_document(KINDS), Alloc::rust(), Presentation::new())
        .expect("a description is JSON");
    held("bohio_app.kinds.json", &kinds);
    held("settings.schema.json", &schema::<Settings>());
    held("open.schema.json", &schema::<Open>());
    held("news.schema.json", &schema::<News>());
    held("contents.schema.json", &schema::<Contents>());
    held("resolved.schema.json", &schema::<Resolved>());
    held("forms.schema.json", &schema::<Forms>());
    held("protocols.schema.json", &schema::<Protocols>());
    held("history.schema.json", &schema::<History>());
    held("found.schema.json", &schema::<Found>());
    held("typed.schema.json", &schema::<Typed>());
    held("choices.schema.json", &schema::<Choices>());
    held("reply.schema.json", &schema::<Reply>());
    held("trusted.schema.json", &schema::<TrustedMachines>());
    held("shared.schema.json", &schema::<Shared>());
    held("serving.schema.json", &schema::<Serving>());
    held("served.schema.json", &schema::<Served>());
    held("sound.schema.json", &schema::<Sound>());
    held("node_options.schema.json", &schema::<NodeOptions>());
    held("vaults.schema.json", &vaults());
}
