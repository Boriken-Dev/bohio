//! A program on a pty (Unix), started by this crate.
//!
//! The master and the slave are opened close-on-exec, and the child gets the slave as its three
//! standard streams (which `exec` keeps open) and as its controlling terminal between the fork and
//! the exec. No descriptor of the terminal is ever inheritable, so a program another thread starts
//! at any instant holds none of another peer's terminal. The program leads a session of its own,
//! which a guardian ends if this process dies.

#![forbid(unsafe_code)]

use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::OwnedFd;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};

use rustix::fs::{Mode, OFlags};
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
use rustix::termios::{Winsize, tcsetwinsize};

use super::{DEFAULT_TERM, PtySpec, Terminal, lock, start_directory, variable};
use crate::platform::guard;
use crate::platform::tree;
use crate::platform::{Delivery, ProcessExit, Signal};

/// Observes and ends one program on a terminal and its tree.
pub struct Session {
    pid: u32,
    child: Mutex<Child>,
    master: Mutex<Option<OwnedFd>>,
    state: Mutex<State>,
    /// The guardian that ends the tree if this process dies, until the program is collected.
    watch: Mutex<Option<guard::Watch>>,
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

fn winsize(cols: u16, rows: u16) -> Winsize {
    Winsize {
        ws_row: rows,
        ws_col: cols,
        ws_xpixel: 0,
        ws_ypixel: 0,
    }
}

/// What `openpt` takes to make the master close-on-exec; the other systems (macOS) have no such flag.
#[cfg(any(
    target_os = "linux",
    target_os = "android",
    target_os = "freebsd",
    target_os = "netbsd"
))]
const ATOMIC_CLOEXEC: OpenptFlags = OpenptFlags::CLOEXEC;
#[cfg(not(any(
    target_os = "linux",
    target_os = "android",
    target_os = "freebsd",
    target_os = "netbsd"
)))]
const ATOMIC_CLOEXEC: OpenptFlags = OpenptFlags::empty();

/// A new master, close-on-exec; where the flag is not atomic the descriptor is so only from the second call.
fn open_master() -> io::Result<OwnedFd> {
    let master = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY | ATOMIC_CLOEXEC)?;
    rustix::io::fcntl_setfd(&master, rustix::io::FdFlags::CLOEXEC)?;
    Ok(master)
}

/// The master of a new pty and its slave, both close-on-exec.
fn open_pty(cols: u16, rows: u16) -> io::Result<(OwnedFd, OwnedFd)> {
    let master = open_master()?;
    grantpt(&master)?;
    unlockpt(&master)?;
    let name = ptsname(&master, Vec::new())?;
    let slave = rustix::fs::open(
        name.as_c_str(),
        OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    tcsetwinsize(&master, winsize(cols, rows))?;
    Ok((master, slave))
}

/// Reads the master, where a pty whose every slave is closed reads as an error (`EIO`) and not as the end.
struct MasterReader(File);

impl Read for MasterReader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match self.0.read(buffer) {
            Err(error) if error.raw_os_error() == Some(rustix::io::Errno::IO.raw_os_error()) => {
                Ok(0)
            }
            other => other,
        }
    }
}

/// Starts `spec` on a new terminal, in a tree of its own.
pub fn spawn(spec: PtySpec) -> io::Result<Terminal> {
    let (master, slave) = open_pty(spec.cols, spec.rows)?;
    let mut command = Command::new(&spec.program);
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
    if variable(&spec.env, "TERM").is_none() {
        command.env("TERM", DEFAULT_TERM);
    }
    if let Some(cwd) = start_directory(spec.cwd.as_ref(), &spec.env, "HOME") {
        command.current_dir(cwd);
    }
    command
        .stdin(Stdio::from(slave.try_clone()?))
        .stdout(Stdio::from(slave.try_clone()?))
        .stderr(Stdio::from(slave));
    guard::reset_signals(&mut command);
    guard::own_terminal(&mut command);
    let mut child = command.spawn()?;
    // The child owns the slave now; holding it here would keep the terminal open past its exit.
    drop(command);
    let pid = child.id();

    let watch = match guard::watch_session(pid, spec.on_host_death) {
        Ok(watch) => watch,
        Err(error) => {
            // Nothing would end this tree if the host died, so end the child now.
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
    };
    let reader = File::from(master.try_clone()?);
    let writer = File::from(master.try_clone()?);
    Ok(Terminal {
        session: Arc::new(Session {
            pid,
            child: Mutex::new(child),
            master: Mutex::new(Some(master)),
            state: Mutex::new(State {
                exit: None,
                collected: false,
            }),
            watch: Mutex::new(watch),
        }),
        reader: Box::new(MasterReader(reader)),
        writer: Arc::new(Mutex::new(Box::new(writer))),
    })
}

impl Session {
    /// The shell's process id.
    pub fn id(&self) -> u32 {
        self.pid
    }

    /// How the program ended, or `None` while it runs. An ended program stays uncollected until
    /// [`Session::kill`] so its group can still be signalled.
    pub fn try_wait(&self) -> io::Result<Option<ProcessExit>> {
        let mut state = lock(&self.state);
        if let Some(exit) = state.exit {
            return Ok(Some(exit));
        }
        let exit = tree::poll_id(self.pid)?;
        state.exit = exit;
        Ok(exit)
    }

    /// Ends the whole tree, collects the program and returns how it ended. Repeatable.
    pub fn kill(&self) -> io::Result<ProcessExit> {
        let mut state = lock(&self.state);
        if !state.collected {
            tree::end_group(self.pid);
            let status = lock(&self.child).wait()?;
            state.collected = true;
            // The session id may be another process's from now on: its guardian must not act.
            if let Some(watch) = lock(&self.watch).take() {
                watch.retire();
            }
            if state.exit.is_none() {
                state.exit = Some(tree::exit_of(status));
            }
        }
        state
            .exit
            .ok_or_else(|| io::Error::other("the program has no exit status"))
    }

    /// Delivers `signal` to the program on its terminal. `kill` ends the tree; any other signal goes to the
    /// program's process group.
    pub fn signal(&self, signal: Signal, _typed: &Mutex<Box<dyn Write + Send>>) -> Delivery {
        if signal == Signal::Kill {
            return match self.kill() {
                Ok(_) => Delivery::tree_ended(None),
                Err(_) => Delivery::refused("the program could not be ended"),
            };
        }
        if lock(&self.state).collected {
            return Delivery::refused("the program has ended");
        }
        if tree::send_group(self.pid, signal) {
            Delivery::done()
        } else {
            Delivery::refused("no process is left to receive it")
        }
    }

    /// Tells the terminal its size changed.
    pub fn resize(&self, cols: u16, rows: u16) -> io::Result<()> {
        match lock(&self.master).as_ref() {
            Some(master) => Ok(tcsetwinsize(master, winsize(cols, rows))?),
            None => Err(io::Error::other("the terminal is closed")),
        }
    }

    /// Closes the terminal. Repeatable.
    pub fn close_terminal(&self) {
        drop(lock(&self.master).take());
    }
}

#[cfg(test)]
mod close_on_exec_tests {
    use super::*;

    #[test]
    fn the_master_and_the_slave_are_close_on_exec() {
        let (master, slave) = open_pty(80, 24).expect("a pty");
        for end in [&master, &slave] {
            let flags = rustix::io::fcntl_getfd(end).expect("flags");
            assert!(flags.contains(rustix::io::FdFlags::CLOEXEC));
        }
    }
}
