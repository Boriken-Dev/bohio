// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The system's `ssh` program as the client: one process for each terminal, program and SFTP session. It reads the account's
//! own `ssh_config` (Kerberos, `ProxyJump`, an agent of its own), and never asks a question,
//! `BatchMode` being on, unless it is started in a terminal of the caller's ([`crate::system_ssh`]).

use std::process::Stdio;
use std::time::{Duration, Instant};

use bohio_api::guatiao::Status;
use bohio_api::guatiao::library::ProviderError;
use tokio::process::Command;

use crate::link::{Link, refuse};
use crate::settings::{HostKeyCheck, OpenSsh, Settings};

/// What a null `known_hosts` file is called here.
const NO_KNOWN_HOSTS: &str = if cfg!(windows) { "NUL" } else { "/dev/null" };

/// A path as the value of an `-o` option: with whitespace it is quoted, or `ssh` would read it as several files.
fn option_value(path: &str) -> String {
    if path.chars().any(char::is_whitespace) {
        format!("\"{}\"", path.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        path.to_owned()
    }
}

/// The options this provider sets from the source's settings, before the account's own and `ssh_args`. `asks` says whether
/// there is a person at its terminal.
fn options(settings: &Settings, asks: bool) -> Vec<String> {
    let mut args: Vec<String> = Vec::new();
    let mut option = |text: String| {
        args.push("-o".to_owned());
        args.push(text);
    };
    if !asks {
        option("BatchMode=yes".to_owned());
    }
    option(format!(
        "ConnectTimeout={}",
        settings.connect_timeout.as_secs().max(1)
    ));
    if let Some(keepalive) = settings.keepalive {
        option(format!(
            "ServerAliveInterval={}",
            keepalive.as_secs().max(1)
        ));
        option(format!("ServerAliveCountMax={}", settings.keepalive_max));
    }
    match settings.check {
        HostKeyCheck::Strict if asks => option("StrictHostKeyChecking=ask".to_owned()),
        HostKeyCheck::Strict => option("StrictHostKeyChecking=yes".to_owned()),
        HostKeyCheck::Tofu => option("StrictHostKeyChecking=accept-new".to_owned()),
        HostKeyCheck::Off => {
            option("StrictHostKeyChecking=no".to_owned());
            option(format!("UserKnownHostsFile={NO_KNOWN_HOSTS}"));
        }
    }
    if settings.check != HostKeyCheck::Off && settings.known_hosts_set {
        option(format!(
            "UserKnownHostsFile={}",
            option_value(&settings.known_hosts.to_string_lossy())
        ));
    }
    if !settings.agent {
        option("IdentityAgent=none".to_owned());
    }
    if let Some(identity) = &settings.identity {
        args.push("-i".to_owned());
        args.push(identity.to_string_lossy().into_owned());
        args.push("-o".to_owned());
        args.push("IdentitiesOnly=yes".to_owned());
    }
    args.push("-p".to_owned());
    args.push(settings.port.to_string());
    args.push("-l".to_owned());
    args.push(settings.user.clone());
    args
}

/// The arguments of `ssh`: the options, `before`, the host and `after`.
pub(crate) fn argv(
    settings: &Settings,
    ssh: &OpenSsh,
    asks: bool,
    before: &[&str],
    after: &[&str],
) -> Vec<String> {
    let mut args = options(settings, asks);
    args.extend(ssh.args.iter().cloned());
    args.extend(before.iter().map(|word| (*word).to_owned()));
    // `--` ends the options: a host is a destination whatever its first character.
    args.push("--".to_owned());
    args.push(settings.host.clone());
    args.extend(after.iter().map(|word| (*word).to_owned()));
    args
}

/// The client's program. Windows' own is used where the search path has no `ssh`.
pub(crate) fn program(ssh: &OpenSsh) -> String {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let is_found = || std::env::split_paths(&path).any(|folder| folder.join("ssh.exe").is_file());
    let own = std::env::var_os("SystemRoot")
        .map(|root| std::path::Path::new(&root).join(r"System32\OpenSSH\ssh.exe"))
        .filter(|own| cfg!(windows) && ssh.program == "ssh" && own.is_file() && !is_found());
    own.map_or_else(
        || ssh.program.clone(),
        |own| own.to_string_lossy().into_owned(),
    )
}

/// The process that runs `ssh`, with its options and then `before` (flags such as `-tt` or `-s`), the host and `after` (the
/// command, or the subsystem).
pub(crate) fn command(
    link: &Link,
    before: &[&str],
    after: &[&str],
) -> Result<Command, ProviderError> {
    let settings = &link.settings;
    let Some(ssh) = &settings.openssh else {
        return Err(refuse(
            Status::GUATIAO_ERR_INTERNAL,
            "the source does not use the system's ssh client",
        ));
    };
    let mut command = Command::new(program(ssh));
    command.args(argv(settings, ssh, false, before, after));
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x0800_0000);
    Ok(command)
}

/// Whether the host can be reached now: runs `true` on it, for at most `limit`. One login at a time, and its answer is kept
/// for `probe_every`, so a caller that asks often (each `info` of a peer) does not log in each time.
pub(crate) async fn probe(link: &Link, limit: Duration) -> Result<(), String> {
    let mut last = link.probed.lock().await;
    if let Some((when, outcome)) = last.as_ref()
        && when.elapsed() < link.settings.probe_every
    {
        return outcome.clone();
    }
    let outcome = login(link, limit).await;
    *last = Some((Instant::now(), outcome.clone()));
    outcome
}

async fn login(link: &Link, limit: Duration) -> Result<(), String> {
    let mut command =
        command(link, &["-T"], &["true"]).map_err(|error| error.message().to_string())?;
    command.stdin(Stdio::null());
    let run = async {
        let output = command.output().await.map_err(|error| {
            format!("{}: the ssh program could not run: {error}", link.target())
        })?;
        if output.status.success() {
            Ok(())
        } else {
            let text = String::from_utf8_lossy(&output.stderr);
            let line = text.lines().rev().find(|line| !line.trim().is_empty());
            Err(format!(
                "{}: {}",
                link.target(),
                line.unwrap_or("ssh did not connect")
            ))
        }
    };
    tokio::time::timeout(limit, run)
        .await
        .unwrap_or_else(|_| Err(format!("{}: no answer in time", link.target())))
}

#[cfg(test)]
mod tests {
    use super::argv;
    use crate::settings::SshSettings;

    fn read(edit: impl FnOnce(&mut SshSettings)) -> crate::settings::Settings {
        let mut settings = SshSettings::new("host.invalid");
        settings.user = Some("someone".to_owned());
        settings.client = "openssh".to_owned();
        edit(&mut settings);
        settings.read_with(None).unwrap()
    }

    #[test]
    fn the_host_follows_a_double_dash() {
        let settings = read(|_| {});
        let ssh = settings.openssh.clone().unwrap();
        let args = argv(&settings, &ssh, false, &["-tt"], &["ls", "-l"]);
        let at = args.iter().position(|word| word == "--").unwrap();
        assert_eq!(args[at + 1], "host.invalid", "{args:?}");
        assert_eq!(args[at + 2..], ["ls", "-l"], "{args:?}");
        assert!(args[..at].iter().any(|word| word == "-tt"), "{args:?}");
        assert_eq!(args.iter().filter(|word| *word == "--").count(), 1);
    }

    #[test]
    fn it_asks_only_in_a_terminal_of_the_callers() {
        let settings = read(|_| {});
        let ssh = settings.openssh.clone().unwrap();
        let has =
            |asks, word: &str| argv(&settings, &ssh, asks, &[], &[]).contains(&word.to_owned());
        assert!(has(false, "BatchMode=yes") && has(false, "StrictHostKeyChecking=yes"));
        assert!(!has(true, "BatchMode=yes") && has(true, "StrictHostKeyChecking=ask"));
    }

    #[test]
    fn a_known_hosts_path_with_a_space_is_one_option_value() {
        use super::option_value;
        assert_eq!(option_value("/a/known_hosts"), "/a/known_hosts");
        assert_eq!(option_value("/a b/k"), "\"/a b/k\"");
        assert_eq!(option_value("C:\\a b\\k\""), "\"C:\\\\a b\\\\k\\\"\"");
    }

    #[test]
    fn a_known_hosts_path_with_a_line_break_never_reaches_an_option() {
        let mut settings = SshSettings::new("host.invalid");
        settings.user = Some("someone".to_owned());
        settings.client = "openssh".to_owned();
        settings.known_hosts = Some("/k\n-oProxyCommand=x".to_owned());
        assert!(settings.read_with(None).is_err());
    }
}
