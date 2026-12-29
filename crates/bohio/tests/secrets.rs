//! Secret references: a setting a provider marks sensitive holds where the secret is kept, never the secret.

#![forbid(unsafe_code)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use bohio::access::{Capability, Sources};
use bohio::config::{AccessConfig, SourceTables};
use bohio::secret::{Secret, SecretError, SecretResolver};
use bohio::{Grant, Permission};
use bohio_api::guatiao::library::ProviderError;
use bohio_api::guatiao::{FromValue, Provider, Schema, ToValue};
use bohio_api::model::{PowerState, SourceInfo};
use bohio_api::{PowerSource, vocab};
use bohio_proto::ErrorCode;

/// What the test provider was given for its password.
static GIVEN: Mutex<Vec<String>> = Mutex::new(Vec::new());

#[derive(ToValue, FromValue, Schema, Debug, Clone)]
#[map(crate = ::bohio_api::guatiao)]
struct VaultConfig {
    host: String,
    #[schema(sensitive)]
    password: String,
}

#[derive(Default, Provider)]
#[provider(
    PowerSource,
    id = "vault_power",
    name = "vault power",
    crate = ::bohio_api::guatiao,
    config = VaultConfig
)]
struct Vault;

impl TryFrom<VaultConfig> for Vault {
    type Error = ProviderError;

    fn try_from(config: VaultConfig) -> Result<Self, Self::Error> {
        GIVEN.lock().unwrap().push(config.password);
        Ok(Self)
    }
}

impl PowerSource for Vault {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        Ok(SourceInfo::new("vault_power", &[vocab::power::STATUS], &[]))
    }

    fn state(&self) -> Result<PowerState, ProviderError> {
        Ok(PowerState {
            state: "on".to_owned(),
            done: true,
        })
    }

    fn act(&self, _action: &str) -> Result<PowerState, ProviderError> {
        Err(ProviderError::unsupported("no actions"))
    }
}

bohio_api::guatiao::local_providers!(id = "secrets-test", version = "0", providers = [Vault]);

struct Reads(Mutex<Vec<String>>);

impl SecretResolver for Reads {
    fn resolve(&self, reference: &str, max_bytes: usize) -> Result<Secret, SecretError> {
        self.0.lock().unwrap().push(reference.to_owned());
        match reference {
            "credential:bmc" => Ok(Secret::new("s3cr3t-from-the-store")),
            "file:/too/big" => Err(SecretError::new(format!(
                "the secret file is larger than [secrets] max_bytes ({max_bytes})"
            ))),
            _ => Err(SecretError::new("no such secret")),
        }
    }
}

fn tables(password: &str) -> SourceTables {
    #[derive(serde::Deserialize)]
    struct Whole {
        source: SourceTables,
    }
    toml::from_str::<Whole>(&format!(
        "[source.bmc]\nprovider = \"vault_power\"\nhost = \"bmc.invalid\"\npassword = \"{password}\"\n"
    ))
    .expect("source tables")
    .source
}

fn sources() -> Sources {
    let sources = Sources::unconfigured();
    sources
        .register_library("secrets-test", library)
        .expect("the test provider registers");
    sources
}

fn access() -> AccessConfig {
    AccessConfig {
        power: vec!["bmc".to_owned()],
        ..AccessConfig::default()
    }
}

#[test]
fn a_literal_for_a_sensitive_setting_is_refused_by_key_and_never_quoted() {
    let literal = "hunter2-the-actual-password";
    let sources = sources();
    sources
        .set_secrets(Arc::new(Reads(Mutex::default())), 64)
        .unwrap();
    let (key, message) = sources
        .reconfigure(&tables(literal), &access())
        .expect_err("a literal is refused");
    assert_eq!(key, "source.bmc.password");
    assert!(!message.contains(literal), "{message}");
    assert!(!format!("{key} {message}").contains(literal));
    assert!(
        GIVEN.lock().unwrap().iter().all(|given| given != literal),
        "the provider was never built with it"
    );
}

#[test]
fn allow_literal_lets_a_sensitive_setting_hold_the_secret_itself() {
    let literal = "literal-allowed-password";
    let sources = sources();
    sources.set_allow_literal(true);
    sources
        .set_secrets(Arc::new(Reads(Mutex::default())), 64)
        .unwrap();
    sources
        .reconfigure(&tables(literal), &access())
        .expect("a literal is allowed once the operator says so");
    assert!(
        GIVEN.lock().unwrap().iter().any(|given| given == literal),
        "the provider received the literal"
    );
    assert!(sources.power(None).is_ok());
}

#[test]
fn a_reference_is_read_when_the_source_is_built_and_the_provider_gets_the_value() {
    let reads = Arc::new(Reads(Mutex::default()));
    let sources = sources();
    sources.set_secrets(reads.clone(), 64).unwrap();
    sources
        .reconfigure(&tables("credential:bmc"), &access())
        .expect("the reference resolves");
    assert_eq!(reads.0.lock().unwrap().as_slice(), ["credential:bmc"]);
    assert!(
        GIVEN
            .lock()
            .unwrap()
            .iter()
            .any(|given| given == "s3cr3t-from-the-store"),
        "the provider received the value, not the reference"
    );
    assert!(sources.power(None).is_ok());
}

#[test]
fn a_refused_reference_names_its_key_and_the_log_and_error_hold_no_secret() {
    let sources = sources();
    sources
        .set_secrets(Arc::new(Reads(Mutex::default())), 64)
        .unwrap();
    let (key, message) = sources
        .reconfigure(&tables("file:/too/big"), &access())
        .expect_err("refused");
    assert_eq!(key, "source.bmc.password");
    assert!(message.contains("max_bytes"), "{message}");
    let secret = Secret::new("s3cr3t-from-the-store");
    assert!(!format!("{secret:?} {secret}").contains("s3cr3t"));
}

#[test]
fn a_node_without_a_resolver_leaves_such_a_source_out_until_it_has_one() {
    let sources = sources();
    sources.defer_secrets();
    sources
        .reconfigure(&tables("credential:bmc"), &AccessConfig::default())
        .expect("the source waits");
    assert!(sources.power(Some("bmc")).is_err(), "not built yet");
    sources
        .set_secrets(Arc::new(Reads(Mutex::default())), 64)
        .expect("built once a resolver arrives");
    assert!(sources.power(Some("bmc")).is_ok());
}

#[test]
fn a_waiting_source_keeps_its_place_in_the_access_lists() {
    // A literal is built at once; the reference waits, though it is the default.
    let mut both = tables("credential:bmc");
    let mut spare = tables("a-literal");
    both.insert(
        "spare".to_owned(),
        spare.remove("bmc").expect("the second table"),
    );
    let listed = AccessConfig {
        power: vec!["bmc".to_owned(), "spare".to_owned()],
        ..AccessConfig::default()
    };
    let sources = sources();
    sources.set_allow_literal(true);
    sources.defer_secrets();
    sources
        .reconfigure(&both, &listed)
        .expect("`[access]` may name a source that waits");
    assert_eq!(sources.names(Capability::Power), ["bmc", "spare"]);
    assert!(
        sources.power(None).is_err(),
        "no other source is the default"
    );
    assert!(sources.power(Some("spare")).is_ok());
    sources
        .set_secrets(Arc::new(Reads(Mutex::default())), 64)
        .expect("built once a resolver arrives");
    assert!(sources.power(None).is_ok());
}

#[test]
fn a_waiting_source_is_refused_for_what_its_provider_does_not_serve() {
    let listed = AccessConfig {
        terminal: Some(vec!["bmc".to_owned()]),
        ..AccessConfig::default()
    };
    let sources = sources();
    sources.defer_secrets();
    let (key, _) = sources
        .reconfigure(&tables("credential:bmc"), &listed)
        .expect_err("the provider has no terminal");
    assert_eq!(key, "access.terminal");
}

/// A store with one secret, which a person replaces or withdraws, and how often it was asked.
struct Store(Mutex<(Option<&'static str>, usize)>);

impl Store {
    fn with(secret: &'static str) -> Arc<Self> {
        Arc::new(Self(Mutex::new((Some(secret), 0))))
    }

    fn put(&self, secret: Option<&'static str>) {
        self.0.lock().unwrap().0 = secret;
    }

    fn asked(&self) -> usize {
        self.0.lock().unwrap().1
    }
}

impl SecretResolver for Store {
    fn resolve(&self, _reference: &str, _max_bytes: usize) -> Result<Secret, SecretError> {
        let mut held = self.0.lock().unwrap();
        held.1 += 1;
        held.0
            .map(Secret::new)
            .ok_or_else(|| SecretError::new("the entry in /var/store is gone"))
    }
}

fn kept_in(store: &Arc<Store>) -> Sources {
    let sources = sources();
    sources.set_secrets(store.clone(), 64).unwrap();
    sources
        .reconfigure(&tables("credential:bmc"), &access())
        .unwrap();
    sources
}

fn given(secret: &str) -> usize {
    let given = GIVEN.lock().unwrap();
    given.iter().filter(|each| *each == secret).count()
}

#[test]
fn a_replaced_secret_serves_the_next_opening_and_what_runs_goes_on() {
    let store = Store::with("replaced-1");
    let sources = kept_in(&store);
    let running = sources.power(None).unwrap();
    let again = sources.power(None).unwrap();
    assert!(Arc::ptr_eq(&running.arc(), &again.arc()));
    assert_eq!(given("replaced-1"), 1);

    store.put(Some("replaced-2"));
    let newer = sources.power(None).unwrap();
    assert!(!Arc::ptr_eq(&running.arc(), &newer.arc()));
    assert_eq!(given("replaced-2"), 1);
    assert!(running.is_current() && newer.is_current());

    // Another table ends what runs on either.
    let mut other = tables("credential:bmc");
    other.get_mut("bmc").unwrap().settings.insert(
        "host".to_owned(),
        toml::Value::String("other.invalid".to_owned()),
    );
    sources.reconfigure(&other, &access()).unwrap();
    assert!(!running.is_current() && !newer.is_current());
}

#[test]
fn a_withdrawn_secret_refuses_the_next_opening_until_it_is_back() {
    let store = Store::with("withdrawn");
    let sources = kept_in(&store);
    let running = sources.power(None).unwrap();
    store.put(None);
    for _ in 0..2 {
        let refused = sources.power(Some("bmc")).unwrap_err();
        assert_eq!(refused.code, ErrorCode::Unavailable);
        assert!(
            refused.message.contains("source.bmc.password"),
            "{}",
            refused.message
        );
        // Where the owner keeps it is not for a peer.
        assert!(!refused.message.contains("/var/store"));
    }
    assert!(running.is_current());
    store.put(Some("withdrawn"));
    assert!(sources.power(None).is_ok());
}

#[test]
fn a_secret_that_may_be_kept_is_not_read_again_meanwhile() {
    let store = Store::with("kept");
    let sources = kept_in(&store);
    sources.set_secret_keep(Duration::from_secs(3600));
    store.put(None);
    assert!(sources.power(None).is_ok());
    assert_eq!(store.asked(), 1);
    sources.set_secret_keep(Duration::ZERO);
    assert!(sources.power(None).is_err());
}

#[test]
fn a_peer_that_does_not_reach_a_source_has_no_secret_read() {
    let store = Store::with("not-for-this-peer");
    let sources = sources();
    sources.set_allow_literal(true);
    sources.set_secrets(store.clone(), 64).unwrap();
    let mut both = tables("credential:bmc");
    both.insert(
        "open".to_owned(),
        tables("a-literal-of-its-own").remove("bmc").unwrap(),
    );
    let listed = AccessConfig {
        power: vec!["open".to_owned(), "bmc".to_owned()],
        ..AccessConfig::default()
    };
    sources.reconfigure(&both, &listed).unwrap();
    let asked = store.asked();
    let grant = Grant::allowing([Permission::Power]);
    let refused = sources.power_for(&grant, Some("bmc")).unwrap_err();
    assert_eq!(refused.code, ErrorCode::Denied);
    assert_eq!(store.asked(), asked);
    assert!(sources.power_for(&grant, None).is_ok());
}
