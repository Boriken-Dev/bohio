//! A terminal's descriptors are never inherited by a program another thread starts while shells open.
//!
//! The node here runs in this process, so a program this test starts with `std::process::Command`
//! stands for any program started by another peer's exec: it holds every inheritable descriptor
//! this process has at that instant, and a terminal's master or slave that is not close-on-exec
//! from the moment it exists would show among them.

#![cfg(target_os = "linux")]
#![forbid(unsafe_code)]

mod support;

use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

use bohio::config::ShellConfig;
use bohio::{Grant, Permission};
use bohio_client::Error;
use bohio_client::shell::Shell;
use bohio_proto::ErrorCode;
use bohio_proto::shell::{Request, ShellKind};
use support::Link;

/// Programs each starting thread starts.
const ROUNDS: usize = 500;
const OPENERS: usize = 4;
const STARTERS: usize = 4;

/// Sets the flag when dropped, so openers stop even if the test body panics.
struct StopOnDrop<'a>(&'a AtomicBool);

impl Drop for StopOnDrop<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

/// The terminals among the descriptors a program started now would hold, as `5 -> /dev/ptmx`.
fn terminals_held_by_a_new_program() -> Vec<String> {
    let output = Command::new("ls")
        .args(["-l", "/proc/self/fd"])
        .stdin(Stdio::null())
        .output()
        .expect("ls runs");
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| line.contains("/dev/ptmx") || line.contains("/dev/pts/"))
        .filter_map(|line| {
            let (before, target) = line.split_once(" -> ")?;
            let descriptor = before.rsplit(' ').next()?;
            Some(format!("{descriptor} -> {target}"))
        })
        .collect()
}

#[test]
fn a_program_started_while_shells_open_holds_no_terminal() {
    // What this process was itself started with is every program's too, and says nothing about the node: WSL hands terminals on.
    let given = terminals_held_by_a_new_program();
    let link = Link::shells(Grant::allowing([Permission::Shell]), ShellConfig::default());
    let stop = AtomicBool::new(false);
    let opened = AtomicUsize::new(0);
    let leaks = Mutex::new(Vec::new());
    thread::scope(|scope| {
        for _ in 0..OPENERS {
            scope.spawn(|| {
                while !stop.load(Ordering::Acquire) {
                    let started = Shell::start(
                        &link,
                        &Request::kind(ShellKind::Sh),
                        Some(Duration::from_secs(40)),
                    );
                    let shell = match started {
                        Ok(shell) => shell,
                        // A closed shell holds its place until its program has ended, so on a busy machine these
                        // threads can fill every place with shells that are still ending.
                        Err(Error::Remote(body)) if body.code == ErrorCode::Busy => {
                            thread::sleep(Duration::from_millis(5));
                            continue;
                        }
                        Err(error) => panic!("the shell starts: {error:?}"),
                    };
                    opened.fetch_add(1, Ordering::Relaxed);
                    drop(shell);
                }
            });
        }
        let _stop = StopOnDrop(&stop);
        let starters: Vec<_> = (0..STARTERS)
            .map(|_| {
                scope.spawn(|| {
                    for round in 0..ROUNDS {
                        let mut held = terminals_held_by_a_new_program();
                        held.retain(|terminal| !given.contains(terminal));
                        if !held.is_empty() {
                            leaks.lock().unwrap().push((round, held));
                        }
                    }
                })
            })
            .collect();
        for starter in starters {
            starter.join().expect("a starting thread finishes");
        }
    });
    let leaks = leaks.into_inner().unwrap();
    eprintln!(
        "{} programs started, {} shells opened meanwhile, {} programs held a terminal",
        ROUNDS * STARTERS,
        opened.load(Ordering::Relaxed),
        leaks.len()
    );
    assert!(
        opened.load(Ordering::Relaxed) > ROUNDS / 10,
        "too few shells opened for the test to mean anything"
    );
    assert!(
        leaks.is_empty(),
        "a started program held a terminal: {leaks:?}"
    );
}
