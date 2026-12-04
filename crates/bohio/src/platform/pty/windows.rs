//! A program on ConPTY, started by this crate (`winproc::start_terminal`).
//!
//! One `CreateProcessW` call attaches the program to the pseudo-console and to its job object, so a
//! process it starts in its first instructions is in the tree too.

#![forbid(unsafe_code)]

use std::io::{self, Write};
use std::sync::{Arc, Mutex};

use super::{DEFAULT_TERM, PtySpec, Terminal, lock, start_directory, variable};
use crate::platform::tree::{self, Tree};
use crate::platform::winproc::{self, Child, Pseudo};
use crate::platform::{Delivery, ProcessExit, Signal, Spec};

/// Observes and ends one program on a terminal and its tree.
pub struct Session {
    pid: u32,
    tree: Tree,
    child: Mutex<Child>,
    console: Pseudo,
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

/// Starts `spec` on a new terminal, in a tree of its own.
pub fn spawn(mut spec: PtySpec) -> io::Result<Terminal> {
    if variable(&spec.env, "TERM").is_none() {
        spec.env
            .set
            .insert("TERM".to_owned(), DEFAULT_TERM.to_owned());
    }
    let cwd = start_directory(spec.cwd.as_ref(), &spec.env, "USERPROFILE");
    let start = Spec {
        program: spec.program,
        args: spec.args,
        raw_args: None,
        cwd,
        env: spec.env,
        stdin: false,
        on_host_death: spec.on_host_death,
        reset_signals: false,
        cgroup: false,
    };
    // The process starts inside the job, so nothing it starts at once is outside it.
    let job = tree::job()?;
    let winproc::StartedTerminal {
        child,
        console,
        output,
        input,
    } = winproc::start_terminal(&start, spec.cols, spec.rows, &job)?;
    Ok(Terminal {
        session: Arc::new(Session {
            pid: child.id(),
            tree: Tree::holding(job),
            child: Mutex::new(child),
            console,
            state: Mutex::new(State {
                exit: None,
                collected: false,
            }),
        }),
        reader: Box::new(output),
        writer: Arc::new(Mutex::new(Box::new(input))),
    })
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
            let exit = tree::exit_of(status);
            state.exit = Some(exit);
            state.collected = true;
            exit
        }))
    }

    /// Ends the whole tree, collects the program and returns how it ended. Repeatable.
    pub fn kill(&self) -> io::Result<ProcessExit> {
        let mut state = lock(&self.state);
        // Collected already or not, closing the job ends what the program left.
        tree::end_tree(&self.tree);
        if !state.collected {
            let status = lock(&self.child).wait()?;
            state.collected = true;
            if state.exit.is_none() {
                state.exit = Some(tree::exit_of(status));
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
        self.console.resize(cols, rows)
    }

    /// Closes the terminal, which ends the output of a pseudo-console that stays readable after
    /// its program has exited. Repeatable.
    pub fn close_terminal(&self) {
        self.console.close();
    }
}

#[cfg(test)]
mod tests {
    use std::os::windows::process::ExitStatusExt;

    use std::sync::mpsc;
    use std::thread;
    use std::time::{Duration, Instant};

    use super::*;

    /// A terminal whose program fills the output pipe and whose output nobody reads.
    fn flooded() -> Terminal {
        let terminal = spawn(PtySpec {
            program: "cmd.exe".into(),
            args: vec![
                "/c".into(),
                "for /L %i in (1,1,500000) do @echo flood-line-%i".into(),
            ],
            cwd: None,
            env: bohio_proto::exec::Env::default(),
            cols: 80,
            rows: 24,
            on_host_death: crate::knobs::HostDeath::default(),
        })
        .expect("a terminal starts");
        // Long enough for the program to have filled the pipe and be blocked writing to it.
        thread::sleep(Duration::from_millis(1500));
        terminal
    }

    /// Runs `work` on a thread and returns how long it took, or panics when it has not returned after `limit`.
    fn within(limit: Duration, what: &str, work: impl FnOnce() + Send + 'static) -> Duration {
        let (done, finished) = mpsc::channel();
        let started = Instant::now();
        thread::spawn(move || {
            work();
            let _ = done.send(());
        });
        finished
            .recv_timeout(limit)
            .unwrap_or_else(|_| panic!("{what} did not return within {limit:?}"));
        started.elapsed()
    }

    #[test]
    fn closing_a_terminal_nobody_reads_returns_and_so_does_dropping_it() {
        let terminal = flooded();
        let session = Arc::clone(&terminal.session);
        let closed = within(Duration::from_secs(20), "close_terminal", move || {
            session.close_terminal();
        });
        let ended = within(Duration::from_secs(20), "kill", {
            let session = Arc::clone(&terminal.session);
            move || {
                session.kill().expect("the tree ends");
            }
        });
        let dropped = within(
            Duration::from_secs(20),
            "dropping the terminal",
            move || {
                drop(terminal);
            },
        );
        eprintln!("close_terminal {closed:?}, kill {ended:?}, drop {dropped:?}");
    }

    #[test]
    fn dropping_a_terminal_nobody_reads_returns_without_a_close() {
        let terminal = flooded();
        within(
            Duration::from_secs(20),
            "dropping the terminal",
            move || {
                drop(terminal);
            },
        );
    }

    #[test]
    fn an_exit_code_with_the_high_bit_set_is_negative() {
        for (raw, code) in [
            (0, 0),
            (3, 3),
            (0xFFFF_FFFF, -1),
            (0xC000_013A, -1_073_741_510),
        ] {
            let exit = tree::exit_of(std::process::ExitStatus::from_raw(raw));
            assert_eq!(exit.code, Some(code), "{raw:#010X}");
        }
    }
}
