//! `bohio-app-cli`: reads the arguments and the environment, and gives the library this process's streams and signals.

#![forbid(unsafe_code)]

mod log;

use std::io::{self, IsTerminal};
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use bohio_app_cli::{Ask, Cli, Command, Device, Input, Installed, Places, World, run};
use clap::Parser;

fn main() -> ExitCode {
    let cli = Cli::parse();
    let mut places = match Places::find(cli.config.as_deref(), |name| std::env::var_os(name)) {
        Ok(places) => places,
        Err(why) => {
            eprintln!("bohio-app-cli: {why}");
            return ExitCode::FAILURE;
        }
    };
    let beside = std::env::current_exe().ok();
    let beside = beside.and_then(|program| program.parent().map(Path::to_path_buf));
    places.web = beside.as_ref().map(|folder| folder.join("web"));
    let stop = Arc::new(AtomicBool::new(false));
    // Anything else ends at once on a signal, with nothing to put in order.
    if matches!(
        cli.command,
        Command::Connect(_) | Command::Serve(_) | Command::Web { .. } | Command::Find { .. }
    ) {
        let stopped = Arc::clone(&stop);
        if let Err(error) = ctrlc::set_handler(move || stopped.store(true, Ordering::SeqCst)) {
            eprintln!("bohio-app-cli: the signals cannot be taken: {error}");
            return ExitCode::FAILURE;
        }
    }
    // A session's console is the machine's, so nothing is logged into it unless asked for.
    let usual = match cli.command {
        Command::Serve(_) => tracing::Level::INFO,
        _ => tracing::Level::ERROR,
    };
    log::start(std::env::var("BOHIO_APP_LOG").ok().as_deref(), usual);
    let mut device = match cli.command {
        Command::Connect(_) | Command::Remove { .. } | Command::Find { .. } => Device::open(),
        _ => None,
    };
    let mut app = Installed::new(beside, std::env::var_os("PATH"));
    let (input, mut out, mut err) = (io::stdin(), io::stdout(), io::stderr());
    let input = if input.is_terminal() && out.is_terminal() {
        Input::Console
    } else {
        Input::Pipe(Box::new(input))
    };
    let world = World {
        out: &mut out,
        err: &mut err,
        ask: device.as_mut().map(|device| device as &mut dyn Ask),
        app: &mut app,
        input,
        stop,
    };
    ExitCode::from(run(&cli, &places, world))
}
