//! Provider libraries mapped into the node at start (`[providers] paths`).
//!
//! A library is a file that exports guatiao's entry symbol and declares the Bohío kinds it serves. Mapping one runs its code
//! as the node's own account, so each candidate is read as data first ([`probe`]): a file that is not a library, or declares
//! no Bohío kind, is never mapped. Loading goes through guatiao's [`Registry::load_file`], which holds no `unsafe` of ours:
//! nothing here needs it. One library failing loads nothing from it and leaves the others to load.
//!
//! Every check is a default the operator may turn off: a library or its directory that another account may write is refused
//! while `[providers] check_access` holds, and loaded with a `non-default:` line in the log and the report when it does not.

#![forbid(unsafe_code)]

use std::fmt::Write as _;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
use bohio_api::guatiao::library::foreign::{Error as ForeignError, Foreign, Settings};
use bohio_api::guatiao::library::{Dlopen, Kind, Loading, Registry, probe};
use bohio_proto::hash::Algorithm;
use bohio_transfer::hash::digest_reader;

use crate::config::{DlopenChoice, ProvidersConfig};
use crate::ownership;

/// The source kinds of `bohio-api`, named by the kinds themselves: a library that declares none of them is not a
/// Bohío provider library.
const KINDS: [&str; 6] = [
    <dyn bohio_api::TerminalSource as Kind>::NAME,
    <dyn bohio_api::DesktopSource as Kind>::NAME,
    <dyn bohio_api::PowerSource as Kind>::NAME,
    <dyn bohio_api::MediaSource as Kind>::NAME,
    <dyn bohio_api::ExecSource as Kind>::NAME,
    <dyn bohio_api::FilesSource as Kind>::NAME,
];

/// The kinds a scan maps libraries for, and the word its report calls them by.
struct Wanted<'a> {
    kinds: &'a [&'a str],
    word: &'a str,
}

/// What became of one library.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LibraryState {
    /// Mapped; its providers are registered.
    Loaded,
    /// Passed over, which is an answer and not a fault: not a library, no Bohío kind, already loaded.
    Skipped,
    /// Could not be loaded (refused by the owner check, missing, or the loader's own failure).
    Failed,
}

impl LibraryState {
    /// The word the log and `bohio providers` use.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Loaded => "loaded",
            Self::Skipped => "skipped",
            Self::Failed => "failed",
        }
    }
}

/// One library of `[providers] paths`, as the start found it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Library {
    /// The file, or the configured path that named nothing.
    pub path: PathBuf,
    /// What became of it.
    pub state: LibraryState,
    /// Why, or what it offers.
    pub detail: String,
    /// `sha256:` and the digest of the file's bytes, when it was read.
    pub digest: Option<String>,
}

/// What loading `[providers] paths` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// `[providers] check_access`: `false` is the non-default choice.
    pub check_access: bool,
    /// One entry for each configured path that is a file or names nothing, and for each library file of a directory.
    pub libraries: Vec<Library>,
    /// One entry for each `[[providers.program]]`, as it is when the report is asked for.
    pub programs: Vec<super::Program>,
}

impl Default for Report {
    fn default() -> Self {
        Self {
            check_access: true,
            libraries: Vec::new(),
            programs: Vec::new(),
        }
    }
}

/// Tells the registry which loader maps a library, starts the foreign loader when that is the one, and logs each
/// non-default choice. The answer is what to tell a person about a foreign loader that refused to start.
///
/// The foreign loader (the system's own `ld.so` and glibc, started inside the process) is what a statically linked Linux
/// build on x86_64 or aarch64 loads libraries with. The process starts it once, with the settings of the first node that
/// needs it, and one foreign C library takes signal 33.
fn apply_loader(registry: &mut Registry, config: &ProvidersConfig) -> Option<&'static str> {
    let dlopen = match config.dlopen {
        DlopenChoice::Auto => Dlopen::Auto,
        DlopenChoice::System => Dlopen::System,
        DlopenChoice::Foreign => Dlopen::Foreign,
    };
    registry.set_dlopen(dlopen);
    if config.dlopen != DlopenChoice::Auto {
        tracing::warn!(
            "non-default: [providers] dlopen is {}: the loader a library is mapped with is not the one this build would choose",
            config.dlopen.name()
        );
    }
    if let Some(path) = &config.ld_so {
        tracing::warn!(
            "non-default: [providers] ld_so names {}: the foreign loader maps and enters that file, so whoever can write it chooses the code this node runs",
            path.display()
        );
    }
    if config.allow_reserved_signal_handlers {
        tracing::warn!(
            "non-default: [providers] allow_reserved_signal_handlers is true: the foreign loader starts even when this node handles signal 32 or 33, and may replace that handler"
        );
    }
    let (chosen, differs) = process_foreign(&PROCESS_FOREIGN, &ForeignChoice::of(config));
    if differs {
        tracing::warn!(
            "[providers] ld_so or allow_reserved_signal_handlers differs from the foreign loader this process already has: that loader's settings hold for the life of the process, so this node's are not applied"
        );
    }
    #[cfg(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    {
        if matches!(dlopen.resolved(), Dlopen::Foreign) {
            let mut settings = Settings::default();
            settings.ld_so = chosen.ld_so;
            settings.allow_reserved_signal_handlers = chosen.allow_reserved_signal_handlers;
            return start_foreign(registry, settings);
        }
    }
    let _ = chosen;
    None
}

/// Starts the process's foreign loader with `settings`, which the registry then shares.
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
fn start_foreign(registry: &mut Registry, settings: Settings) -> Option<&'static str> {
    match Foreign::start(&settings) {
        Ok(_) => None,
        Err(ForeignError::AlreadyStarted { setting }) => {
            // The registry is told no settings, so it shares the loader that is running.
            tracing::warn!(
                "the foreign loader this process already runs was started with another `{setting}`: it holds for the life of the process, so this node's settings are not applied"
            );
            None
        }
        Err(error) => {
            // A registry told the same settings fails the same way, so no library is mapped through a loader this node did not ask for.
            registry.set_foreign_settings(settings);
            foreign_advice(&error)
        }
    }
}

/// The two foreign-loader settings this node chooses. A process has one loader, which refuses a registry that names other
/// settings than the ones it started with, so every node in a process passes the first node's.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ForeignChoice {
    ld_so: Option<PathBuf>,
    allow_reserved_signal_handlers: bool,
}

impl ForeignChoice {
    fn of(config: &ProvidersConfig) -> Self {
        Self {
            ld_so: config.ld_so.clone(),
            allow_reserved_signal_handlers: config.allow_reserved_signal_handlers,
        }
    }
}

static PROCESS_FOREIGN: OnceLock<ForeignChoice> = OnceLock::new();

/// The settings every registry of this process passes: the first call's, and whether `wanted` asked for others.
fn process_foreign(
    slot: &OnceLock<ForeignChoice>,
    wanted: &ForeignChoice,
) -> (ForeignChoice, bool) {
    let held = slot.get_or_init(|| wanted.clone());
    (held.clone(), held != wanted)
}

/// Words a person can act on for a foreign loader that refused to start, or `None` for any other error.
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
fn foreign_advice(error: &ForeignError) -> Option<&'static str> {
    match error {
        ForeignError::NotALinker { .. } => Some(
            "`[providers] ld_so` does not name a dynamic linker (its own name is not ld-linux* or ld64*): point it at the system's `ld.so` (for example /lib64/ld-linux-x86-64.so.2) or remove the key",
        ),
        ForeignError::AlreadyStarted { .. } => Some(
            "this process already started the foreign loader with other `[providers] ld_so` or `allow_reserved_signal_handlers` settings, and a process has one: every node in it must use the same two",
        ),
        _ => None,
    }
}

/// Loads what `config` names into `registry` and reports each library. A library to run in a process of its own is checked
/// and read as data here, and comes back in the second answer (its place in the report, and its file) for the host to start.
pub(super) fn load(
    registry: &mut Registry,
    config: &ProvidersConfig,
) -> (Report, Vec<super::program::Hosted>) {
    let wanted = Wanted {
        kinds: &KINDS,
        word: "Bohío",
    };
    load_wanted(registry, config, &wanted)
}

/// Loads into `registry` the libraries of `config` that declare the kind of a provider of vaults, by the same checks and the same
/// loader as those of sources, and answers what became of each. None runs in a process of its own.
#[cfg(feature = "guacara")]
pub(crate) fn load_vault_providers(registry: &mut Registry, config: &ProvidersConfig) -> Report {
    let kind = <dyn guacara::guacara_api::SecretProvider as Kind>::NAME;
    let wanted = Wanted {
        kinds: &[kind],
        word: "vault",
    };
    let (mut report, apart) = load_wanted(registry, config, &wanted);
    for hosted in apart {
        let library = &mut report.libraries[hosted.index];
        library.state = LibraryState::Failed;
        library.detail =
            "a provider of vaults is not run in a process of its own: name it in `[providers] paths` with `isolate = false`"
                .to_owned();
        log(library);
    }
    report
}

fn load_wanted(
    registry: &mut Registry,
    config: &ProvidersConfig,
    wanted: &Wanted<'_>,
) -> (Report, Vec<super::program::Hosted>) {
    let mut report = Report {
        check_access: config.check_access,
        libraries: Vec::new(),
        programs: Vec::new(),
    };
    let mut hosted = Vec::new();
    if config.paths.is_empty() && config.isolated.is_empty() {
        return (report, hosted);
    }
    if !config.check_access {
        tracing::warn!(
            "non-default: [providers] check_access is false: who owns and who may write a provider library and its directory is not checked: whoever can write there chooses the code this node runs"
        );
    }
    let mut checked = ownership::Checked::new();
    let mut map_here = !config.paths.is_empty() && !config.isolate;
    let mut loader_advice = None;
    if map_here {
        // The linker the foreign loader enters runs as the node as much as a library does: it is checked as one, by the
        // one absolute path that is then handed to the loader.
        let mut config = config.clone();
        if let Some(ld_so) = config.ld_so.take() {
            let ld_so = std::path::absolute(&ld_so).unwrap_or(ld_so);
            let problems = if config.check_access {
                ownership::library_problems(&ld_so, &mut checked)
            } else {
                Vec::new()
            };
            if problems.is_empty() {
                config.ld_so = Some(ld_so);
            } else {
                let texts: Vec<String> = problems.into_iter().map(|problem| problem.text).collect();
                let library = Library {
                    path: ld_so,
                    state: LibraryState::Failed,
                    detail: format!(
                        "`[providers] ld_so` is refused, so no library is mapped into this node: {}",
                        texts.join("; ")
                    ),
                    digest: None,
                };
                log(&library);
                report.libraries.push(library);
                map_here = false;
            }
        }
        if map_here {
            loader_advice = apply_loader(registry, &config);
        }
    }
    let named = config
        .paths
        .iter()
        .filter(|_| map_here || config.isolate)
        .map(|path| (path, config.isolate))
        .chain(config.isolated.iter().map(|path| (path, true)));
    for (path, isolate) in named {
        for candidate in candidates(path, &mut report) {
            let (library, run_apart) = load_one(
                registry,
                &candidate,
                config.check_access,
                &mut checked,
                isolate,
                loader_advice,
                wanted,
            );
            if run_apart {
                hosted.push(super::program::Hosted {
                    index: report.libraries.len(),
                    file: candidate,
                });
            } else {
                log(&library);
            }
            report.libraries.push(library);
        }
    }
    (report, hosted)
}

/// The library files `path` names: itself, or the files of a directory that look like libraries, by name. A path that
/// is neither is a failed entry of `report` and names no candidate.
fn candidates(path: &Path, report: &mut Report) -> Vec<PathBuf> {
    let failed = |report: &mut Report, why: String| {
        let library = Library {
            path: path.to_owned(),
            state: LibraryState::Failed,
            detail: why,
            digest: None,
        };
        log(&library);
        report.libraries.push(library);
        Vec::new()
    };
    library_files(path).unwrap_or_else(|why| failed(report, why))
}

/// The library files `path` names: itself, or the files of a directory that look like libraries, by name.
///
/// # Errors
///
/// Why `path` names none: it is neither a file nor a directory, or cannot be listed.
fn library_files(path: &Path) -> Result<Vec<PathBuf>, String> {
    if path.is_dir() {
        match std::fs::read_dir(path) {
            Ok(entries) => {
                let mut files: Vec<PathBuf> = entries
                    .filter_map(Result::ok)
                    .map(|entry| entry.path())
                    .filter(|file| file.is_file() && has_library_extension(file))
                    .collect();
                files.sort();
                Ok(files)
            }
            Err(error) => Err(format!("the directory cannot be listed: {error}")),
        }
    } else if path.is_file() {
        Ok(vec![path.to_owned()])
    } else {
        Err("names no file or directory".to_owned())
    }
}

fn has_library_extension(file: &Path) -> bool {
    let wanted = if cfg!(windows) {
        "dll"
    } else if cfg!(target_os = "macos") {
        "dylib"
    } else {
        "so"
    };
    file.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case(wanted))
}

fn load_one(
    registry: &mut Registry,
    file: &Path,
    check_access: bool,
    checked: &mut ownership::Checked,
    isolate: bool,
    loader_advice: Option<&str>,
    wanted: &Wanted<'_>,
) -> (Library, bool) {
    let mut library = Library {
        path: file.to_owned(),
        state: LibraryState::Skipped,
        detail: String::new(),
        digest: None,
    };
    // With the check off nothing is asked of the file system: the operator chose to trust the place.
    if check_access {
        let problems = ownership::library_problems(file, checked);
        if !problems.is_empty() {
            let texts: Vec<String> = problems.into_iter().map(|problem| problem.text).collect();
            library.state = LibraryState::Failed;
            library.detail = format!("refused: {}", texts.join("; "));
            return (library, false);
        }
    }
    let probed = match probe(file) {
        Ok(probed) => probed,
        Err(error) => {
            library.detail = format!("could not be read as a library file: {error}");
            return (library, false);
        }
    };
    if !probed.entry {
        library.detail = "not a guatiao library".to_owned();
        library.digest = digest_of(file);
        return (library, false);
    }
    if !probed
        .declared
        .kinds()
        .any(|kind| wanted.kinds.contains(&kind))
    {
        let declared: Vec<&str> = probed.declared.kinds().collect();
        library.detail = if declared.is_empty() {
            "declares no kind, so it is not mapped".to_owned()
        } else {
            format!(
                "declares no {} kind (it declares {}), so it is not mapped",
                wanted.word,
                declared.join(", ")
            )
        };
        library.digest = digest_of(file);
        return (library, false);
    }
    if isolate {
        // Not mapped here: the host starts and the report is filled from what it answers.
        library.state = LibraryState::Loaded;
        library.detail = "to be run in a process of its own".to_owned();
        library.digest = digest_of(file);
        return (library, true);
    }
    match registry.load_file(file) {
        Ok(Loading::Loaded(loaded)) => {
            library.state = LibraryState::Loaded;
            let mut detail = format!(
                "{} {}: {} provider{}",
                loaded.id,
                loaded.version,
                loaded.providers,
                if loaded.providers == 1 { "" } else { "s" }
            );
            for skipped in &loaded.skipped {
                let _ = write!(detail, "; {skipped}");
            }
            library.detail = detail;
            let (digest, why) = vouched(loaded.digest());
            library.digest = digest;
            if let Some(why) = why {
                let _ = write!(library.detail, "; {why}");
            }
        }
        Ok(Loading::Skipped(why)) => {
            library.detail = why.to_string();
            library.digest = digest_of(file);
        }
        Err(error) => {
            library.state = LibraryState::Failed;
            let text = error.to_string();
            let advice = loader_advice
                .map(|advice| format!("{advice}; "))
                .unwrap_or_default();
            library.detail = format!(
                "{text}; {advice}`[providers] isolate = true` runs it in a process of its own, which needs neither this node's loader nor its C library"
            );
            library.digest = digest_of(file);
        }
    }
    (library, false)
}

/// The digest the loader vouches for, or none and why: the file at the path now is not shown as the one that was mapped.
fn vouched(answer: Result<Option<String>, std::io::Error>) -> (Option<String>, Option<String>) {
    match answer {
        Ok(digest) => (digest, None),
        Err(error) => (None, Some(format!("digest not vouched for: {error}"))),
    }
}

/// `sha256:` and the digest of the file, or `None` when it cannot be read.
fn digest_of(file: &Path) -> Option<String> {
    let mut reader = File::open(file).ok()?;
    let (digests, _) = digest_reader(&mut reader, &[Algorithm::Sha256], 64 * 1024).ok()?;
    digests
        .get(&Algorithm::Sha256)
        .map(|hex| format!("sha256:{hex}"))
}

fn log(library: &Library) {
    let digest = library.digest.as_deref().unwrap_or("no digest");
    let line = format!(
        "provider library {}: {}: {} ({digest})",
        library.path.display(),
        library.state.name(),
        library.detail
    );
    match library.state {
        LibraryState::Loaded | LibraryState::Skipped => tracing::info!("{line}"),
        LibraryState::Failed => tracing::warn!("{line}"),
    }
}

#[cfg(test)]
mod tests {
    use super::{ForeignChoice, OnceLock, PathBuf, process_foreign, vouched};

    fn choice(ld_so: Option<&str>, reserved: bool) -> ForeignChoice {
        ForeignChoice {
            ld_so: ld_so.map(PathBuf::from),
            allow_reserved_signal_handlers: reserved,
        }
    }

    #[test]
    fn every_node_of_a_process_passes_the_first_nodes_loader_settings() {
        let slot = OnceLock::new();
        let first = choice(Some("/opt/glibc/ld.so"), false);
        assert_eq!(process_foreign(&slot, &first), (first.clone(), false));
        assert_eq!(process_foreign(&slot, &first), (first.clone(), false));
        let (held, differs) = process_foreign(&slot, &choice(None, true));
        assert_eq!(
            held, first,
            "a later node does not change the loader's settings"
        );
        assert!(differs);
    }

    #[cfg(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    #[test]
    fn a_loader_refusal_the_person_can_fix_says_what_to_change() {
        use super::{ForeignError, foreign_advice};
        let not_linker = ForeignError::NotALinker {
            path: PathBuf::from("/lib/libm.so.6"),
            soname: Some("libm.so.6".to_owned()),
        };
        assert!(foreign_advice(&not_linker).is_some_and(|text| text.contains("[providers] ld_so")));
        let nameless = ForeignError::NotALinker {
            path: PathBuf::from("/x"),
            soname: None,
        };
        assert!(foreign_advice(&nameless).is_some());
        let started = ForeignError::AlreadyStarted { setting: "ld_so" };
        assert!(foreign_advice(&started).is_some_and(|text| text.contains("every node")));
        assert!(foreign_advice(&ForeignError::Forked).is_none());
    }

    /// The loader's own refusal of a file that is no linker is what reaches the person, and nothing has been entered.
    #[cfg(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    #[test]
    fn a_library_named_as_the_linker_is_refused_by_the_loader_with_advice() {
        use super::{Registry, Settings, start_foreign};
        let Some(library) = [
            "/lib64/libm.so.6",
            "/lib/x86_64-linux-gnu/libm.so.6",
            "/lib/aarch64-linux-gnu/libm.so.6",
            "/usr/lib64/libm.so.6",
        ]
        .into_iter()
        .map(PathBuf::from)
        .find(|path| path.is_file()) else {
            eprintln!("SKIPPED: no libm.so.6 at a usual path");
            return;
        };
        let mut settings = Settings::default();
        settings.ld_so = Some(library);
        // A stack no address space holds stops a start that got past the linker checks before anything is entered.
        settings.bootstrap_stack = 1 << 62;
        let advice = start_foreign(&mut Registry::new("bohio-test", "0"), settings);
        assert!(
            advice.is_some_and(|text| text.contains("[providers] ld_so")),
            "{advice:?}"
        );
    }

    #[test]
    fn a_digest_the_loader_cannot_vouch_for_is_not_replaced_by_the_file_as_it_is_now() {
        let changed = std::io::Error::other("the file changed since it was loaded");
        let (digest, why) = vouched(Err(changed));
        assert_eq!(digest, None);
        assert!(why.is_some_and(|why| why.contains("not vouched for") && why.contains("changed")),);
        assert_eq!(
            vouched(Ok(Some("sha256:ab".to_owned()))),
            (Some("sha256:ab".to_owned()), None)
        );
        assert_eq!(vouched(Ok(None)), (None, None));
    }
}
