//! Git over a link: `bohio remote HOST git`, and what git starts for a remote `bohio::HOST/PATH`.

use std::io::{BufRead, Read, Write};
use std::process::ExitCode;
use std::sync::Arc;
use std::thread;

use bohio_client::exec::Event;
use bohio_client::{Open, git};
use bohio_proto::git::{GitRequest, Service};
use clap::{Args, Parser as _};

use super::remote::{self, Client, explain};
use super::{Cli, Command};
use crate::config::Environment;

/// `bohio remote ... git`.
#[derive(Debug, Args)]
pub(crate) struct RemoteGitArgs {
    /// `upload-pack`: the host sends, for a clone or a fetch. `receive-pack`: the host receives a push, and makes the repository
    /// when there is none.
    #[arg(value_name = "SERVICE", value_parser = service)]
    pub service: Service,
    /// The repository: its whole path on the host, or its path below a folder the host's grant names.
    pub path: String,
    /// The version of git's wire protocol this side speaks (0 to 2); without it, the host's git chooses.
    #[arg(long, value_name = "N")]
    pub protocol: Option<u8>,
    /// Write an empty line before the first byte, which tells git that the host answered.
    #[arg(long, hide = true)]
    pub say_connected: bool,
}

fn service(name: &str) -> Result<Service, String> {
    Service::from_name(name).ok_or_else(|| "it is upload-pack or receive-pack".to_owned())
}

/// `bohio git-remote`.
#[derive(Debug, Args)]
pub(crate) struct GitRemoteArgs {
    /// The remote's name, or its address when it has none.
    pub remote: String,
    /// `HOST/PATH`. HOST is a name of `[remote]`, an endpoint (`tcp://host:port`), or a peer's id for the link this node's
    /// running `bohio serve` holds to it; `HOST,ID` is the machine ID that HOST leads to. PATH is below a folder of the host's
    /// grant, or whole when it begins with `/` or a drive.
    pub address: String,
}

/// Carries git's pack protocol between standard input and output and the host's git.
pub(super) fn run(
    link: &dyn Open,
    args: &RemoteGitArgs,
    client: &Client,
) -> Result<ExitCode, String> {
    let mut request = GitRequest::new(args.service, &args.path);
    request.version = args.protocol;
    let exec = git::open(link, &request, Some(client.reply)).map_err(|error| explain(&error))?;
    let exec = Arc::new(exec);
    let lost = |error: std::io::Error| format!("standard output: {error}");
    let mut out = std::io::stdout().lock();
    if args.say_connected {
        out.write_all(b"\n")
            .and_then(|()| out.flush())
            .map_err(lost)?;
    }
    let input = Arc::clone(&exec);
    let chunk = client.input_chunk.max(1);
    // Not waited for: it may be blocked on this process's input when the host's git ends.
    thread::spawn(move || {
        let mut buffer = vec![0_u8; chunk];
        let mut source = std::io::stdin().lock();
        while let Ok(count) = source.read(&mut buffer) {
            if count == 0 || input.write_stdin(&buffer[..count]).is_err() {
                break;
            }
        }
        let _ = input.finish_stdin();
    });
    loop {
        match exec.next(None).map_err(|error| explain(&error))? {
            // A git that is gone takes nothing more: leaving ends the one on the host.
            Some(Event::Stdout(bytes)) => {
                out.write_all(&bytes)
                    .and_then(|()| out.flush())
                    .map_err(lost)?;
            }
            Some(Event::Stderr(bytes)) => {
                let _ = std::io::stderr().lock().write_all(&bytes);
            }
            Some(Event::Exit(exit)) => {
                return Ok(remote::status_of(exit.code, exit.signal, exit.timed_out));
            }
            Some(_) => {}
            None => return Err("the stream ended before the host's git did".to_owned()),
        }
    }
}

/// Speaks with the git that started this as its remote helpers do: one capability, `connect`, after which the two gits speak
/// for themselves.
pub(super) fn helper(args: &GitRemoteArgs, environment: &Environment) -> Result<ExitCode, String> {
    let (host, path) = destination(&args.address)?;
    let say = |text: &str| {
        let mut out = std::io::stdout().lock();
        out.write_all(text.as_bytes())
            .and_then(|()| out.flush())
            .map_err(|error| format!("standard output: {error}"))
    };
    loop {
        let mut line = String::new();
        // The lock is given back after each line; what was read beyond it stays in the buffer all locks share.
        std::io::stdin()
            .lock()
            .read_line(&mut line)
            .map_err(|error| format!("standard input: {error}"))?;
        match line.trim_end() {
            "" => return Ok(ExitCode::SUCCESS),
            "capabilities" => say("connect\n\n")?,
            asked => {
                let name = asked.strip_prefix("connect ").ok_or_else(|| {
                    format!("git asked for `{asked}`, which a bohio remote has not")
                })?;
                let Some(service) = Service::from_name(name) else {
                    say("fallback\n")?;
                    continue;
                };
                return connect(&host, service, &path, environment);
            }
        }
    }
}

fn connect(
    host: &[String],
    service: Service,
    path: &str,
    environment: &Environment,
) -> Result<ExitCode, String> {
    let mut words = vec!["bohio", "remote"];
    words.extend(host.iter().map(String::as_str));
    words.extend(["git", "--say-connected"]);
    // Git reads the newest version a host offers, and has it for a fetch alone.
    if service == Service::UploadPack {
        words.extend(["--protocol", "2"]);
    }
    words.extend(["--", service.name(), path]);
    match Cli::try_parse_from(words).map(|cli| cli.command) {
        Ok(Command::Remote(args)) => remote::run(&args, environment),
        _ => Err("that is not an address of a host".to_owned()),
    }
}

/// The words of `bohio remote` that name the host of `address`, and the repository's path there.
fn destination(address: &str) -> Result<(Vec<String>, String), String> {
    let address = address.strip_prefix("bohio://").unwrap_or(address);
    let start = address.find("://").map_or(0, |at| at + 3);
    if address[..start].starts_with("stdio:") {
        return Err(
            "a program has no place in an address: name it in `[remote]` and use the name"
                .to_owned(),
        );
    }
    let Some((host, path)) = address[start..]
        .split_once('/')
        .filter(|(host, path)| !host.is_empty() && !path.is_empty())
    else {
        return Err("a remote is bohio::HOST/PATH".to_owned());
    };
    let mut parts = host.split(',');
    let first = parts.next().unwrap_or_default();
    let mut words = if first.starts_with("sha256:") && start == 0 {
        vec!["--via".to_owned(), first.to_owned()]
    } else {
        vec![format!("{}{first}", &address[..start])]
    };
    for machine in parts {
        words.extend(["--machine".to_owned(), decoded(machine)?]);
    }
    Ok((words, path.to_owned()))
}

/// `text` with each `%XX` as the byte it stands for: a machine's id may hold what ends one in an address.
fn decoded(text: &str) -> Result<String, String> {
    let wrong = || format!("`{text}` has a % that is not followed by two hexadecimal digits");
    let mut bytes = Vec::new();
    let mut rest = text.as_bytes();
    while let Some((&byte, after)) = rest.split_first() {
        rest = after;
        if byte != b'%' {
            bytes.push(byte);
            continue;
        }
        let (digits, after) = rest.split_at_checked(2).ok_or_else(wrong)?;
        let digits = std::str::from_utf8(digits).map_err(|_| wrong())?;
        bytes.push(u8::from_str_radix(digits, 16).map_err(|_| wrong())?);
        rest = after;
    }
    String::from_utf8(bytes).map_err(|_| wrong())
}

#[cfg(test)]
mod tests {
    use super::destination;

    #[test]
    fn an_address_names_a_host_and_a_path_there() {
        let id = format!("sha256:{}", "0".repeat(64));
        for (address, host, path) in [
            ("box/site.git", "box", "site.git"),
            ("box//srv/git/site.git", "box", "/srv/git/site.git"),
            ("box/C:/git/site.git", "box", "C:/git/site.git"),
            ("bohio://box/site.git", "box", "site.git"),
            ("tcp://h:7620/a/b.git", "tcp://h:7620", "a/b.git"),
            ("tcp://[::1]:7620/a", "tcp://[::1]:7620", "a"),
            ("box,lab/a", "box --machine lab", "a"),
            ("box,a%2Fb%2c,c/a", "box --machine a/b, --machine c", "a"),
            (
                &format!("{id},lab/a"),
                &format!("--via {id} --machine lab"),
                "a",
            ),
        ] {
            let (words, found) = destination(address).expect(address);
            assert_eq!((words.join(" ").as_str(), found.as_str()), (host, path));
        }
        for address in [
            "",
            "box",
            "box/",
            "/a",
            "tcp://h:1",
            "tcp:///a",
            "stdio://bohio serve/a",
            "box,%2/a",
            "box,%zz/a",
        ] {
            assert!(destination(address).is_err(), "{address}");
        }
    }
}
