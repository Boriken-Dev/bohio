//! The stand-in for the VS Code server and an archive that holds it, for the tests of `bohio-vscode/1`.
#![forbid(unsafe_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Where cargo put the stand-in server, which `cargo test` builds beside the tests (`cargo build --example vscode_server` before
/// a run of one test). Cargo keeps the test programs in different folders by version, so every folder above this one is tried.
pub fn stand_in() -> PathBuf {
    let name = format!("vscode_server{}", std::env::consts::EXE_SUFFIX);
    let tests = std::env::current_exe().unwrap();
    tests
        .ancestors()
        .map(|folder| folder.join("examples").join(&name))
        .find(|candidate| candidate.is_file())
        .unwrap_or_else(|| {
            panic!("build the stand-in first: cargo build --example vscode_server ({tests:?})")
        })
}

/// A `.tar.gz` of a server folder under a top folder, as Microsoft's is, with the stand-in as its program. Returns its path and
/// SHA-256.
pub fn archive(dir: &Path, commit: &str) -> (PathBuf, String) {
    packed(dir, commit, "server.tar.gz", &["-czf"])
}

/// The same server as a `.zip`, which only a `bsdtar` (Windows, macOS) makes and reads.
pub fn zip(dir: &Path, commit: &str) -> (PathBuf, String) {
    packed(dir, commit, "server.zip", &["-a", "-cf"])
}

fn packed(dir: &Path, commit: &str, name: &str, flags: &[&str]) -> (PathBuf, String) {
    let stage = dir.join("stage");
    let top = stage.join("vscode-server-linux-x64");
    let bin = top.join("bin");
    fs::create_dir_all(&bin).unwrap();
    fs::write(
        top.join("product.json"),
        format!(r#"{{"serverApplicationName":"code-server","commit":"{commit}"}}"#),
    )
    .unwrap();
    fs::copy(
        stand_in(),
        bin.join(format!("code-server{}", std::env::consts::EXE_SUFFIX)),
    )
    .unwrap();
    if cfg!(windows) {
        // As the real `code-server.cmd` reads its arguments: the first one is compared as text, so a quoted flag is a syntax
        // error, and the rest are gathered one by one.
        let script = [
            "@echo off",
            "setlocal",
            "set HERE=%~dp0",
            "set _FIRST_ARG=%1",
            "if \"%_FIRST_ARG:~0,9%\"==\"--inspect\" (",
            "\tshift",
            ")",
            ":loop1",
            "if \"%~1\"==\"\" goto after_loop",
            "set RESTVAR=%RESTVAR% %1",
            "shift",
            "goto loop1",
            ":after_loop",
            "\"%HERE%code-server.exe\" %RESTVAR%",
            "endlocal & exit /b %errorlevel%",
            "",
        ]
        .join("\r\n");
        fs::write(bin.join("code-server.cmd"), script).unwrap();
    }
    let archive = dir.join(name);
    let made = Command::new("tar")
        .args(flags)
        .arg(&archive)
        .arg("-C")
        .arg(&stage)
        .arg("vscode-server-linux-x64")
        .output()
        .unwrap();
    assert!(
        made.status.success(),
        "{}",
        String::from_utf8_lossy(&made.stderr)
    );
    let digest = sha256(&archive);
    (archive, digest)
}

/// The SHA-256 of a file, by the system's own tool, so the test does not use the code it checks.
pub fn sha256(path: &Path) -> String {
    let output = if cfg!(windows) {
        Command::new("certutil")
            .arg("-hashfile")
            .arg(path)
            .arg("SHA256")
            .output()
            .unwrap()
    } else if cfg!(target_os = "macos") {
        Command::new("shasum")
            .args(["-a", "256"])
            .arg(path)
            .output()
            .unwrap()
    } else {
        Command::new("sha256sum").arg(path).output().unwrap()
    };
    let text = String::from_utf8_lossy(&output.stdout).to_string();
    let line = if cfg!(windows) {
        text.lines().nth(1).unwrap().replace(' ', "")
    } else {
        text.split_whitespace().next().unwrap().to_owned()
    };
    line.to_lowercase()
}
