//! What a host lets agents do, and the checks that say so.
//!
//! An agent is a program that acts on someone's behalf through a tool server (`guacara mcp`, or a desktop service).
//! Everything is refused until the settings allow it, and a refusal says which setting allows it.

use core::fmt;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use guacara_api::guatiao::{FromValue, Schema, ToValue};

/// What agents may do. Unknown keys are refused; every default is the safest answer.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq, Default)]
#[map(default, deny_unknown_fields, crate = ::guacara_api::guatiao)]
pub struct AgentSettings {
    /// Whether a plain secret value may be given in a tool call (`add_item`, `update_item`). A value in a tool call is
    /// already in the agent's context; off, a field is given as a reference to another secret, as a generated value or
    /// as public text.
    pub accept_values: bool,
    /// Which programs `use_secret` may run: `never` (the default), `allowlist` (the ones `programs` names) or `any`.
    pub run: RunPolicy,
    /// With `run = "allowlist"`: the programs, each written exactly as the agent will name it: a bare name
    /// (`backup-lab`), looked for on the `PATH` this library runs with and never in the current directory, or an
    /// absolute path. An allowed program does everything its arguments, its own configuration and the files of the
    /// current directory can make it do, which for many programs is running others.
    pub programs: Vec<String>,
    /// With `run = "allowlist"`: the environment variables an agent may set for those programs, by name (on Windows in
    /// any letter case). Empty, none. One that says what is loaded or run (`PATH`, `LD_PRELOAD`, `BASH_ENV`) lets the
    /// agent run what it likes.
    pub variables: Vec<String>,
    /// What `read_secret` may give an agent: an instance (`vault`) or one item of it (`vault/github`, its id letter for
    /// letter as it is stored). Empty, nothing. When it names anything, an agent may copy only what it names: a copy
    /// of anything else could be read where it was written.
    pub reveal: Vec<String>,
    /// Where an agent may write: an instance (`vault`: `add_item`, and `update_item` of any item) or one item of it
    /// (`vault/github`, its id letter for letter as it is stored: `update_item` of that item). Empty, nowhere. What
    /// others may read there (a paired machine, `reveal`), an agent can then put there.
    pub write: Vec<String>,
    /// Whether an agent may set or change an item's `hosts`, which decide the sites its login is filled in on.
    pub hosts: bool,
}

/// Which programs an agent may run with a secret.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[map(rename_all = "snake_case", crate = ::guacara_api::guatiao)]
pub enum RunPolicy {
    /// None.
    #[default]
    Never,
    /// Only the programs `AgentSettings::programs` names.
    Allowlist,
    /// Any program.
    Any,
}

/// A request the settings do not allow, and what would.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Denied {
    /// The refusal, naming the setting that allows it. It never holds a value.
    pub why: String,
}

impl fmt::Display for Denied {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.why)
    }
}

impl core::error::Error for Denied {}

fn denied(why: &str) -> Denied {
    Denied {
        why: why.to_owned(),
    }
}

/// Whether `item`, of an entry `<instance>/<item>`, stands for everything beneath it: `lab/`, a vault another machine keeps.
pub(crate) fn is_beneath(item: &str) -> bool {
    item.len() > 1 && item.ends_with('/')
}

/// Whether `entries` name `item` of `instance`: by the instance (`vault`, every item of it), by the item (`vault/github`, that id
/// exactly) or by what it is in (`desk/lab/`, every item whose id begins so). An empty entry names nothing.
pub(crate) fn names(entries: &[String], instance: &str, item: &str) -> bool {
    entries.iter().any(|entry| match entry.split_once('/') {
        Some((i, it)) => i == instance && (it == item || is_beneath(it) && item.starts_with(it)),
        None => !entry.is_empty() && entry == instance,
    })
}

/// Whether `entries` name the whole of `instance`.
pub(crate) fn names_whole(entries: &[String], instance: &str) -> bool {
    !instance.is_empty() && !instance.contains('/') && entries.iter().any(|e| e == instance)
}

/// The absolute file `program` stands for: itself when it is absolute, else a bare name's first match in the absolute
/// folders of `path`.
fn resolved(program: &str, path: Option<&OsStr>) -> Option<PathBuf> {
    if Path::new(program).is_absolute() {
        return names_of(program)
            .into_iter()
            .map(PathBuf::from)
            .find(|p| runs(p));
    }
    let separators: &[char] = if cfg!(windows) {
        &['/', '\\', ':']
    } else {
        &['/']
    };
    if program.is_empty() || program.contains(separators) || matches!(program, "." | "..") {
        return None;
    }
    std::env::split_paths(path?)
        .filter(|folder| folder.is_absolute())
        .flat_map(|folder| {
            names_of(program)
                .into_iter()
                .map(move |name| folder.join(name))
        })
        .find(|candidate| runs(candidate))
}

/// The file names a program's name may stand for: on Windows one with no extension of a program is an `.exe` or a
/// `.com`.
fn names_of(program: &str) -> Vec<String> {
    let complete = !cfg!(windows)
        || Path::new(program)
            .extension()
            .and_then(OsStr::to_str)
            .is_some_and(|extension| {
                ["exe", "com", "bat", "cmd"]
                    .iter()
                    .any(|known| extension.eq_ignore_ascii_case(known))
            });
    if complete {
        vec![program.to_owned()]
    } else {
        vec![format!("{program}.exe"), format!("{program}.com")]
    }
}

/// Whether `path` is a file this system would start.
fn runs(path: &Path) -> bool {
    // The links Windows makes for the programs of its store open to nobody and are started all the same.
    let Ok(found) = path.metadata().or_else(|_| path.symlink_metadata()) else {
        return false;
    };
    #[cfg(unix)]
    let runs = found.is_file()
        && std::os::unix::fs::PermissionsExt::mode(&found.permissions()) & 0o111 != 0;
    #[cfg(not(unix))]
    let runs = !found.is_dir();
    runs
}

impl AgentSettings {
    /// Whether a plain value may be given in a tool call.
    ///
    /// # Errors
    ///
    /// [`Denied`] unless `accept_values` is on.
    pub fn check_value(&self) -> Result<(), Denied> {
        if self.accept_values {
            Ok(())
        } else {
            Err(denied(
                "a plain value in a tool call is not accepted (setting agents.accept_values is false): it would already \
                 be in the agent's context; give a reference to another secret, or ask for it to be generated",
            ))
        }
    }

    /// What `use_secret` starts for `program`, named as the agent named it: with `run = "any"` that name, with
    /// `"allowlist"` the absolute file an entry of `programs` stands for, found on this process's own `PATH`.
    ///
    /// # Errors
    ///
    /// [`Denied`] naming `agents.run` or `agents.programs` when it may not run, or when the entry finds no program.
    pub fn check_run(&self, program: &str) -> Result<String, Denied> {
        match self.run {
            RunPolicy::Any => Ok(program.to_owned()),
            RunPolicy::Allowlist if self.programs.iter().any(|p| p == program) => {
                resolved(program, std::env::var_os("PATH").as_deref())
                    .and_then(|path| path.into_os_string().into_string().ok())
                    .ok_or_else(|| {
                        denied(
                            "that entry of agents.programs finds no program: an entry is a bare name on the PATH this \
                             server runs with (a .bat or .cmd file with its extension), or an absolute path",
                        )
                    })
            }
            RunPolicy::Allowlist => Err(denied(
                "that program is not in agents.programs (agents.run is \"allowlist\"); add it there to allow it",
            )),
            RunPolicy::Never => Err(denied(
                "running programs is off (setting agents.run is \"never\"); set it to \"allowlist\" with agents.programs, \
                 or to \"any\", to allow it",
            )),
        }
    }

    /// Whether an agent may set the environment variable `name` for a program it runs, to a value or to the path of a
    /// file.
    ///
    /// # Errors
    ///
    /// [`Denied`] naming `agents.variables` when `run` is `"allowlist"` and `variables` does not name it.
    pub fn check_variable(&self, name: &str) -> Result<(), Denied> {
        let same = |allowed: &String| {
            if cfg!(windows) {
                allowed.eq_ignore_ascii_case(name)
            } else {
                allowed == name
            }
        };
        if self.run != RunPolicy::Allowlist || self.variables.iter().any(same) {
            Ok(())
        } else {
            Err(denied(&format!(
                "setting the variable {name:?} is not allowed (setting agents.variables does not name it; agents.run is \
                 \"allowlist\"): hand the secret over on standard input, or add the variable there to allow it"
            )))
        }
    }

    /// Whether `read_secret` may give an agent a value of `item` in `instance`.
    ///
    /// # Errors
    ///
    /// [`Denied`] naming `agents.reveal` and suggesting `use_secret` when it may not.
    pub fn check_reveal(&self, instance: &str, item: &str) -> Result<(), Denied> {
        if names(&self.reveal, instance, item) {
            Ok(())
        } else {
            Err(denied(
                "revealing this secret to an agent is not allowed (setting agents.reveal does not name its instance or \
                 item): use use_secret to hand it to a program without reading it, or add it to agents.reveal",
            ))
        }
    }

    /// Whether an agent may copy a value of `item` in `instance` into another item (a `reference` in `add_item` or
    /// `update_item`): anything while `reveal` is empty, else only what `reveal` names. Where the copy goes does not
    /// matter, since two instances may be one store.
    ///
    /// # Errors
    ///
    /// [`Denied`] naming `agents.reveal` when it may not.
    pub fn check_copy(&self, instance: &str, item: &str) -> Result<(), Denied> {
        if self.reveal.iter().all(String::is_empty) || names(&self.reveal, instance, item) {
            Ok(())
        } else {
            Err(denied(
                "copying this secret is not allowed: the setting agents.reveal lets agents read values and does not name \
                 this one's instance or item, so its copy could be read; use use_secret to hand it to a program, or \
                 add it to agents.reveal",
            ))
        }
    }

    /// Whether an agent may change `item` of `instance`, or with no `item` add one there. Anything `update_item` does
    /// is a change: a field, a title, what is dropped, the places it sits in.
    ///
    /// # Errors
    ///
    /// [`Denied`] naming `agents.write` when it may not.
    pub fn check_write(&self, instance: &str, item: Option<&str>) -> Result<(), Denied> {
        let (named, why) = match item {
            None => (
                names_whole(&self.write, instance),
                "adding an item there is not allowed (setting agents.write does not name the instance): add the \
                 instance to agents.write to allow it",
            ),
            Some(item) => (
                names(&self.write, instance, item),
                "changing this item is not allowed (setting agents.write does not name its instance or item): add it \
                 to agents.write to allow it",
            ),
        };
        if named { Ok(()) } else { Err(denied(why)) }
    }

    /// Whether an agent may set or change an item's hosts.
    ///
    /// # Errors
    ///
    /// [`Denied`] unless `hosts` is on.
    pub fn check_hosts(&self) -> Result<(), Denied> {
        if self.hosts {
            Ok(())
        } else {
            Err(denied(
                "setting an item's hosts is not allowed (setting agents.hosts is false): they decide which sites its \
                 login is filled in on; leave hosts out, or set agents.hosts to true to allow it",
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(run: RunPolicy, programs: &[&str], reveal: &[&str]) -> AgentSettings {
        AgentSettings {
            accept_values: false,
            run,
            programs: programs.iter().map(|s| (*s).to_owned()).collect(),
            reveal: reveal.iter().map(|s| (*s).to_owned()).collect(),
            ..AgentSettings::default()
        }
    }

    #[test]
    fn everything_is_refused_by_default_and_the_refusal_names_the_setting() {
        let none = AgentSettings::default();
        assert!(
            none.check_value()
                .unwrap_err()
                .why
                .contains("agents.accept_values")
        );
        assert!(
            none.check_run("git")
                .unwrap_err()
                .why
                .contains("agents.run")
        );
        let why = none.check_reveal("vault", "github").unwrap_err().why;
        assert!(why.contains("agents.reveal") && why.contains("use_secret"));
        for item in [None, Some("github")] {
            let why = none.check_write("vault", item).unwrap_err().why;
            assert!(why.contains("agents.write"));
        }
        assert!(none.check_hosts().unwrap_err().why.contains("agents.hosts"));
    }

    #[test]
    fn write_names_an_instance_or_one_item_of_it() {
        let on = AgentSettings {
            write: vec!["lab".to_owned(), "vault/github".to_owned(), String::new()],
            hosts: true,
            ..AgentSettings::default()
        };
        assert!(on.check_write("lab", None).is_ok() && on.check_write("lab", Some("x")).is_ok());
        assert!(on.check_write("vault", Some("github")).is_ok());
        for (instance, item) in [
            ("vault", None),
            ("vault", Some("GitHub")),
            ("vault/github", None),
            ("labs", None),
            ("", None),
            ("", Some("")),
        ] {
            assert!(
                on.check_write(instance, item).is_err(),
                "{instance} {item:?}"
            );
        }
        assert!(on.check_hosts().is_ok());
    }

    #[test]
    fn values_are_accepted_when_the_setting_says_so() {
        let on = AgentSettings {
            accept_values: true,
            ..AgentSettings::default()
        };
        assert!(on.check_value().is_ok());
    }

    #[test]
    fn an_allowlist_matches_the_program_exactly() {
        let shell = if cfg!(windows) { "cmd" } else { "sh" };
        let own = std::env::current_exe().unwrap().display().to_string();
        let list = settings(RunPolicy::Allowlist, &[shell, &own, "./sh", "no-such"], &[]);
        let found = PathBuf::from(list.check_run(shell).unwrap());
        assert!(found.is_absolute() && found.is_file(), "{found:?}");
        assert_eq!(list.check_run(&own).unwrap(), own);
        for other in ["SH", "./sh", "sh.exe", "/bin/bash", "no-such", ""] {
            let why = list.check_run(other).unwrap_err().why;
            assert!(why.contains("agents.programs"), "{other}");
        }
        assert!(
            settings(RunPolicy::Allowlist, &[], &[])
                .check_run(shell)
                .is_err()
        );
        let any = settings(RunPolicy::Any, &[], &[]);
        assert_eq!(any.check_run("anything").unwrap(), "anything");
        assert!(
            settings(RunPolicy::Never, &["git"], &[])
                .check_run("git")
                .is_err()
        );
    }

    #[test]
    fn a_name_is_looked_for_in_the_absolute_folders_of_the_path_only() {
        let folder = std::env::current_exe().unwrap();
        let folder = folder.parent().unwrap().join("allowlist-names");
        let (first, second) = (folder.join("first"), folder.join("second"));
        for each in [&first, &second] {
            std::fs::create_dir_all(each).unwrap();
        }
        let make = |path: &Path, runs: bool| {
            std::fs::write(path, "").unwrap();
            #[cfg(unix)]
            std::fs::set_permissions(
                path,
                std::os::unix::fs::PermissionsExt::from_mode(if runs { 0o700 } else { 0o600 }),
            )
            .unwrap();
            let _ = runs;
        };
        let (bare, file) = if cfg!(windows) {
            ("tool", "tool.exe")
        } else {
            ("tool", "tool")
        };
        // What does not run is passed over, and so is a folder of that name.
        if cfg!(windows) {
            make(&first.join("tool"), false);
        } else {
            make(&first.join(file), false);
        }
        std::fs::create_dir_all(first.join(if cfg!(windows) { "tool.com" } else { "other" }))
            .unwrap();
        make(&second.join(file), true);
        make(&second.join("script.cmd"), true);
        let path = std::env::join_paths([&first, &second]).unwrap();
        assert_eq!(resolved(bare, Some(&path)), Some(second.join(file)));
        assert_eq!(
            resolved("script.cmd", Some(&path)),
            Some(second.join("script.cmd"))
        );
        assert_eq!(resolved("script", Some(&path)), None);
        let absolute = second.join(bare).display().to_string();
        assert_eq!(resolved(&absolute, None), Some(second.join(file)));

        for name in ["", ".", "..", "./tool", "second/tool", "tool/"] {
            assert_eq!(resolved(name, Some(&path)), None, "{name}");
        }
        #[cfg(windows)]
        for name in ["C:tool", "\\tool", ".\\tool", "second\\tool"] {
            assert_eq!(resolved(name, Some(&path)), None, "{name}");
        }
        assert_eq!(resolved(bare, None), None);
        for relative in ["", ".", "second"] {
            assert_eq!(resolved("Cargo.toml", Some(OsStr::new(relative))), None);
        }
    }

    #[test]
    fn an_allowlisted_program_gets_only_the_variables_the_settings_name() {
        let mut list = settings(RunPolicy::Allowlist, &["sh"], &[]);
        assert!(list.check_variable("TOKEN").is_err());
        list.variables = vec!["TOKEN".to_owned()];
        assert!(list.check_variable("TOKEN").is_ok());
        assert_eq!(list.check_variable("token").is_ok(), cfg!(windows));
        for other in ["PATH", "LD_PRELOAD", "TOKEN ", ""] {
            let why = list.check_variable(other).unwrap_err().why;
            assert!(why.contains("agents.variables"), "{other}");
        }
        assert!(
            settings(RunPolicy::Any, &[], &[])
                .check_variable("PATH")
                .is_ok()
        );
    }

    #[test]
    fn only_what_may_be_read_is_copied_once_anything_may_be_read() {
        let nothing = settings(RunPolicy::Never, &[], &[""]);
        assert!(nothing.check_copy("vault", "github").is_ok());
        let some = settings(RunPolicy::Never, &[], &["lab", "vault/github"]);
        assert!(some.check_copy("lab", "x").is_ok() && some.check_copy("vault", "github").is_ok());
        for (instance, item) in [("vault", "GitHub"), ("vault", "other"), ("other", "github")] {
            let why = some.check_copy(instance, item).unwrap_err().why;
            assert!(why.contains("agents.reveal"), "{instance}/{item}");
        }
        assert!(names_whole(&some.reveal, "lab"));
        for other in ["vault", "vault/github", ""] {
            assert!(!names_whole(&some.reveal, other), "{other}");
        }
    }

    #[test]
    fn reveal_names_an_instance_or_one_item_of_it() {
        let reveal = settings(RunPolicy::Never, &[], &["lab", "vault/github", "odd/a/b"]);
        assert!(reveal.check_reveal("lab", "anything").is_ok());
        assert!(reveal.check_reveal("vault", "github").is_ok());
        assert!(reveal.check_reveal("vault", "other").is_err());
        assert!(reveal.check_reveal("labs", "x").is_err());
        assert!(reveal.check_reveal("other", "github").is_err());
        assert!(reveal.check_reveal("odd", "a/b").is_ok());
        assert!(
            settings(RunPolicy::Never, &[], &[""])
                .check_reveal("", "")
                .is_err()
        );
    }
}
