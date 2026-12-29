//! Running a program with secrets handed to it, and its output masked.

use core::sync::atomic::{AtomicBool, Ordering};
use core::time::Duration;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Instant;

use guacara_api::guatiao::{Secret, Wipe};
use guacara_api::{Caller, Outcome, Reference};
use process_wrap::std::{ChildWrapper, CommandWrap, KillOnDrop};

use super::mask::{MIN_MASKED, Patterns};
use crate::{Error, Guacara, field_of};

/// Where a resolved value goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// The environment variable of this name, in the program's environment only.
    Env(String),
    /// The program's standard input, closed after the value.
    Stdin,
    /// A new file only its owner can read, in a private directory; its path is the value of the environment
    /// variable of this name. The file is removed when the program ends.
    File(String),
}

/// A secret to resolve, and where it goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    /// Where the value goes.
    pub target: Target,
    /// The secret.
    pub reference: Reference,
}

/// A binding that did not give a value.
#[derive(Debug)]
#[non_exhaustive]
pub enum ResolveError {
    /// The bindings are not usable together: the message names a variable or says what is wrong, never a value.
    Invalid(String),
    /// The instance answered something other than done.
    NotDone {
        /// The reference that was asked.
        reference: Reference,
        /// How the instance answered.
        outcome: Outcome,
        /// Why, as the provider said.
        why: Option<String>,
        /// Whether a person is needed.
        needs_person: bool,
    },
    /// The library could not ask: an unknown instance, a field that is not there, a fault.
    Failed {
        /// The reference that was asked.
        reference: Reference,
        /// What went wrong.
        error: Box<Error>,
    },
}

/// The values of a set of bindings, in wiped memory.
#[derive(Debug, Default)]
pub struct Resolved {
    env: Vec<(String, Secret<String>)>,
    stdin: Option<Secret<String>>,
    files: Vec<(String, Secret<String>)>,
}

impl Resolved {
    /// How many values are shorter than [`MIN_MASKED`] bytes and so are not masked.
    #[must_use]
    pub fn short_values(&self) -> usize {
        self.values().filter(|v| v.len() < MIN_MASKED).count()
    }

    fn values(&self) -> impl Iterator<Item = &[u8]> {
        self.env
            .iter()
            .map(|(_, v)| v)
            .chain(self.stdin.iter())
            .chain(self.files.iter().map(|(_, v)| v))
            .map(|v| v.expose().as_bytes())
    }
}

/// A valid environment variable name for a binding: not empty, no `=` and no NUL.
fn valid_name(name: &str) -> bool {
    !name.is_empty() && !name.contains(['=', '\0'])
}

/// Resolves each binding through `guacara`, with the rules of [`Guacara::resolve`], and stops at the first that is
/// not done.
///
/// # Errors
///
/// [`ResolveError`] naming the reference that did not give a value; never a value.
pub fn resolve(
    guacara: &Guacara,
    bindings: &[Binding],
    caller: &Caller,
) -> Result<Resolved, ResolveError> {
    resolve_with(bindings, |reference| {
        let failed = |error| ResolveError::Failed {
            reference: reference.clone(),
            error: Box::new(error),
        };
        let read = guacara.resolve(reference, caller).map_err(failed)?;
        value_of(&read, reference)
    })
}

/// The value `reference` names in what a read answered.
pub(crate) fn value_of(
    read: &guacara_api::Read,
    reference: &Reference,
) -> Result<Secret<String>, ResolveError> {
    if !read.outcome.is_done() {
        return Err(ResolveError::NotDone {
            reference: reference.clone(),
            outcome: read.outcome.clone(),
            why: read.why.clone(),
            needs_person: read.needs_person,
        });
    }
    match field_of(read, reference) {
        Ok(field) => Ok(field.value.clone()),
        Err(error) => Err(ResolveError::Failed {
            reference: reference.clone(),
            error: Box::new(error),
        }),
    }
}

/// [`resolve`] with the values `value` gives.
pub(crate) fn resolve_with(
    bindings: &[Binding],
    value: impl Fn(&Reference) -> Result<Secret<String>, ResolveError>,
) -> Result<Resolved, ResolveError> {
    let mut seen: Vec<&str> = Vec::new();
    let mut stdin = false;
    for binding in bindings {
        match &binding.target {
            Target::Env(name) | Target::File(name) => {
                if !valid_name(name) {
                    return Err(ResolveError::Invalid(
                        "a variable name is empty or has `=` in it".to_owned(),
                    ));
                }
                if seen.contains(&name.as_str()) {
                    return Err(ResolveError::Invalid(format!(
                        "the variable {name} is given twice"
                    )));
                }
                seen.push(name);
            }
            Target::Stdin => {
                if stdin {
                    return Err(ResolveError::Invalid(
                        "standard input is given twice".to_owned(),
                    ));
                }
                stdin = true;
            }
        }
    }
    let mut resolved = Resolved::default();
    for binding in bindings {
        let value = value(&binding.reference)?;
        match &binding.target {
            Target::Env(name) => resolved.env.push((name.clone(), value)),
            Target::Stdin => resolved.stdin = Some(value),
            Target::File(name) => resolved.files.push((name.clone(), value)),
        }
    }
    Ok(resolved)
}

/// The program to run and how.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Program {
    /// The program, found on the calling process's `PATH`.
    pub program: String,
    /// Its arguments.
    pub args: Vec<String>,
    /// End the program and everything it started after this long.
    pub timeout: Option<Duration>,
    /// Replace every value that was handed over, in what the program writes, with `****`.
    pub mask: bool,
    /// Give the program this process's own standard input, unless a value goes to it. Off, it reads nothing.
    pub inherit_stdin: bool,
    /// On Windows, keep the system from looking in the current directory for what the program itself starts by a bare
    /// name (`NoDefaultCurrentDirectoryInExePath`). Elsewhere nothing looks there.
    pub not_from_current_dir: bool,
}

impl Program {
    /// Runs `program` with `args`, masking its output, with no time limit and no standard input.
    #[must_use]
    pub fn new(program: impl Into<String>, args: Vec<String>) -> Self {
        Self {
            program: program.into(),
            args,
            timeout: None,
            mask: true,
            inherit_stdin: false,
            not_from_current_dir: false,
        }
    }
}

/// Which of the program's outputs a chunk is from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stream {
    /// Standard output.
    Out,
    /// Standard error.
    Err,
}

/// How a program ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Ended {
    /// It ended by itself with this status: its exit code, or 128 plus the signal that ended it on Unix. A code a
    /// status byte cannot hold is as the system gave it.
    Exited(i32),
    /// The time limit passed, and the program and what it started were ended.
    TimedOut,
    /// The caller's flag was raised, and the program and what it started were ended.
    Interrupted,
    /// The sink asked to stop, and the program and what it started were ended.
    Stopped,
}

/// Why a program was not run to its end; never holds a value.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum LaunchError {
    /// The private directory or a file in it could not be made.
    Scratch,
    /// The program could not be started: the message says which kind of failure.
    Start(String),
    /// Waiting for the program failed.
    Wait,
}

impl core::fmt::Display for LaunchError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Scratch => f.write_str("the private directory for the files could not be made"),
            Self::Start(why) => write!(f, "the program could not be started: {why}"),
            Self::Wait => f.write_str("waiting for the program failed"),
        }
    }
}

impl core::error::Error for LaunchError {}

const POLL: Duration = Duration::from_millis(10);
/// How long the output of a program that was ended is still collected.
const DRAIN: Duration = Duration::from_secs(2);

/// A private directory that is removed, with what is in it, when it is dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Result<Self, LaunchError> {
        let mut random = [0_u8; 16];
        getrandom::fill(&mut random).map_err(|_| LaunchError::Scratch)?;
        let name: String = random.iter().map(|b| format!("{b:02x}")).collect();
        let path = std::env::temp_dir().join(format!("guacara-{name}"));
        #[allow(unused_mut)]
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&path).map_err(|_| LaunchError::Scratch)?;
        Ok(Self(path))
    }

    fn write(&self, index: usize, value: &Secret<String>) -> Result<PathBuf, LaunchError> {
        let path = self.0.join(format!("secret-{index}"));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&path).map_err(|_| LaunchError::Scratch)?;
        file.write_all(value.expose().as_bytes())
            .map_err(|_| LaunchError::Scratch)?;
        Ok(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Runs `program` with the resolved values: environment variables, standard input and files as `resolved` holds
/// them, over the calling process's own environment. Its standard output and standard error are given to `sink`,
/// masked when `program.mask` is on, as they arrive; `sink` answers whether to go on (`false` ends the program).
///
/// The program and everything it started are ended when the time limit passes, when `interrupt` is raised or when
/// `sink` asks. The files are removed when this returns. A hard kill of this process leaves them, readable by their
/// owner only.
///
/// # Errors
///
/// [`LaunchError`] when the program did not start; the program having failed is [`Ended::Exited`].
pub fn launch(
    program: &Program,
    resolved: Resolved,
    interrupt: &AtomicBool,
    sink: &mut dyn FnMut(Stream, &[u8]) -> bool,
) -> Result<Ended, LaunchError> {
    let patterns = if program.mask {
        Patterns::new(resolved.values())
    } else {
        Patterns::new([])
    };
    let mut command = Command::new(&program.program);
    command
        .args(&program.args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command.stdin(if resolved.stdin.is_some() {
        Stdio::piped()
    } else if program.inherit_stdin {
        Stdio::inherit()
    } else {
        Stdio::null()
    });
    if cfg!(windows) && program.not_from_current_dir {
        command.env("NoDefaultCurrentDirectoryInExePath", "1");
    }
    for (name, value) in &resolved.env {
        command.env(name, value.expose());
    }
    let scratch = if resolved.files.is_empty() {
        None
    } else {
        let scratch = Scratch::new()?;
        for (index, (name, value)) in resolved.files.iter().enumerate() {
            command.env(name, scratch.write(index, value)?);
        }
        Some(scratch)
    };
    let mut command = CommandWrap::from(command);
    command.wrap(KillOnDrop);
    #[cfg(windows)]
    {
        // CREATE_NO_WINDOW
        command.wrap(process_wrap::std::CreationFlags(0x0800_0000));
        command.wrap(process_wrap::std::JobObject);
    }
    #[cfg(unix)]
    command.wrap(process_wrap::std::ProcessGroup::leader());
    let mut child = command
        .spawn()
        .map_err(|error| LaunchError::Start(start_failure(error.kind())))?;

    if let (Some(value), Some(mut pipe)) = (resolved.stdin.as_ref(), child.stdin().take()) {
        let mut bytes = value.expose().clone().into_bytes();
        thread::spawn(move || {
            let _ = pipe.write_all(&bytes);
            bytes.wipe();
        });
    }

    let (send, receive) = mpsc::channel::<(Stream, Vec<u8>)>();
    if let Some(pipe) = child.stdout().take() {
        pump(pipe, Stream::Out, &patterns, send.clone());
    }
    if let Some(pipe) = child.stderr().take() {
        pump(pipe, Stream::Err, &patterns, send.clone());
    }
    drop(send);

    let started = Instant::now();
    let mut status: Option<Ended> = None;
    let mut forced_at: Option<Instant> = None;
    let mut drained = false;
    loop {
        match receive.recv_timeout(POLL) {
            Ok((stream, mut chunk)) => {
                if forced_at.is_none() && !sink(stream, &chunk) {
                    end(&mut *child)?;
                    status = Some(Ended::Stopped);
                    forced_at = Some(Instant::now());
                }
                chunk.wipe();
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => drained = true,
        }
        if forced_at.is_none() {
            if status.is_none() {
                match child.try_wait() {
                    Ok(Some(done)) => status = Some(Ended::Exited(code_of(done))),
                    Ok(None) => {}
                    Err(_) => return Err(LaunchError::Wait),
                }
            }
            let why = if interrupt.load(Ordering::SeqCst) {
                Some(Ended::Interrupted)
            } else if program.timeout.is_some_and(|t| started.elapsed() >= t) {
                Some(Ended::TimedOut)
            } else {
                None
            };
            // A program that has ended by itself is only waited on while something it started holds its output.
            if let Some(why) = why.filter(|_| status.is_none() || !drained) {
                end(&mut *child)?;
                status = Some(why);
                forced_at = Some(Instant::now());
            }
        }
        if drained && status.is_some() {
            break;
        }
        if forced_at.is_some_and(|at| at.elapsed() >= DRAIN) {
            break;
        }
    }
    drop(scratch);
    Ok(status.unwrap_or(Ended::Exited(0)))
}

/// Ends the program and everything it started, and waits for it.
fn end(child: &mut dyn ChildWrapper) -> Result<(), LaunchError> {
    let _ = child.start_kill();
    child.wait().map(|_| ()).map_err(|_| LaunchError::Wait)
}
/// A line that says what went wrong starting a program, in words that quote nothing.
fn start_failure(kind: std::io::ErrorKind) -> String {
    match kind {
        std::io::ErrorKind::NotFound => "no such program on the PATH".to_owned(),
        std::io::ErrorKind::PermissionDenied => "permission denied".to_owned(),
        other => other.to_string(),
    }
}

/// The status a program ended with: its code, or 128 plus the signal that ended it.
fn code_of(status: std::process::ExitStatus) -> i32 {
    #[cfg(unix)]
    if let Some(signal) = std::os::unix::process::ExitStatusExt::signal(&status) {
        return 128 + signal;
    }
    status.code().unwrap_or(1)
}

/// Reads one of the program's outputs to its end, masks it, and sends it on in chunks.
fn pump<R: Read + Send + 'static>(
    mut pipe: R,
    stream: Stream,
    patterns: &Patterns,
    send: mpsc::Sender<(Stream, Vec<u8>)>,
) {
    let mut masker = patterns.masker();
    thread::spawn(move || {
        let mut chunk = [0_u8; 4096];
        while let Ok(n) = pipe.read(&mut chunk) {
            if n == 0 {
                break;
            }
            let out = masker.push(&chunk[..n]);
            if !out.is_empty() && send.send((stream, out)).is_err() {
                break;
            }
        }
        let rest = masker.finish();
        if !rest.is_empty() {
            let _ = send.send((stream, rest));
        }
        chunk.fill(0);
    });
}
