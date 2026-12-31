//! A terminal on a node, or on a machine this program reaches itself.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::time::Duration;

use bohio_api::model::{TerminalExit, UNNAMED_SIGNAL};
use bohio_api::vocab;
use bohio_client::Error;
use bohio_client::connect::Connection;
use bohio_client::shell::{Event as ShellEvent, Shell};
use bohio_proto::notice::Notice;
use bohio_proto::shell::{Exit, Request, ShellKind};
use coqui_peer::PeerId;
use guatiao::Status;

use crate::here::HereTerminal;
use crate::link::Over;
use crate::model::Ending;

/// How long the node may take to start the shell.
pub(crate) const START: Duration = Duration::from_secs(20);
/// How long a terminal of this program is waited on before it is seen that it was closed.
const LOOK: Duration = Duration::from_millis(100);
/// How much of what it printed is taken at once.
const CHUNK: usize = 64 * 1024;

/// How long a Break is held.
const BREAK: Duration = Duration::from_millis(250);

/// The shell that is the one everybody on the node shares.
const CONSOLE: &str = "console";

/// What to open on the node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum What {
    /// A new terminal, which ends with the session.
    Start(Box<Request>),
    /// A session the node runs, which outlives this one.
    Session(String),
}

impl What {
    pub(crate) fn shell(
        shell: Option<&str>,
        folder: Option<String>,
        term: Option<String>,
        size: (Option<u16>, Option<u16>),
    ) -> Result<Self, String> {
        let mut request = match shell {
            None => Request::own(None),
            Some(CONSOLE) => Request::console(None),
            Some(name) => ShellKind::KNOWN
                .into_iter()
                .find(|kind| kind.program() == name)
                .map(Request::kind)
                .ok_or_else(|| {
                    let known = ShellKind::KNOWN.map(ShellKind::program).join(", ");
                    format!("the shell is one of {known} and {CONSOLE}, not {name:?}")
                })?,
        };
        request.cwd = folder;
        if let Some(term) = term {
            request.env.set.insert("TERM".to_owned(), term);
        }
        request.cols = size.0.unwrap_or(request.cols);
        request.rows = size.1.unwrap_or(request.rows);
        Ok(Self::Start(Box::new(request)))
    }

    /// What the node must allow this side for it.
    pub(crate) fn needs(&self) -> &'static str {
        match self {
            Self::Start(_) => "shell",
            Self::Session(_) => "shell,session",
        }
    }

    /// Asks the node for it.
    pub(crate) fn open(&self, connection: &Connection, patience: Duration) -> Result<Shell, Error> {
        match self {
            Self::Start(request) => Shell::start(connection, request, Some(patience)),
            Self::Session(id) => Shell::attach_within(connection, id, Some(0), Some(patience))
                .map(|(shell, _)| shell),
        }
    }
}

/// Input on its way to the node, in the order it was given.
pub(crate) enum Input {
    Typed(Vec<u8>),
    Resized(u16, u16),
    Break,
}

/// An open terminal.
pub(crate) enum Tty {
    /// Of a node.
    Node { node: PeerId, shell: Shell },
    /// Of a machine this program reaches itself.
    Here {
        here: HereTerminal,
        closed: AtomicBool,
    },
}

impl Tty {
    pub(crate) fn node(node: PeerId, shell: Shell) -> Self {
        Self::Node { node, shell }
    }

    pub(crate) fn here(here: HereTerminal) -> Self {
        Self::Here {
            here,
            closed: AtomicBool::new(false),
        }
    }

    /// Whether it takes a Break.
    pub(crate) fn breaks(&self) -> bool {
        match self {
            Self::Node { shell, .. } => shell.serves(bohio_proto::line::BREAK),
            Self::Here { here, .. } => here.breaks,
        }
    }

    /// Ends it without waiting for the other side.
    pub(crate) fn close(&self) {
        match self {
            Self::Node { shell, .. } => shell.close(),
            Self::Here { closed, .. } => closed.store(true, Ordering::Relaxed),
        }
    }

    /// Ends what still runs in it, which may wait for the other side.
    pub(crate) fn finish(&self) {
        if let Self::Here { here, .. } = self
            && let Err(error) = here.terminal.kill()
        {
            tracing::debug!(error = %error.message(), "the terminal was not ended");
        }
    }

    /// Runs until the session is over or the other side takes no more. Why it stopped is what the reader reports.
    pub(crate) fn write(&self, given: &Receiver<Input>) {
        for input in given {
            let sent = match (self, input) {
                (Self::Node { shell, .. }, Input::Typed(bytes)) => shell.write(&bytes).is_ok(),
                (Self::Node { shell, .. }, Input::Resized(columns, rows)) => {
                    shell.resize(columns, rows).is_ok()
                }
                (Self::Here { here, .. }, Input::Typed(bytes)) => here
                    .terminal
                    .write(&bytes)
                    .is_ok_and(|taken| taken == bytes.len() as u64),
                (Self::Node { shell, .. }, Input::Break) => {
                    shell.send_break(BREAK).map(drop).unwrap_or_else(unsent);
                    true
                }
                (Self::Here { here, .. }, Input::Break) => {
                    let held = here.terminal.send_break(BREAK.as_millis() as u64);
                    held.unwrap_or_else(unsent);
                    true
                }
                // A serial line has no size, which is no reason to stop typing.
                (Self::Here { here, .. }, Input::Resized(columns, rows)) => {
                    match here.terminal.resize(columns, rows) {
                        Ok(()) => true,
                        Err(error) => error.status != Status::GUATIAO_ERR_GONE,
                    }
                }
            };
            if !sent {
                return;
            }
        }
    }

    /// Hands what the terminal prints to `print`, and what a person should be told to `tell`, until it ends. Answers why
    /// it did.
    pub(crate) fn read(&self, print: impl Fn(&[u8]), tell: impl Fn(String)) -> Over {
        match self {
            Self::Node { node, shell } => loop {
                match shell.next(None) {
                    Ok(Some(ShellEvent::Data(bytes))) => print(&bytes),
                    Ok(Some(ShellEvent::Exit(exit))) => return ending(exit),
                    Ok(Some(ShellEvent::Notice(notice))) => tell(words_of(notice)),
                    Ok(Some(_)) => {}
                    Ok(None) => return Over::new(Ending::Exited, ""),
                    Err(error) => return Over::lost(node, &error),
                }
            },
            Self::Here { here, closed } => {
                let mut buffer = vec![0; CHUNK];
                let look = LOOK.as_millis() as u64;
                let notices = || {
                    for notice in here.terminal.notices().unwrap_or_default() {
                        tell(notice.text);
                    }
                };
                notices();
                let mut closing = false;
                while !closed.load(Ordering::Relaxed) {
                    let read = here.terminal.read(&mut buffer, look);
                    notices();
                    match read {
                        // A console of Windows stays readable after its program ended: closing it brings the last of what it
                        // printed, and then its end.
                        Ok(0) => {
                            if !closing && matches!(here.terminal.exit(), Ok(Some(_))) {
                                closing = true;
                                let _ = here.terminal.kill();
                            }
                        }
                        Ok(taken) => match usize::try_from(taken) {
                            Ok(taken) => print(&buffer[..taken.min(CHUNK)]),
                            Err(_) => {
                                let why = here.terminal.ending().ok().flatten();
                                return match why.map(bohio_api::model::Ending::plain) {
                                    Some(why) if why.why != vocab::ending::EXITED => {
                                        crate::desktop::ending(&why.why, why.text)
                                    }
                                    _ => exited(here.terminal.exit().ok().flatten()),
                                };
                            }
                        },
                        Err(error) => {
                            return Over::new(Ending::Lost, error.message().to_string());
                        }
                    }
                }
                Over::new(Ending::Closed, "")
            }
        }
    }
}

fn unsent(error: impl std::fmt::Display) {
    tracing::warn!(%error, "a Break was not sent");
}

/// What a node has to say, as a person may be shown it.
pub(crate) fn words_of(notice: Notice) -> String {
    let notice = bohio_api::Notice {
        severity: notice.severity,
        code: notice.code,
        text: notice.text,
    };
    notice.plain().text
}

/// How the program in a terminal of this program ended.
fn exited(exit: Option<TerminalExit>) -> Over {
    match exit {
        Some(TerminalExit {
            signal: Some(UNNAMED_SIGNAL),
            ..
        }) => Over::new(Ending::Exited, "the shell was ended by a signal"),
        Some(TerminalExit {
            signal: Some(signal),
            ..
        }) => Over::new(
            Ending::Exited,
            format!("the shell was ended by signal {signal}"),
        ),
        exit => Over {
            ending: Ending::Exited,
            code: exit
                .and_then(|exit| exit.code)
                .and_then(|code| i32::try_from(code).ok()),
            words: String::new(),
        },
    }
}

fn ending(exit: Exit) -> Over {
    match exit {
        Exit {
            timed_out: true, ..
        } => Over::new(Ending::ByNode, "the node ended the shell at its time limit"),
        Exit {
            ended: Some(ended), ..
        } if ended.why != vocab::ending::EXITED => crate::desktop::ending(&ended.why, ended.text),
        Exit { killed: true, .. } => Over::new(Ending::ByNode, "the node ended the shell"),
        Exit {
            signal: Some(signal),
            ..
        } => Over::new(
            Ending::Exited,
            format!("the shell was ended by signal {signal}"),
        ),
        Exit { code, .. } => Over {
            ending: Ending::Exited,
            code,
            words: String::new(),
        },
    }
}
