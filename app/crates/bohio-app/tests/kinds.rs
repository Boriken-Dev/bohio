//! The committed documents are what this build describes: the app's Dart code is generated from them.

use std::path::Path;

use bohio_app::NodeOptions;
use bohio_app::kinds::KINDS;
use bohio_app::model::{
    Forms, Found, History, Imported, News, Open, Protocols, Reply, Served, Serving, Settings,
    TrustedMachines, VaultActing, VaultAnswer, VaultForm, VaultList, VaultProviders, VaultRow,
    VaultSaving, VaultUnlocking,
};
use bohio_app_collection::{Choices, Contents, Resolved, Shared, Typed};
use guatiao::library::kind::kind_document;
use guatiao::{Alloc, Schema, Value};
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
    held("imported.schema.json", &schema::<Imported>());
    held("found.schema.json", &schema::<Found>());
    held("typed.schema.json", &schema::<Typed>());
    held("choices.schema.json", &schema::<Choices>());
    held("reply.schema.json", &schema::<Reply>());
    held("trusted.schema.json", &schema::<TrustedMachines>());
    held("shared.schema.json", &schema::<Shared>());
    held("serving.schema.json", &schema::<Serving>());
    held("served.schema.json", &schema::<Served>());
    held("node_options.schema.json", &schema::<NodeOptions>());
    held("vault_providers.schema.json", &schema::<VaultProviders>());
    held("vault_list.schema.json", &schema::<VaultList>());
    held("vault_row.schema.json", &schema::<VaultRow>());
    held("vault_form.schema.json", &schema::<VaultForm>());
    held("vault_saving.schema.json", &schema::<VaultSaving>());
    held("vault_unlocking.schema.json", &schema::<VaultUnlocking>());
    held("vault_acting.schema.json", &schema::<VaultActing>());
    held("vault_answer.schema.json", &schema::<VaultAnswer>());
}
