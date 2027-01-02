//! The machine's own git, with nothing of whoever runs the test.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// Runs git with `args`, its remotes `bohio::` served by the program under test with `config`.
pub fn run(config: Option<&str>, args: &[&str]) -> Output {
    let mut command = Command::new("git");
    for who in ["AUTHOR", "COMMITTER"] {
        command.env(format!("GIT_{who}_NAME"), "ana");
        command.env(format!("GIT_{who}_EMAIL"), "ana@example.invalid");
    }
    command
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CONFIG_GLOBAL",
            std::env::temp_dir().join("no-such-git-configuration"),
        )
        .env_remove("GIT_DIR");
    if let Some(config) = config {
        let programs = Path::new(env!("CARGO_BIN_EXE_git-remote-bohio"));
        let path = std::env::var_os("PATH").unwrap_or_default();
        let first = programs.parent().map(PathBuf::from);
        let path = std::env::join_paths(first.into_iter().chain(std::env::split_paths(&path)));
        command
            .env("PATH", path.expect("a path"))
            .env("BOHIO_CONFIG", config);
    }
    command.args(args).output().expect("git runs")
}

/// As [`run`], for what must go well; answers what it printed.
pub fn ok(config: Option<&str>, args: &[&str]) -> String {
    let done = run(config, args);
    assert!(done.status.success(), "{args:?}: {done:?}");
    String::from_utf8_lossy(&done.stdout).into_owned()
}

/// A work tree at `at` with one commit on `main` that holds `name` with `content`.
pub fn work(at: &str, name: &str, content: &[u8]) {
    ok(None, &["init", "--quiet", "--initial-branch=main", at]);
    commit(at, name, content);
}

/// Commits `content` as `name` in the work tree at `at`.
pub fn commit(at: &str, name: &str, content: &[u8]) {
    std::fs::write(Path::new(at).join(name), content).expect("written");
    ok(None, &["-C", at, "add", "--all"]);
    ok(None, &["-C", at, "commit", "--quiet", "-m", name]);
}
