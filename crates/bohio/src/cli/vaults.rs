//! The vaults a `secret:NAME/ITEM#FIELD` reference is read from: the `[secrets.vault.<name>]` tables of `bohio.cfg`.
//!
//! Nobody is asked: the library is given no way to, and every call says that nobody is at the screen. A vault opens by what its
//! table says opens it (`unlock_with`, a key of its own), else the reference is refused at once. The node reads no other
//! program's configuration, and a provider that is not built in comes from the libraries of `[providers] paths`.

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};

use guacara::guacara_api::question::{MAX_TEXT, plain};
use guacara::guacara_api::{Caller, Outcome, Reference, SecretProvider};
use guacara::{Error, Guacara, InstanceSettings, Library, Settings, field_of};
use guatiao::library::Registry;

use super::secret::CommandSecrets;
use crate::access::{LibraryState, from_table, load_vault_providers};
use crate::config::{ProvidersConfig, SecretsConfig, VaultTable};
use crate::secret::{Secret, SecretError, SecretResolver, split};

/// Reads `secret:` references.
pub(super) struct Vaults {
    tables: BTreeMap<String, VaultTable>,
    providers: ProvidersConfig,
    /// Reads the `file:` and `credential:` references of a vault's own settings.
    files: CommandSecrets,
    /// `[secrets] allow_literal`, for a vault's own settings.
    allow_literal: bool,
    /// `[secrets] max_bytes`, for a vault's own settings.
    max_bytes: usize,
    linked: Vec<(&'static str, Library)>,
    /// The library once a reference was read. It is kept so that the sources of one vault sign in once.
    built: Mutex<Option<Built>>,
}

#[derive(Clone)]
struct Built {
    guacara: Guacara,
    /// Each provider library that could not be loaded, and why.
    failed: Vec<String>,
}

impl core::fmt::Debug for Vaults {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Vaults")
            .field("names", &self.tables.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

impl Vaults {
    /// The vaults of `[secrets.vault]`, read with the providers built in and those of `[providers] paths`. `files` reads the
    /// references their own settings hold.
    pub(super) fn new(
        secrets: &SecretsConfig,
        providers: &ProvidersConfig,
        files: CommandSecrets,
    ) -> Self {
        Self {
            tables: secrets.vault.clone(),
            providers: providers.clone(),
            files,
            allow_literal: secrets.allow_literal,
            max_bytes: secrets.max_bytes,
            linked: guacara_providers::all(),
            built: Mutex::new(None),
        }
    }

    /// The secret `reference` names, of at most `max_bytes` bytes.
    pub(super) fn read(&self, reference: &str, max_bytes: usize) -> Result<Secret, SecretError> {
        // What does not parse may be a password somebody wrote there, so it is not quoted.
        let reference: Reference = reference
            .parse()
            .map_err(|error| SecretError::new(format!("the reference is refused: {error}")))?;
        let refused = |why: String| SecretError::new(format!("{reference} was not read: {why}"));
        if !self.tables.contains_key(reference.instance()) {
            let name = plain(reference.instance(), MAX_TEXT);
            return Err(refused(format!(
                "there is no `[secrets.vault.{name}]` in the lowest configuration file"
            )));
        }
        let Built { guacara, failed } = self.library().map_err(refused)?;
        let mut caller = Caller::new("bohio");
        caller.purpose = Some("the settings of a source".to_owned());
        let explain = |error: Error| {
            let why = plain(&error.to_string(), MAX_TEXT);
            match error {
                Error::UnknownProvider { .. } if !failed.is_empty() => {
                    format!("{why}; {}", plain(&failed.join("; "), MAX_TEXT))
                }
                _ => why,
            }
        };
        let read = guacara
            .resolve(&reference, &caller)
            .map_err(|error| refused(explain(error)))?;
        if !read.outcome.is_done() {
            let said = match &read.outcome {
                Outcome::Missing => "there is no such item",
                Outcome::Locked => {
                    "the vault is locked and a node asks nobody: its table must say what opens it (`unlock_with`, or a key among its provider's settings)"
                }
                Outcome::Unavailable => "the vault is not available",
                Outcome::Unreachable => "the vault cannot be reached",
                Outcome::Refused => "the vault refused it",
                _ => "the vault needs a person",
            };
            return Err(refused(match &read.why {
                Some(why) => format!("{said} ({})", plain(why, MAX_TEXT)),
                None => said.to_owned(),
            }));
        }
        let field = field_of(&read, &reference).map_err(|error| refused(explain(error)))?;
        let value = field.value.expose();
        if value.len() > max_bytes {
            return Err(refused("it is larger than [secrets] max_bytes".to_owned()));
        }
        Ok(Secret::new(value.as_str()))
    }

    /// The library over the tables, built once. No vault is opened by it.
    fn library(&self) -> Result<Built, String> {
        let mut built = self.built.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(built) = built.as_ref() {
            return Ok(built.clone());
        }
        let mut settings = Settings::default();
        for (name, table) in &self.tables {
            let mut instance = InstanceSettings::default();
            instance.provider.clone_from(&table.provider);
            instance.settings = from_table(&table.settings);
            if let Some(text) = &table.unlock_with {
                instance.unlock_with = Some(text.parse().map_err(|error| {
                    format!("secrets.vault.{name}.unlock_with is refused: {error}")
                })?);
            }
            settings.instances.insert(name.clone(), instance);
        }
        // `[secrets] keep` says how long a value is used: one kept here as well would be an old one after that.
        settings.cache.enabled = false;
        settings.cache.file = None;
        let mut registry = Registry::new("bohio", env!("CARGO_PKG_VERSION"));
        for (name, library) in &self.linked {
            registry
                .register_local(name, library)
                .map_err(|error| format!("the provider {name}: {error}"))?;
        }
        let missing = |table: &VaultTable| {
            registry
                .offer::<dyn SecretProvider>(&table.provider)
                .is_none()
        };
        let mut failed = Vec::new();
        if self.tables.values().any(missing) {
            failed = load_vault_providers(&mut registry, &self.providers)
                .libraries
                .into_iter()
                .filter(|library| library.state == LibraryState::Failed)
                .map(|library| format!("{}: {}", library.path.display(), library.detail))
                .collect();
        }
        let (files, max_bytes, literal) = (self.files.clone(), self.max_bytes, self.allow_literal);
        let guacara = Guacara::builder()
            .registry(registry)
            .settings(settings)
            .reads_settings(move |text| {
                // Never quote what was written: it may be the secret itself.
                match split(text) {
                    Some(_) => files
                        .resolve(text, max_bytes)
                        .map(|secret| secret.expose().to_owned().into())
                        .map_err(|error| error.to_string()),
                    None if literal => Ok(text.to_owned().into()),
                    None => Err(
                        "is a secret and must name where it is kept (`file:PATH`, `credential:NAME` or `secret:NAME/ITEM#FIELD`), never hold it (`[secrets] allow_literal = true` allows a literal)"
                            .to_owned(),
                    ),
                }
            })
            .build()
            .map_err(|error| plain(&error.to_string(), MAX_TEXT))?;
        Ok(built.insert(Built { guacara, failed }).clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    use guacara::guacara_api::error::unsupported;
    use guacara::guacara_api::{
        Acting, Answer, Field, Host, Lock, ProviderInfo, Read, Reading, SecretProvider, Stating,
        Unlocking, Writing,
    };
    use guatiao::library::ProviderError;
    use guatiao::{FromValue, Map, Provider, Schema, Secret as Hidden, ToValue, Value};

    const PASSWORD: &str = "marker-master-password";
    const SECRET: &str = "marker-bmc-password";

    /// What a [`Chest`] was asked, by its tag: the call, and whether somebody was said to be at the screen.
    static ASKED: Mutex<Vec<(String, &str, bool)>> = Mutex::new(Vec::new());

    #[derive(ToValue, FromValue, Schema, Debug, Clone, Default)]
    #[map(default)]
    struct ChestSettings {
        tag: String,
        locked: bool,
        /// Held as every field instead of [`PASSWORD`], when there is one.
        #[schema(sensitive)]
        key: Option<Hidden<String>>,
    }

    /// Holds [`PASSWORD`] as every field of every item, or is locked and stays so.
    #[derive(Provider)]
    #[provider(SecretProvider, config = ChestSettings, id = "chest", name = "Chest")]
    struct Chest(ChestSettings);

    impl TryFrom<ChestSettings> for Chest {
        type Error = ProviderError;
        fn try_from(settings: ChestSettings) -> Result<Self, ProviderError> {
            Ok(Self(settings))
        }
    }

    impl Chest {
        fn asked(&self, call: &'static str, caller: &Caller) {
            let mut asked = ASKED.lock().expect("the list");
            asked.push((self.0.tag.clone(), call, caller.attended));
        }
    }

    impl SecretProvider for Chest {
        fn describe(&self) -> Result<ProviderInfo, ProviderError> {
            Ok(ProviderInfo::new("Chest"))
        }

        fn state(&self, request: Stating, _host: &dyn Host) -> Result<Lock, ProviderError> {
            self.asked("state", &request.caller);
            Ok(if self.0.locked {
                Lock::locked("it is shut", true)
            } else {
                Lock::unlocked()
            })
        }

        fn unlock(&self, request: Unlocking, _host: &dyn Host) -> Result<Value, ProviderError> {
            self.asked("unlock", &request.caller);
            Err(unsupported("it stays shut"))
        }

        fn read(&self, request: Reading, _host: &dyn Host) -> Result<Value, ProviderError> {
            self.asked("read", &request.caller);
            if self.0.locked {
                return Read::not(Outcome::Locked, "it is shut").to_answer();
            }
            let field = request.fields.first().map_or("password", String::as_str);
            let held = self.0.key.as_ref().map_or(PASSWORD, |key| key.expose());
            Read::of(vec![Field::new(field, held)]).to_answer()
        }
    }

    guatiao::local_providers!(id = "bohio-test-chest", version = "0", providers = [Chest]);

    /// A directory no other account may write.
    fn directory() -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("a directory");
        #[cfg(windows)]
        crate::private_dir::narrow(dir.path());
        dir
    }

    /// A file of the node's own account that no other may read.
    fn write(dir: &Path, name: &str, text: &str) -> PathBuf {
        let file = dir.join(name);
        std::fs::write(&file, text).expect("written");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).expect("mode");
        }
        file
    }

    /// The vaults of the configuration `text`, with the test's provider among those built in.
    fn vaults(text: &str) -> Vaults {
        let config = crate::config::Layers::parse(text, "bohio.cfg")
            .expect("a configuration")
            .config;
        let files = CommandSecrets::new(None);
        let mut vaults = Vaults::new(&config.secrets, &config.providers, files);
        vaults.linked.push(("chest", library));
        vaults
    }

    fn refusal(vaults: &Vaults, reference: &str) -> String {
        let error = vaults.read(reference, 64).expect_err(reference).to_string();
        assert!(!error.contains("marker"), "{error}");
        error
    }

    /// Everything logged at any level while `run` runs.
    fn logged(run: impl FnOnce()) -> String {
        #[derive(Clone, Default)]
        struct Capture(std::sync::Arc<Mutex<Vec<u8>>>);
        impl std::io::Write for Capture {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0.lock().expect("log").extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let capture = Capture::default();
        let writer = capture.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_writer(move || writer.clone())
            .with_ansi(false)
            .finish();
        tracing::subscriber::with_default(subscriber, run);
        String::from_utf8(capture.0.lock().expect("log").clone()).expect("text")
    }

    const OPENED: &str = "[secrets.vault.keys]\nprovider = \"chest\"\ntag = \"opens\"\n\
        [secrets.vault.lab]\nprovider = \"file\"\nunlock_with = \"secret:keys/lab#password\"\n\
        path = 'LAB'\ncreate = true\n";

    /// Makes the sealed file of the instance `lab`, with one item in it.
    fn fill(vaults: &Vaults) {
        let guacara = vaults.library().expect("the library").guacara;
        let caller = Caller::new("test");
        let mut password = Map::new();
        password.set("password", Value::from(PASSWORD));
        let mut set_up = Acting::default();
        set_up.action = "set_up".to_owned();
        set_up.input = Some(password.into());
        let made = guacara.act("lab", set_up, &caller).expect("answers");
        assert!(made.outcome.is_done(), "{:?}", made.why);
        let mut item = Writing::default();
        item.item = Some("bmc".to_owned());
        item.fields = vec![Field::new("password", SECRET)];
        let written = guacara.write("lab", item).expect("answers");
        assert!(written.outcome.is_done(), "{:?}", written.why);
    }

    #[test]
    fn a_vault_another_secret_opens_is_read_and_nothing_names_a_value() {
        let dir = directory();
        let sealed = dir.path().join("lab.sealed");
        let text = OPENED.replace("LAB", &sealed.display().to_string());
        fill(&vaults(&text));

        let said = logged(|| {
            // Built anew, so the vault is locked until its own configuration opens it.
            let vaults = vaults(&text);
            for reference in ["secret:lab/bmc#password", "secret:lab/bmc"] {
                let read = vaults.read(reference, 64).expect(reference);
                assert_eq!(read.expose(), SECRET);
            }
            for (reference, word) in [
                ("secret:lab/other", "no such item"),
                ("secret:lab/bmc#pin", "\"pin\""),
                ("secret:elsewhere/bmc", "elsewhere"),
            ] {
                let error = refusal(&vaults, reference);
                assert!(error.contains(reference) && error.contains(word), "{error}");
            }
            let error = vaults.read("secret:lab/bmc", 3).expect_err("too large");
            assert!(error.to_string().contains("max_bytes"), "{error}");
        });
        assert!(!said.contains("marker"), "{said}");
    }

    /// Nobody can be asked, so a vault that needs a person is refused at once and none is ever announced to its provider.
    #[test]
    fn a_locked_vault_is_refused_at_once_and_its_provider_never_hears_of_a_person() {
        let vaults =
            vaults("[secrets.vault.shut]\nprovider = \"chest\"\ntag = \"shut\"\nlocked = true\n");
        let began = Instant::now();
        let error = refusal(&vaults, "secret:shut/bmc#password");
        assert!(began.elapsed() < Duration::from_secs(5), "it waited");
        assert!(
            error.contains("locked") && error.contains("unlock_with"),
            "{error}"
        );
        let asked = ASKED.lock().expect("the list");
        let of_it: Vec<_> = asked.iter().filter(|(tag, ..)| tag == "shut").collect();
        assert!(!of_it.is_empty(), "it was asked");
        assert!(
            of_it
                .iter()
                .all(|(_, call, attended)| *call != "unlock" && !attended),
            "{of_it:?}"
        );
    }

    /// What a vault's provider marks sensitive is read as a source's is, and only once the vault is used.
    #[test]
    fn a_vaults_own_secret_is_a_reference_and_never_the_secret() {
        let dir = directory();
        let kept = write(dir.path(), "key", "marker-from-a-file\n");
        let vault = |key: &str| format!("[secrets.vault.v]\nprovider = \"chest\"\nkey = '{key}'\n");
        let read = vaults(&vault(&format!("file:{}", kept.display()))).read("secret:v/any", 64);
        assert_eq!(read.expect("read").expose(), "marker-from-a-file");
        let two = format!(
            "{}[secrets.vault.w]\nprovider = \"chest\"\n",
            vault("secret:w/any#password")
        );
        let read = vaults(&two).read("secret:v/any", 64);
        assert_eq!(read.expect("read").expose(), PASSWORD);

        let written = vault("marker-written-out");
        let error = refusal(&vaults(&written), "secret:v/any");
        assert!(
            error.contains("key") && error.contains("never hold it"),
            "{error}"
        );
        let allowed = format!("[secrets]\nallow_literal = true\n{written}");
        let read = vaults(&allowed).read("secret:v/any", 64);
        assert_eq!(read.expect("read").expose(), "marker-written-out");

        let gone = dir.path().join("gone").display().to_string();
        let error = refusal(&vaults(&vault(&format!("file:{gone}"))), "secret:v/any");
        assert!(error.contains("cannot be opened"), "{error}");
    }

    #[test]
    fn a_provider_that_is_not_built_in_comes_from_the_nodes_own_provider_libraries() {
        let dir = directory();
        let named = write(dir.path(), "provider.dll", "no library");
        let text = format!(
            "[providers]\npaths = ['{}', '{}']\n[secrets.vault.keys]\nprovider = \"chest\"\n",
            named.display(),
            dir.path().join("absent-provider-library").display()
        );
        let quiet = logged(|| {
            vaults(&text).read("secret:keys/lab", 64).expect("built in");
        });
        assert!(
            !quiet.contains("provider library"),
            "none is looked at: {quiet}"
        );
        let more = format!("{text}[secrets.vault.other]\nprovider = \"stranger\"\n");
        let vaults = vaults(&more);
        let error = refusal(&vaults, "secret:other/item");
        assert!(
            error.contains("stranger") && error.contains("absent-provider-library"),
            "{error}"
        );
        vaults.read("secret:keys/lab", 64).expect("the others work");
    }

    #[test]
    fn what_is_not_a_whole_reference_is_not_quoted_and_a_missing_vault_is_named() {
        let vaults = vaults("");
        refusal(&vaults, "secret:marker-typed-here");
        assert!(refusal(&vaults, "secret:keys/lab").contains("[secrets.vault.keys]"));
    }

    #[test]
    fn vaults_that_would_open_each_other_are_refused() {
        let vaults = vaults(
            "[secrets.vault.a]\nprovider = \"chest\"\nunlock_with = \"secret:b/x\"\n\
             [secrets.vault.b]\nprovider = \"chest\"\nunlock_with = \"secret:a/x\"\n",
        );
        refusal(&vaults, "secret:a/item");
    }

    /// The HTTP client a server's vault is read with hands every byte it sends to the `log` crate at its lowest level.
    /// Nothing here takes those records; `tracing-log` would, so whoever adds it leaves out the target `ureq_proto`.
    #[test]
    fn nothing_records_what_the_http_client_logs() {
        let lock = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.lock");
        // A packaged crate has no workspace beside it.
        if let Ok(lock) = std::fs::read_to_string(lock) {
            assert!(!lock.contains("name = \"tracing-log\""));
        }
    }
}
