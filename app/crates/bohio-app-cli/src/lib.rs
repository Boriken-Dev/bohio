//! The app's command line: what is kept, a terminal on a machine, the gateway without a window, and the app in a browser,
//! over the same core and the same files as the app.
//!
//! [`run`] does what a [`Cli`] says with what a [`World`] gives it: it prints nothing of its own, reads no environment and
//! takes no signal.

#![forbid(unsafe_code)]

mod about;
mod app;
mod ask;
mod cli;
mod connect;
mod console;
mod editor;
mod find;
mod guests;
mod kept;
mod list;
mod places;
mod profiles;
mod protocols;
mod questions;
mod records;
mod serve;
mod text;
mod trusted;
mod web;

use std::io::{Read, Write};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

pub use app::{Installed, Start};
pub use ask::{Ask, Device};
pub use cli::{
    Cli, Command, ConnectArgs, Escape, Format, GuestsCommand, ListArgs, ServeArgs, TrustedCommand,
};
pub use places::Places;
pub use web::Web;

/// Where a terminal session's input comes from.
pub enum Input {
    /// This process's console: input and output are both a terminal.
    Console,
    /// Bytes that are nobody's keys: a file, a pipe, or a terminal whose output goes elsewhere.
    Pipe(Box<dyn Read + Send>),
}

/// What a run reads and writes beside the files.
pub struct World<'a> {
    /// Where results go.
    pub out: &'a mut dyn Write,
    /// Where all else goes.
    pub err: &'a mut dyn Write,
    /// Who answers what only a person can; `None` where there is nobody to ask.
    pub ask: Option<&'a mut dyn Ask>,
    /// What shows a screen.
    pub app: &'a mut dyn Start,
    /// What a terminal session reads.
    pub input: Input,
    /// Set from outside once the run is to end.
    pub stop: Arc<AtomicBool>,
}

/// Why a run ends without having done what was asked.
pub(crate) struct Failure {
    code: u8,
    words: String,
}

/// The exit status of a run that failed.
const FAILED: u8 = 1;
/// The exit status of wrong use, and of a name nothing has.
const USAGE: u8 = 2;
/// The exit status of a run its person or a signal ended.
const INTERRUPTED: u8 = 130;

impl Failure {
    fn failed(words: impl ToString) -> Self {
        Self {
            code: FAILED,
            words: words.to_string(),
        }
    }

    fn usage(words: impl ToString) -> Self {
        Self {
            code: USAGE,
            words: words.to_string(),
        }
    }
}

impl From<std::io::Error> for Failure {
    fn from(error: std::io::Error) -> Self {
        Self::failed(error)
    }
}

impl From<bohio_app_collection::Error> for Failure {
    fn from(error: bohio_app_collection::Error) -> Self {
        Self::failed(error)
    }
}

/// Does what `cli` says with the files of `places`, and answers the exit status.
pub fn run(cli: &Cli, places: &Places, mut world: World<'_>) -> u8 {
    let done = match &cli.command {
        Command::List(args) => list::list(places, args, &mut world),
        Command::Connect(args) => connect::connect(places, args, &mut world),
        Command::Find { source, format } => {
            find::find(places, source.as_deref(), *format, &mut world)
        }
        Command::Add {
            address,
            name,
            inside,
        } => records::add(
            places,
            address,
            name.as_deref(),
            inside.as_deref(),
            &mut world,
        ),
        Command::Rename { name, new } => records::rename(places, name, new, &mut world),
        Command::Move { name, inside } => {
            records::move_to(places, name, inside.as_deref(), &mut world)
        }
        Command::Remove { name, yes } => records::remove(places, name, *yes, &mut world),
        Command::Profiles { connection, format } => {
            profiles::profiles(places, connection.as_deref(), *format, &mut world)
        }
        Command::Protocols { format } => protocols::protocols(*format, &mut world),
        Command::Schema { scheme } => protocols::schema(scheme, &mut world),
        Command::Serve(args) => serve::serve(places, args, &mut world),
        Command::Web { port } => web::web(places, *port, &mut world),
        Command::Guests { command } => guests::guests(places, command.as_ref(), &mut world),
        Command::Trusted { command } => trusted::trusted(places, command.as_ref(), &mut world),
        Command::About => about::about(&mut world),
        Command::Licences => about::licences(&mut world),
    };
    let status = match done {
        Ok(status) => status,
        Err(failure) => {
            // There is nowhere left to say that this could not be said.
            let _ = writeln!(world.err, "bohio-app-cli: {}", text::lines(&failure.words));
            failure.code
        }
    };
    let _ = world.out.flush();
    let _ = world.err.flush();
    status
}
