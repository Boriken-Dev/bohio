//! A program on ConPTY, through `portable-pty`.
//!
//! `portable-pty` starts the child itself, so it joins its job just after it has started: a process
//! it starts in that instant is outside the tree.

#![forbid(unsafe_code)]

use std::io::{self, Write};
use std::sync::{Arc, Mutex};

use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};

use super::{DEFAULT_TERM, PtySpec, Terminal, lock};
use crate::platform::tree::{self, Tree};
use crate::platform::{Delivery, ProcessExit, Signal};

/// Observes and ends one program on a terminal and its tree.
pub struct Session {
    pid: u32,
    tree: Tree,
    child: Mutex<Box<dyn Child + Send + Sync>>,
    master: Mutex<Option<Box<dyn MasterPty + Send>>>,
    state: Mutex<State>,
}

struct State {
    /// Set once the program is known to have exited.
    exit: Option<ProcessExit>,
    /// Whether the child has been waited for, after which its id may be another process's.
    collected: bool,
}

impl core::fmt::Debug for Session {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Session")
            .field("pid", &self.pid)
            .finish_non_exhaustive()
    }
}

/// An error from `portable-pty`, keeping the kind of the operating system's error it holds.
fn io_error(error: &(dyn std::error::Error + 'static)) -> io::Error {
    let mut kind = io::ErrorKind::Other;
    let mut cause = Some(error);
    while let Some(current) = cause {
        if let Some(found) = current.downcast_ref::<io::Error>() {
            kind = found.kind();
            break;
        }
        cause = current.source();
    }
    io::Error::new(kind, error.to_string())
}

fn size(cols: u16, rows: u16) -> PtySize {
    PtySize {
        rows,
        cols,
        pixel_width: 0,
        pixel_height: 0,
    }
}

/// Starts `spec` on a new terminal, in a tree of its own.
pub fn spawn(spec: PtySpec) -> io::Result<Terminal> {
    let pair = native_pty_system()
        .openpty(size(spec.cols, spec.rows))
        .map_err(|error| io_error(&*error))?;
    let mut command = CommandBuilder::new(&spec.program);
    command.args(&spec.args);
    if spec.env.clear {
        command.env_clear();
    }
    for (name, value) in &spec.env.set {
        command.env(name, value);
    }
    for name in &spec.env.remove {
        command.env_remove(name);
    }
    if command.get_env("TERM").is_none() {
        command.env("TERM", DEFAULT_TERM);
    }
    if let Some(cwd) = &spec.cwd {
        command.cwd(cwd);
    }
    let mut child = pair
        .slave
        .spawn_command(command)
        .map_err(|error| io_error(&*error))?;
    let pid = child
        .process_id()
        .ok_or_else(|| io::Error::other("the terminal's process has no id"))?;

    let contained = child
        .as_raw_handle()
        .ok_or_else(|| io::Error::other("the terminal's process has no handle"))
        .and_then(|handle| tree::contain_handle(handle as isize));
    let tree = match contained {
        Ok(tree) => tree,
        Err(error) => {
            // Nothing can end this tree later, so end the child now.
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
    };

    // The child owns the slave now; holding it here would keep the terminal open past its exit.
    drop(pair.slave);
    let reader = pair
        .master
        .try_clone_reader()
        .map_err(|error| io_error(&*error))?;
    let writer = pair
        .master
        .take_writer()
        .map_err(|error| io_error(&*error))?;
    Ok(Terminal {
        session: Arc::new(Session {
            pid,
            tree,
            child: Mutex::new(child),
            master: Mutex::new(Some(pair.master)),
            state: Mutex::new(State {
                exit: None,
                collected: false,
            }),
        }),
        reader,
        writer: Arc::new(Mutex::new(writer)),
    })
}

fn exit_of(status: &portable_pty::ExitStatus) -> ProcessExit {
    match status.signal() {
        Some(name) => ProcessExit {
            code: None,
            signal: Some(signal_number(name)),
        },
        // `portable-pty` keeps Windows' unsigned exit code; it is reported as the signed 32-bit
        // value the standard library gives (`0xFFFFFFFF` is -1).
        None => ProcessExit {
            code: Some(status.exit_code().cast_signed()),
            signal: None,
        },
    }
}

/// `portable-pty` reports a signal by name.
fn signal_number(name: &str) -> i32 {
    match name.trim_start_matches("SIG").to_ascii_uppercase().as_str() {
        "HUP" | "HANGUP" => 1,
        "INT" | "INTERRUPT" => 2,
        "QUIT" => 3,
        "ABRT" | "ABORTED" => 6,
        "KILL" | "KILLED" => 9,
        "SEGV" | "SEGMENTATION FAULT" => 11,
        "PIPE" | "BROKEN PIPE" => 13,
        "TERM" | "TERMINATED" => 15,
        _ => -1,
    }
}

impl Session {
    /// The shell's process id.
    pub fn id(&self) -> u32 {
        self.pid
    }

    /// How the program ended, or `None` while it runs.
    pub fn try_wait(&self) -> io::Result<Option<ProcessExit>> {
        let mut state = lock(&self.state);
        if let Some(exit) = state.exit {
            return Ok(Some(exit));
        }
        let status = lock(&self.child).try_wait()?;
        Ok(status.map(|status| {
            let exit = exit_of(&status);
            state.exit = Some(exit);
            state.collected = true;
            exit
        }))
    }

    /// Ends the whole tree, collects the program and returns how it ended. Repeatable.
    pub fn kill(&self) -> io::Result<ProcessExit> {
        let mut state = lock(&self.state);
        if state.collected {
            // Collected already: closing the job still ends what the program left.
            tree::end_tree(&self.tree);
        } else {
            tree::end_tree(&self.tree);
            let status = lock(&self.child).wait()?;
            state.collected = true;
            if state.exit.is_none() {
                state.exit = Some(exit_of(&status));
            }
        }
        state
            .exit
            .ok_or_else(|| io::Error::other("the program has no exit status"))
    }

    /// Delivers `signal` to the program on its terminal. `kill` ends the tree. On Windows `terminate` ends the tree,
    /// `interrupt` types Ctrl-C (`0x03`) at the terminal, through `typed`, and every other signal is not delivered.
    pub fn signal(&self, signal: Signal, typed: &Mutex<Box<dyn Write + Send>>) -> Delivery {
        if signal == Signal::Kill {
            return match self.kill() {
                Ok(_) => Delivery::tree_ended(None),
                Err(_) => Delivery::refused("the program could not be ended"),
            };
        }
        match signal {
            Signal::Terminate => match self.kill() {
                Ok(_) => Delivery::tree_ended(Some(
                    "Windows has no SIGTERM: the program's tree was ended",
                )),
                Err(_) => Delivery::refused("the program could not be ended"),
            },
            Signal::Interrupt => {
                if lock(&self.state).collected {
                    return Delivery::refused("the program has ended");
                }
                let mut writer = lock(typed);
                match writer.write_all(&[0x03]).and_then(|()| writer.flush()) {
                    Ok(()) => Delivery::done(),
                    Err(_) => Delivery::refused("the terminal is closed"),
                }
            }
            _ => Delivery::refused("Windows has no such signal"),
        }
    }

    /// Tells the terminal its size changed.
    pub fn resize(&self, cols: u16, rows: u16) -> io::Result<()> {
        match lock(&self.master).as_ref() {
            Some(master) => master
                .resize(size(cols, rows))
                .map_err(|error| io_error(&*error)),
            None => Err(io::Error::other("the terminal is closed")),
        }
    }

    /// Closes the terminal, which ends the output of a pseudo-console that stays readable after
    /// its program has exited. Repeatable.
    pub fn close_terminal(&self) {
        drop(lock(&self.master).take());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_exit_code_with_the_high_bit_set_is_negative() {
        for (raw, code) in [
            (0, 0),
            (3, 3),
            (0xFFFF_FFFF, -1),
            (0xC000_013A, -1_073_741_510),
        ] {
            let exit = exit_of(&portable_pty::ExitStatus::with_exit_code(raw));
            assert_eq!(exit.code, Some(code), "{raw:#010X}");
        }
    }
}
