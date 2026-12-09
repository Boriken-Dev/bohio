//! `bohio remote ... vscode`: prepare and start the VS Code server on a host, then listen on a local port that reaches it for as
//! long as the link lasts. An editor's extension runs this and connects the editor to the port it prints.

use std::fs::File;
use std::io::{Read, Write as _};
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::ExitCode;

use bohio_client::Open;
use bohio_client::forward::ForwardSettings;
use bohio_proto::hash::Algorithm;
use bohio_proto::vscode::{Op, Request, State};
use clap::Args;

use super::output;
use super::remote::explain;

/// `bohio remote ... vscode`.
#[derive(Debug, Args)]
pub struct RemoteVscodeArgs {
    /// The commit of the editor build that will connect: the server must be that build.
    #[arg(long)]
    pub commit: String,
    /// `stable` (default), `insiders` or `exploration`.
    #[arg(long, default_value = "stable")]
    pub quality: String,
    /// The host's operating system in the editor's spelling: `linux` (default), `darwin`, `alpine` or `win32`.
    #[arg(long, default_value = "linux")]
    pub platform: String,
    /// The host's architecture: `x64` (default), `arm64` or `armhf`.
    #[arg(long, default_value = "x64")]
    pub arch: String,
    /// `vscode` (default) or `vscodium`.
    #[arg(long, default_value = "vscode")]
    pub flavour: String,
    /// Where the host downloads the server from; the default for `vscode` is Microsoft's update service.
    #[arg(long)]
    pub url: Option<String>,
    /// The archive's SHA-256, checked wherever the archive comes from; worked out from `--upload` when that is given.
    #[arg(long)]
    pub sha256: Option<String>,
    /// A server archive (`.tar.gz`) to send to the host instead of its downloading one; the host does not try to download.
    #[arg(long, value_name = "FILE")]
    pub upload: Option<PathBuf>,
    /// The host does not download, and asks for the archive if it has not the server.
    #[arg(long)]
    pub offline: bool,
    /// The person accepts the server's license terms (https://aka.ms/vscode-server-license).
    #[arg(long)]
    pub accept_license: bool,
    /// Where the editor connects: the address and port to listen on here. Port 0 picks one.
    #[arg(long, value_name = "ADDRESS", default_value = "127.0.0.1:0")]
    pub local: String,
}

fn sha256_of(path: &PathBuf) -> Result<String, String> {
    let mut file = File::open(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let (digests, _) =
        bohio_transfer::hash::digest_reader(&mut file, &[Algorithm::Sha256], 256 * 1024)
            .map_err(|error| format!("{}: {error}", path.display()))?;
    digests
        .get(&Algorithm::Sha256)
        .cloned()
        .ok_or_else(|| "SHA-256 is not available".to_owned())
}

fn state_name(state: State) -> &'static str {
    match state {
        State::Present => "present",
        State::Installed => "installed",
        State::Upload => "upload",
        _ => "started",
    }
}

/// `bohio remote ... vscode`: prints `prepared present|installed`, `token TOKEN` and `listening ADDRESS` (one JSON object under
/// `--format json`), then carries each connection to the local address to the server until the link ends.
pub(super) fn run(
    link: &dyn Open,
    args: &RemoteVscodeArgs,
    settings: &ForwardSettings,
) -> Result<ExitCode, String> {
    let listener = TcpListener::bind(&args.local)
        .map_err(|error| format!("cannot listen on {}: {error}", args.local))?;
    let address = listener.local_addr().map_err(|error| error.to_string())?;
    if !cabuya::forward::is_loopback(address.ip()) {
        eprintln!(
            "bohio: {address} is not loopback: whoever connects to it reaches the server, and the token is printed"
        );
    }
    let sha256 = match (&args.sha256, &args.upload) {
        (Some(sha256), _) => Some(sha256.clone()),
        (None, Some(file)) => Some(sha256_of(file)?),
        (None, None) => None,
    };
    let shape = |op| {
        let mut request = Request::new(op, &args.commit);
        request.quality.clone_from(&args.quality);
        request.platform.clone_from(&args.platform);
        request.arch.clone_from(&args.arch);
        request.flavour.clone_from(&args.flavour);
        request
    };
    let mut prepare = shape(Op::Prepare);
    prepare.url.clone_from(&args.url);
    prepare.sha256 = sha256;
    prepare.offline = args.offline || args.upload.is_some();
    let mut start = shape(Op::Start);
    start.accept_license = args.accept_license;
    let connect = shape(Op::Connect);
    for request in [&prepare, &start, &connect] {
        request.validate().map_err(str::to_owned)?;
    }
    let mut open = args.upload.as_ref().map(|file| {
        let file = file.clone();
        move || -> std::io::Result<Box<dyn Read + Send>> { Ok(Box::new(File::open(&file)?)) }
    });
    let archive: Option<bohio_client::vscode::Archive<'_>> = open.as_mut().map(|open| open as _);
    let prepared = bohio_client::vscode::prepare(link, &prepare, archive, None)
        .map_err(|error| explain(&error))?;
    if !output::json() {
        // Said before the start, which may take a while: a person and a program both see how far it came.
        println!("prepared {}", state_name(prepared.state));
        let _ = std::io::stdout().flush();
    }
    let started =
        bohio_client::vscode::start(link, &start, None).map_err(|error| explain(&error))?;
    let token = started.token.unwrap_or_default();
    if output::json() {
        println!(
            "{}",
            serde_json::json!({
                "prepared": state_name(prepared.state),
                "token": token,
                "listening": address.to_string(),
            })
        );
    } else {
        println!("token {token}");
        println!("listening {address}");
    }
    let _ = std::io::stdout().flush();
    bohio_client::vscode::listen(link, &listener, &connect, &settings.options)
        .map_err(|error| error.to_string())?;
    Err("the link ended".to_owned())
}
