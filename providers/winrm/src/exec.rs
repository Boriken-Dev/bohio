// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Programs on the server. Each has a shell and a runspace of its own, in which a script starts the program and carries
//! its streams as byte arrays: what PowerShell's own output would turn into text does not pass through it.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use bohio_api::guatiao::Status;
use bohio_api::guatiao::library::ProviderError;
use bohio_api::model::{ExecStart, SourceInfo, TerminalExit, UNNAMED_SIGNAL};
use bohio_api::{Process, unavailable, vocab};
use psrp_rs::{
    Command, HostInfo, NoInteractionHost, Pipeline, PipelineEvent, PipelineHandle, PsValue,
    RunspacePool,
};
use tokio::sync::mpsc::{self, error::TrySendError};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use crate::client::{Client, lock};
use crate::errors::Failure;
use crate::link::{Finish, Link, Outcome, Pieces};
use crate::quote;
use crate::session::{self, Cause};
use crate::shell::Shell;

const SCRIPT: &str = include_str!("exec.ps1");
/// How long the script is given to end a program it was told to end, before the pipeline itself is stopped.
const KILL_GRACE: Duration = Duration::from_secs(3);

pub(crate) fn describe() -> SourceInfo {
    use vocab::exec as word;
    SourceInfo::new(
        crate::ID,
        &[
            word::START,
            word::STDIN,
            word::STDERR,
            word::SHELL,
            word::CWD,
            word::ENV,
            word::LISTED,
            word::KILL_TREE,
            word::EXIT_STATUS,
        ],
        &[word::SIGNALS],
    )
}

fn refuse(status: Status, why: impl AsRef<str>) -> ProviderError {
    ProviderError::new(status, why.as_ref())
}

/// The program to start and its argument string.
fn program(request: &ExecStart) -> Result<(String, String), String> {
    let (program, arguments) = match (&request.shell, &request.script) {
        (Some(kind), Some(script)) => match kind.as_str() {
            "powershell" | "pwsh" => {
                let words =
                    ["-NoProfile", "-NonInteractive", "-Command", script].map(str::to_owned);
                (kind.clone(), quote::line(&words))
            }
            // `cmd` reads its own line, not by the rules of `quote`: `/s` takes off the outer quotes and no others.
            "cmd" => ("cmd.exe".to_owned(), format!("/d /s /c \"{script}\"")),
            other => {
                return Err(format!(
                    "a winrm source runs the shell kinds powershell, pwsh and cmd, not `{other}`"
                ));
            }
        },
        (None, None) => match request.argv.split_first() {
            Some((program, rest)) if !program.is_empty() => (program.clone(), quote::line(rest)),
            _ => return Err("the program is empty".to_owned()),
        },
        _ => return Err("a script needs a shell kind and a shell kind needs a script".to_owned()),
    };
    if program.contains('\0') || arguments.contains('\0') {
        return Err("a word of the command holds a NUL".to_owned());
    }
    Ok((program, arguments))
}

/// The pipeline that runs `request`: every value is a parameter of the script, none is part of its text.
fn pipeline(request: &ExecStart, piece: usize) -> Result<Pipeline, String> {
    let (program, arguments) = program(request)?;
    let cwd = request.cwd.as_deref().unwrap_or("");
    if cwd.contains('\0') {
        return Err("the working directory holds a NUL".to_owned());
    }
    let mut names = Vec::new();
    let mut values = Vec::new();
    for change in &request.env {
        if change.name.is_empty() || change.name.contains(['=', '\0']) {
            return Err(format!("`{}` is not a variable name", change.name));
        }
        if change
            .value
            .as_ref()
            .is_some_and(|value| value.contains('\0'))
        {
            return Err("a variable's value holds a NUL".to_owned());
        }
        names.push(PsValue::String(change.name.clone()));
        values.push(change.value.clone().map_or(PsValue::Null, PsValue::String));
    }
    let command = Command::script(SCRIPT)
        .with_parameter("Program", PsValue::String(program))
        .with_parameter("Arguments", PsValue::String(arguments))
        .with_parameter("Directory", PsValue::String(cwd.to_owned()))
        .with_parameter("Clear", PsValue::Bool(request.clear_env))
        .with_parameter("Names", PsValue::List(names))
        .with_parameter("Values", PsValue::List(values))
        .with_parameter(
            "Size",
            PsValue::I32(i32::try_from(piece).unwrap_or(i32::MAX)),
        )
        .with_parameter("Feed", PsValue::Bool(request.stdin));
    Ok(Pipeline::empty()
        .add_command(command)
        .with_input(request.stdin))
}

/// What a hashtable the script wrote holds under `key`.
fn entry<'a>(value: &'a PsValue, key: &str) -> Option<&'a PsValue> {
    match value {
        PsValue::Dict(entries) => entries
            .iter()
            .find(|(name, _)| name.as_str() == Some(key))
            .map(|(_, value)| value),
        PsValue::Object(object) => object.get("_value").and_then(|value| entry(value, key)),
        _ => None,
    }
}

fn number(value: &PsValue) -> Option<i64> {
    match value {
        PsValue::Object(object) => object.get("_value").and_then(number),
        plain => plain.as_i64(),
    }
}

fn bytes(value: &PsValue) -> Option<&[u8]> {
    match value {
        PsValue::Bytes(bytes) => Some(bytes),
        PsValue::Object(object) => object.get("_value").and_then(bytes),
        _ => None,
    }
}

/// Why the program could not be started, from the system's error number.
fn not_started(native: i64, message: &str) -> ProviderError {
    let status = match native {
        // No such file, no such path, no such directory.
        2 | 3 | 267 => Status::GUATIAO_ERR_NOT_FOUND,
        5 => Status::GUATIAO_ERR_REFUSED,
        _ => Status::GUATIAO_ERR_BAD_VALUE,
    };
    refuse(status, format!("the program did not start: {message}"))
}

/// What the task that carries a program holds.
struct Carrier {
    client: Arc<Client>,
    feed: bool,
    input: mpsc::Receiver<Vec<u8>>,
    out: [mpsc::Sender<Vec<u8>>; 2],
    kill: CancellationToken,
    /// Answered with the process id, or why there is none.
    started: Option<oneshot::Sender<Result<u64, ProviderError>>>,
}

/// What woke the task.
enum Step {
    Event(psrp_rs::Result<Option<PipelineEvent>>),
    Kill,
    Late,
    Input(Option<Vec<u8>>),
    Look,
}

impl Carrier {
    fn fail_start(&mut self, error: ProviderError) {
        if let Some(started) = self.started.take() {
            let _ = started.send(Err(error));
        }
    }

    async fn run(mut self, pipeline: Pipeline, finish: Finish) {
        let cause = Cause::default();
        let kill = self.kill.clone();
        let opened = tokio::select! {
            () = kill.cancelled() => return,
            opened = session::open(
                &self.client,
                Arc::new(NoInteractionHost),
                HostInfo::null(),
                None,
                &cause,
            ) => opened,
        };
        let mut pool: RunspacePool<Shell> = match opened {
            Ok(pool) => pool,
            Err(failure) => return self.fail_start(failure.provider()),
        };
        match self.carry(&mut pool, pipeline, &cause).await {
            Ok(exit) => finish.0.set(Ok(exit)),
            Err(failure) => {
                self.fail_start(failure.provider());
                finish.0.set(Err(failure));
            }
        }
        // The outputs end before the shell is closed: a reader has all there is.
        drop(self);
        let _ = pool.close().await;
    }

    async fn carry(
        &mut self,
        pool: &mut RunspacePool<Shell>,
        pipeline: Pipeline,
        cause: &Cause,
    ) -> Result<TerminalExit, Failure> {
        let look = self.client.settings.input_poll;
        let mut handle = pipeline
            .start(pool)
            .await
            .map_err(|error| session::why(cause, &error))?;
        let mut feeding = self.feed;
        let mut running = false;
        let mut killed = false;
        let mut stopped = false;
        let mut grace = None;
        let mut code = None;
        let mut said: Option<String> = None;
        loop {
            let late = grace.unwrap_or_else(tokio::time::Instant::now);
            let step = tokio::select! {
                event = handle.next_event() => Step::Event(event),
                () = self.kill.cancelled(), if !killed => Step::Kill,
                () = tokio::time::sleep_until(late), if grace.is_some() && !stopped => Step::Late,
                data = self.input.recv(), if feeding && running => Step::Input(data),
                // With nothing to send, the script is asked for what the program has written.
                () = tokio::time::sleep(look), if feeding && running => Step::Look,
            };
            match step {
                Step::Event(Ok(Some(PipelineEvent::Output(value)))) => {
                    if let Some(stream) = entry(&value, "stream").and_then(number) {
                        if let Some(data) = entry(&value, "data").and_then(bytes) {
                            self.pass(stream, data.to_vec()).await;
                        }
                    } else if let Some(exit) = entry(&value, "exit").and_then(number) {
                        code = Some(exit);
                        if feeding {
                            feeding = false;
                            self.input.close();
                            let _ = handle.end_input().await;
                        }
                    } else if let Some(pid) = entry(&value, "pid").and_then(number) {
                        running = true;
                        if let Some(started) = self.started.take() {
                            let _ = started.send(Ok(u64::try_from(pid).unwrap_or_default()));
                        }
                    } else if let Some(native) = entry(&value, "error").and_then(number) {
                        let message = entry(&value, "message")
                            .and_then(PsValue::as_str)
                            .unwrap_or("no reason given");
                        self.fail_start(not_started(native, message));
                        break;
                    } else if let Some(mode) = entry(&value, "language").and_then(PsValue::as_str) {
                        self.fail_start(refuse(
                            Status::GUATIAO_ERR_REFUSED,
                            format!(
                                "the server's PowerShell is in {mode} mode (Constrained Language Mode or \
                                 stricter), where a program cannot be started this way"
                            ),
                        ));
                        break;
                    }
                }
                Step::Event(Ok(Some(PipelineEvent::Error(record)))) => {
                    said.get_or_insert_with(|| record.to_string());
                }
                Step::Event(Ok(Some(_))) => {}
                Step::Event(Ok(None)) => break,
                Step::Event(Err(_)) if killed => break,
                Step::Event(Err(error)) => return Err(session::why(cause, &error)),
                Step::Kill => {
                    killed = true;
                    self.input.close();
                    // A script that waits for input runs nothing a stop would interrupt, so it is told.
                    let told = feeding && tell_kill(&mut handle).await;
                    feeding = false;
                    if told {
                        grace = tokio::time::Instant::now().checked_add(KILL_GRACE);
                    } else {
                        stopped = true;
                        let _ = handle.stop().await;
                    }
                }
                Step::Late => {
                    stopped = true;
                    let _ = handle.stop().await;
                }
                Step::Input(Some(data)) => {
                    if handle.write_input(PsValue::Bytes(data)).await.is_err() {
                        feeding = false;
                        self.input.close();
                    }
                }
                Step::Input(None) => {
                    feeding = false;
                    let _ = handle.end_input().await;
                }
                Step::Look => {
                    let _ = handle.write_input(PsValue::Bytes(Vec::new())).await;
                }
            }
        }
        if killed {
            return Ok(TerminalExit {
                code: None,
                signal: Some(UNNAMED_SIGNAL),
            });
        }
        match code {
            Some(code) => Ok(TerminalExit {
                code: Some(code),
                signal: None,
            }),
            None => Err(Failure::Protocol(format!(
                "the program's end was not reported: {}",
                said.as_deref().unwrap_or("the script ended without it")
            ))),
        }
    }

    /// Hands a piece of output to its reader, waiting for room unless the program is being ended.
    async fn pass(&self, stream: i64, data: Vec<u8>) {
        let to = &self.out[usize::from(stream == 2)];
        if let Err(TrySendError::Full(data)) = to.try_send(data) {
            tokio::select! {
                _ = to.send(data) => {}
                () = self.kill.cancelled() => {}
            }
        }
    }
}

async fn tell_kill(handle: &mut PipelineHandle<'_, Shell>) -> bool {
    handle
        .write_input(PsValue::String("kill".to_owned()))
        .await
        .is_ok()
        && handle.end_input().await.is_ok()
}

/// One program running on the server.
pub(crate) struct Running {
    link: Arc<Link>,
    /// `None` once the input is closed, and for a program started without one.
    input: Mutex<Option<mpsc::Sender<Vec<u8>>>>,
    outputs: [Mutex<Pieces>; 2],
    kill: CancellationToken,
    outcome: Arc<Outcome>,
    pid: u64,
}

pub(crate) fn start(link: &Arc<Link>, request: &ExecStart) -> Result<Running, ProviderError> {
    let settings = &link.client.settings;
    let pipeline = pipeline(request, settings.piece_bytes)
        .map_err(|why| refuse(Status::GUATIAO_ERR_BAD_VALUE, why))?;
    let (input, input_pieces) = mpsc::channel(settings.queue_pieces);
    let (out, out_pieces) = mpsc::channel(settings.queue_pieces);
    let (err, err_pieces) = mpsc::channel(settings.queue_pieces);
    let (started, starting) = oneshot::channel();
    let kill = CancellationToken::new();
    let outcome = Arc::new(Outcome::default());
    let carrier = Carrier {
        client: Arc::clone(&link.client),
        feed: request.stdin,
        input: input_pieces,
        out: [out, err],
        kill: kill.clone(),
        started: Some(started),
    };
    link.handle()
        .spawn(carrier.run(pipeline, Finish(Arc::clone(&outcome))));
    // Each request on the way is bounded; this bounds a server that keeps answering and never starts the program.
    let limit = settings
        .connect_timeout
        .saturating_add(settings.operation_timeout.saturating_mul(2));
    let pid = match link.block_on(async { tokio::time::timeout(limit, starting).await }) {
        Ok(Ok(pid)) => pid?,
        Ok(Err(_)) => return Err(unavailable("the program was not started")),
        Err(_) => {
            kill.cancel();
            return Err(unavailable("the program did not start in time"));
        }
    };
    Ok(Running {
        link: Arc::clone(link),
        input: Mutex::new(request.stdin.then_some(input)),
        outputs: [Pieces::new(out_pieces), Pieces::new(err_pieces)],
        kill,
        outcome,
        pid,
    })
}

impl Drop for Running {
    fn drop(&mut self) {
        self.kill.cancel();
    }
}

impl Process for Running {
    fn read(&self, stream: u8, dst: &mut [u8], wait_ms: u64) -> Result<i64, ProviderError> {
        let at = match stream {
            1 => 0,
            2 => 1,
            _ => {
                return Err(refuse(
                    Status::GUATIAO_ERR_BAD_VALUE,
                    "a stream is 1 (standard output) or 2 (standard error)",
                ));
            }
        };
        let count = lock(&self.outputs[at]).read(&self.link, dst, wait_ms);
        match self.outcome.get() {
            Some(Err(failure)) if count < 0 => Err(unavailable(&failure.to_string())),
            _ => Ok(count),
        }
    }

    fn write(&self, data: &[u8]) -> Result<u64, ProviderError> {
        // A write to a program that has ended takes nothing; how it ended says why.
        if self.outcome.get().is_some() {
            return Ok(0);
        }
        // Not sent under the lock: a full queue must not hold up `close_input` and `kill`.
        let sender = lock(&self.input).clone();
        let gone = || unavailable("the program's standard input is closed");
        let sender = sender.ok_or_else(gone)?;
        for piece in data.chunks(self.link.client.settings.piece_bytes) {
            sender.blocking_send(piece.to_vec()).map_err(|_| gone())?;
        }
        Ok(data.len() as u64)
    }

    fn close_input(&self) -> Result<(), ProviderError> {
        lock(&self.input).take();
        Ok(())
    }

    fn wait(&self, wait_ms: u64) -> Result<Option<TerminalExit>, ProviderError> {
        self.outcome
            .wait(Duration::from_millis(wait_ms))
            .transpose()
            .map_err(|failure| failure.provider())
    }

    fn kill(&self) -> Result<TerminalExit, ProviderError> {
        if self.outcome.get().is_none() {
            self.kill.cancel();
            lock(&self.input).take();
        }
        let limit = KILL_GRACE.saturating_add(
            self.link
                .client
                .settings
                .operation_timeout
                .saturating_mul(2),
        );
        match self.outcome.wait(limit) {
            Some(ended) => ended.map_err(|failure| failure.provider()),
            None => Err(unavailable("the program did not end in time")),
        }
    }

    fn pid(&self) -> Result<Option<u64>, ProviderError> {
        Ok(Some(self.pid))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bohio_api::model::EnvVar;

    fn request(argv: &[&str]) -> ExecStart {
        ExecStart {
            argv: argv.iter().map(|word| (*word).to_owned()).collect(),
            ..ExecStart::default()
        }
    }

    #[test]
    fn a_program_and_its_arguments_are_two_values() {
        assert_eq!(
            program(&request(&["where.exe", "a b", "c"])).unwrap(),
            ("where.exe".to_owned(), "\"a b\" c".to_owned())
        );
        let script = ExecStart {
            shell: Some("cmd".to_owned()),
            script: Some("echo \"a\" & ver".to_owned()),
            ..ExecStart::default()
        };
        assert_eq!(
            program(&script).unwrap(),
            (
                "cmd.exe".to_owned(),
                "/d /s /c \"echo \"a\" & ver\"".to_owned()
            )
        );
    }

    #[test]
    fn what_cannot_be_run_is_refused() {
        assert!(program(&request(&[])).is_err());
        assert!(program(&request(&[""])).is_err());
        assert!(program(&request(&["a", "b\0"])).is_err());
        let shell = ExecStart {
            shell: Some("bash".to_owned()),
            script: Some("true".to_owned()),
            ..ExecStart::default()
        };
        assert!(program(&shell).unwrap_err().contains("bash"));
        let bad = ExecStart {
            env: vec![EnvVar {
                name: "A=B".to_owned(),
                value: None,
            }],
            ..request(&["a"])
        };
        assert!(pipeline(&bad, 1024).is_err());
    }

    #[test]
    fn a_hashtable_is_read_wrapped_or_not() {
        let dict = PsValue::Dict(vec![(PsValue::String("exit".to_owned()), PsValue::I32(3))]);
        assert_eq!(entry(&dict, "exit").and_then(number), Some(3));
        let wrapped = PsValue::Object(psrp_rs::PsObject::new().with("_value", dict));
        assert_eq!(entry(&wrapped, "exit").and_then(number), Some(3));
        assert_eq!(entry(&wrapped, "pid"), None);
    }
}
