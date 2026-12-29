//! The vaults a `secret:INSTANCE/ITEM#FIELD` reference is read from: the instances of the node account's `guacara.cfg`.
//!
//! Nobody is asked: the library is given no way to, and every call says that nobody is at the screen. A vault opens by what
//! `guacara.cfg` says opens it (`unlock_with`, a key of its own), else the reference is refused at once. That file chooses
//! what the node reads and may name libraries it runs, so it is held to the rule of the node's own configuration.

use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use guacara::guacara_api::question::{MAX_TEXT, plain};
use guacara::guacara_api::{Caller, Outcome, Reference};
use guacara::{Error, Guacara, Library, Settings, field_of};

use crate::access::library_files;
use crate::config::{ProvidersConfig, SecretsConfig};
use crate::ownership;
use crate::secret::{Secret, SecretError};

/// Reads `secret:` references.
pub(super) struct Vaults {
    /// `[secrets] guacara`; the account's own file when absent.
    file: Option<PathBuf>,
    /// `[secrets] check_access`, for the file.
    check_file: bool,
    /// `[secrets] guacara_libraries`.
    load: bool,
    /// `[providers] check_access`, for the libraries and for a file that names some.
    check_libraries: bool,
    /// The accounts whose ownership counts as the operator's.
    trusted: Vec<String>,
    linked: Vec<(&'static str, Library)>,
    /// The library built last and what it was built from. It is kept so that the sources of one vault sign in once.
    built: Mutex<Option<(Settings, Guacara)>>,
}

impl core::fmt::Debug for Vaults {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Vaults")
            .field("file", &self.file)
            .field("load", &self.load)
            .finish_non_exhaustive()
    }
}

impl Vaults {
    /// The vaults `[secrets]` names, read with the providers built in. `trusted` as `[service] trusted_owners`.
    pub(super) fn new(
        secrets: &SecretsConfig,
        providers: &ProvidersConfig,
        trusted: Vec<String>,
    ) -> Self {
        if secrets.guacara_libraries {
            tracing::warn!(
                "non-default: [secrets] guacara_libraries is true: the provider libraries `guacara.cfg` names run as the node's account"
            );
        }
        Self {
            file: secrets.guacara.clone(),
            check_file: secrets.check_access,
            load: secrets.guacara_libraries,
            check_libraries: providers.check_access,
            trusted,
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
        let (guacara, left_out) = self.library().map_err(refused)?;
        let mut caller = Caller::new("bohio");
        caller.purpose = Some("the settings of a source".to_owned());
        let explain = |error: Error| {
            let why = plain(&error.to_string(), MAX_TEXT);
            match error {
                Error::UnknownProvider { .. } if left_out => format!(
                    "{why}; the libraries its configuration names are loaded only with `[secrets] guacara_libraries = true`"
                ),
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
                    "the vault is locked and a node asks nobody: its configuration must say what opens it (`unlock_with`)"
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

    /// The library over the configuration file as it stands, and whether libraries it names were left out.
    fn library(&self) -> Result<(Guacara, bool), String> {
        let said = |error: Error| plain(&error.to_string(), MAX_TEXT);
        let path = match &self.file {
            Some(path) => path.clone(),
            None => Settings::default_path().map_err(said)?,
        };
        if !path.is_file() {
            return Err(format!("there is no file {}", path.display()));
        }
        let held = ownership::layer_problems(&path);
        ownership::decide(&held, self.check_file, &self.trusted)
            .map_err(|error| error.to_string())?;
        let mut settings = Settings::from_file(&path).map_err(said)?;
        // `[secrets] keep` says how long a value is used: one kept here as well would be an old one after that.
        settings.cache.enabled = false;
        settings.cache.file = None;
        let places = core::mem::take(&mut settings.libraries);
        let left_out = !self.load && !places.is_empty();
        if self.load && !places.is_empty() {
            let mut problems = held;
            let mut checked = ownership::Checked::new();
            for place in &places {
                let files = library_files(place)
                    .map_err(|why| format!("the library {}: {why}", place.display()))?;
                for file in files {
                    problems.extend(ownership::library_problems(&file, &mut checked));
                    settings.libraries.push(file);
                }
            }
            ownership::decide(&problems, self.check_libraries, &self.trusted)
                .map_err(|error| error.to_string())?;
        }
        let mut built = self.built.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((from, guacara)) = built.as_ref()
            && *from == settings
        {
            return Ok((guacara.clone(), left_out));
        }
        let guacara = Guacara::builder()
            .libraries(self.linked.iter().copied())
            .settings(settings.clone())
            .build()
            .map_err(said)?;
        for line in &guacara.report().failed {
            tracing::warn!(source = %line.source, "a provider library failed to load: {}", line.what);
        }
        *built = Some((settings, guacara.clone()));
        Ok((guacara, left_out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::time::{Duration, Instant};

    use guacara::guacara_api::error::unsupported;
    use guacara::guacara_api::{
        Acting, Answer, Field, Host, Lock, ProviderInfo, Read, Reading, SecretProvider, Stating,
        Unlocking, Writing,
    };
    use guatiao::library::ProviderError;
    use guatiao::{FromValue, Map, Provider, Schema, ToValue, Value};

    const PASSWORD: &str = "marker-master-password";
    const SECRET: &str = "marker-bmc-password";

    /// What a [`Chest`] was asked, by its tag: the call, and whether somebody was said to be at the screen.
    static ASKED: Mutex<Vec<(String, &str, bool)>> = Mutex::new(Vec::new());

    #[derive(ToValue, FromValue, Schema, Debug, Clone, Default)]
    #[map(default)]
    struct ChestSettings {
        tag: String,
        locked: bool,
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
            Read::of(vec![Field::new(field, PASSWORD)]).to_answer()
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

    fn write(dir: &Path, text: &str) -> PathBuf {
        let file = dir.join("guacara.cfg");
        std::fs::write(&file, text).expect("written");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).expect("mode");
        }
        file
    }

    fn vaults(file: &Path, secrets: SecretsConfig) -> Vaults {
        let secrets = SecretsConfig {
            guacara: Some(file.to_owned()),
            ..secrets
        };
        let mut vaults = Vaults::new(&secrets, &ProvidersConfig::default(), Vec::new());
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

    const OPENED: &str = "[instances.keys]\nprovider = \"chest\"\nsettings = { tag = \"opens\" }\n\
        [instances.lab]\nprovider = \"file\"\nunlock_with = \"secret:keys/lab#password\"\n\
        settings = { path = 'LAB', create = true }\n";

    /// Makes the sealed file of the instance `lab`, with one item in it.
    fn fill(vaults: &Vaults) {
        let (guacara, _) = vaults.library().expect("the library");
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
        let file = write(
            dir.path(),
            &OPENED.replace("LAB", &sealed.display().to_string()),
        );
        fill(&vaults(&file, SecretsConfig::default()));

        let text = logged(|| {
            // Built anew, so the vault is locked until its own configuration opens it.
            let vaults = vaults(&file, SecretsConfig::default());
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
        assert!(!text.contains("marker"), "{text}");
    }

    /// Nobody can be asked, so a vault that needs a person is refused at once and none is ever announced to its provider.
    #[test]
    fn a_locked_vault_is_refused_at_once_and_its_provider_never_hears_of_a_person() {
        let dir = directory();
        let file = write(
            dir.path(),
            "[instances.shut]\nprovider = \"chest\"\nsettings = { tag = \"shut\", locked = true }\n",
        );
        let vaults = vaults(&file, SecretsConfig::default());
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

    #[test]
    fn a_library_the_file_names_is_left_alone_until_the_node_allows_it() {
        let dir = directory();
        let named = dir.path().join("absent-provider-library");
        let file = write(
            dir.path(),
            &format!(
                "libraries = ['{}']\n[instances.keys]\nprovider = \"chest\"\n\
                 [instances.other]\nprovider = \"stranger\"\n",
                named.display()
            ),
        );
        let off = vaults(&file, SecretsConfig::default());
        off.read("secret:keys/lab", 64)
            .expect("a provider built in works without the switch");
        let error = refusal(&off, "secret:other/item");
        assert!(error.contains("guacara_libraries = true"), "{error}");

        let on = SecretsConfig {
            guacara_libraries: true,
            ..SecretsConfig::default()
        };
        let said = logged(|| {
            let error = refusal(&vaults(&file, on), "secret:other/item");
            assert!(error.contains("absent-provider-library"), "{error}");
        });
        assert!(said.contains("non-default: [secrets] guacara_libraries"));
    }

    #[test]
    fn what_is_not_a_whole_reference_is_not_quoted_and_a_missing_file_is_named() {
        let dir = directory();
        let vaults = vaults(&dir.path().join("guacara.cfg"), SecretsConfig::default());
        refusal(&vaults, "secret:marker-typed-here");
        assert!(refusal(&vaults, "secret:keys/lab").contains("guacara.cfg"));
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

    #[test]
    fn a_changed_file_is_read_again() {
        let dir = directory();
        let file = write(dir.path(), "");
        let vaults = vaults(&file, SecretsConfig::default());
        refusal(&vaults, "secret:keys/lab");
        write(dir.path(), "[instances.keys]\nprovider = \"chest\"\n");
        vaults.read("secret:keys/lab", 64).expect("it is there now");
    }

    #[cfg(unix)]
    #[test]
    fn a_file_others_may_write_is_refused_and_never_names_a_library_even_with_its_check_off() {
        use std::os::unix::fs::PermissionsExt;
        let dir = directory();
        let library = dir.path().join("provider");
        std::fs::write(&library, "").expect("written");
        let text = format!(
            "libraries = ['{}']\n[instances.keys]\nprovider = \"chest\"\n",
            library.display()
        );
        let file = write(dir.path(), &text);
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o666)).expect("mode");
        let unchecked = |guacara_libraries| SecretsConfig {
            check_access: false,
            guacara_libraries,
            ..SecretsConfig::default()
        };
        refusal(&vaults(&file, SecretsConfig::default()), "secret:keys/lab");
        vaults(&file, unchecked(false))
            .read("secret:keys/lab", 64)
            .expect("the operator waived the check of the file");
        refusal(&vaults(&file, unchecked(true)), "secret:keys/lab");
    }
}
