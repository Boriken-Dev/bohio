// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A PowerShell prompt over one runspace. This side edits and echoes the line; the server runs it, and writes through
//! its host calls. No console exists on the server, so a program that draws the screen does not work in it.
//!
//! Two tasks share a terminal: one owns the keys and the line editor, and reads a line for whoever asks; the other asks
//! for commands and runs them. A command that asks something itself asks the same way, through the host.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bohio_api::guatiao::Status;
use bohio_api::guatiao::library::ProviderError;
use bohio_api::model::{Delivery, Ending, SourceInfo, TerminalExit, TerminalOpen, UNNAMED_SIGNAL};
use bohio_api::{Terminal, unavailable, vocab};
use psrp_rs::{
    Command, FromPsObject, HostDefaultData, HostInfo, Pipeline, PipelineEvent, PsValue, PsrpError,
    RunspacePool, Size,
};
use tokio::sync::{Notify, mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use crate::client::{Client, lock};
use crate::editor::{Editor, Kind, Typed};
use crate::errors::Failure;
use crate::host::{Ask, Host, Interrupt, Keyboard, Screen, Told};
use crate::link::{Finish, Link, Outcome, Pieces};
use crate::observe::Observer;
use crate::session::{self, Cause};
use crate::shell::Shell;

const PROMPT: &str = "PS> ";
const MORE: &str = ">> ";
const CTRL_C: u8 = 0x03;
/// Whether PowerShell's parser wants more lines before it can read `$Text`.
const PARSE: &str = "param([string]$Text) $tokens = $null; $errors = $null; \
     [void][System.Management.Automation.Language.Parser]::ParseInput($Text, [ref]$tokens, [ref]$errors); \
     [bool]($errors | Where-Object { $_.IncompleteInput })";
/// The environment and the folder a terminal was asked to start with.
const SETUP: &str = "param([string]$Directory, [bool]$Clear, [string[]]$Names, [object[]]$Values) \
     if ($Clear) { Get-ChildItem Env: | ForEach-Object { Remove-Item -LiteralPath \"Env:\\$($_.Name)\" } } \
     for ($i = 0; $i -lt $Names.Count; $i++) { \
       if ($null -eq $Values[$i]) { Remove-Item -LiteralPath \"Env:\\$($Names[$i])\" -ErrorAction SilentlyContinue } \
       else { Set-Item -LiteralPath \"Env:\\$($Names[$i])\" -Value $Values[$i] } } \
     if ($Directory) { Set-Location -LiteralPath $Directory -ErrorAction Stop }";

pub(crate) fn describe() -> SourceInfo {
    use vocab::terminal as word;
    SourceInfo::new(
        crate::ID,
        &[
            word::READ,
            word::WRITE,
            word::RESIZE,
            word::SIGNALS,
            word::EXIT_STATUS,
        ],
        &[
            word::PROGRAMS,
            word::BREAK,
            word::LINE,
            word::ASKS,
            word::X11_FORWARD,
        ],
    )
}

fn refuse(status: Status, why: impl AsRef<str>) -> ProviderError {
    ProviderError::new(status, why.as_ref())
}

const fn killed() -> TerminalExit {
    TerminalExit {
        code: None,
        signal: Some(UNNAMED_SIGNAL),
    }
}

/// The pipeline that puts a new session where the request says; `None` when it asks for nothing.
fn setup(request: &TerminalOpen) -> Result<Option<Pipeline>, ProviderError> {
    let bad = |why: &str| refuse(Status::GUATIAO_ERR_BAD_VALUE, why);
    let cwd = request.cwd.as_deref().unwrap_or("");
    if cwd.is_empty() && !request.clear_env && request.env.is_empty() {
        return Ok(None);
    }
    let mut names = Vec::new();
    let mut values = Vec::new();
    for change in &request.env {
        if change.name.is_empty() || change.name.contains(['=', '\0']) {
            return Err(bad(
                "an environment variable's name is empty or holds `=` or a NUL",
            ));
        }
        names.push(PsValue::String(change.name.clone()));
        values.push(change.value.clone().map_or(PsValue::Null, PsValue::String));
    }
    let command = Command::script(SETUP)
        .with_parameter("Directory", PsValue::String(cwd.to_owned()))
        .with_parameter("Clear", PsValue::Bool(request.clear_env))
        .with_parameter("Names", PsValue::List(names))
        .with_parameter("Values", PsValue::List(values));
    Ok(Some(Pipeline::empty().add_command(command)))
}

/// What the server is told of the terminal's size. It is told when the session opens and not again: psrp-rs sends the
/// same with every pipeline.
fn host_info(columns: u16, rows: u16) -> HostInfo {
    let usual = HostDefaultData::default();
    let window = Size::new(
        if columns == 0 {
            usual.window_size.width
        } else {
            i32::from(columns)
        },
        if rows == 0 {
            usual.window_size.height
        } else {
            i32::from(rows)
        },
    );
    HostInfo::with_default_data(HostDefaultData {
        buffer_size: Size::new(window.width, usual.buffer_size.height),
        window_size: window,
        max_window_size: window,
        max_physical_window_size: window,
        window_title: "PowerShell".to_owned(),
        ..usual
    })
}

/// The code of a line that is `exit` or `exit N`, which ends the terminal here.
fn exit_code(line: &str) -> Option<i64> {
    let mut words = line.split_whitespace();
    if !words.next()?.eq_ignore_ascii_case("exit") {
        return None;
    }
    match (words.next(), words.next()) {
        (None, _) => Some(0),
        (Some(code), None) => code.parse().ok(),
        _ => None,
    }
}

/// The session of a terminal, made ready.
async fn prepare(
    client: &Arc<Client>,
    host: Arc<Host>,
    info: HostInfo,
    observer: Arc<Observer>,
    setup: Option<Pipeline>,
) -> Result<RunspacePool<Shell>, ProviderError> {
    let cause = Cause::default();
    let failed = |error: &PsrpError| session::why(&cause, error).provider();
    let mut pool = session::open(client, host, info, Some(observer), &cause)
        .await
        .map_err(|failure| failure.provider())?;
    // Asked while no pipeline runs: during one psrp-rs reads only the command's own stream, where the key that
    // encrypts a secure string does not come.
    pool.request_session_key()
        .await
        .map_err(|error| failed(&error))?;
    if let Some(setup) = setup {
        let ran = setup.run_all_streams(&mut pool).await;
        let went = match &ran {
            Ok(result) => result.errors.is_empty(),
            Err(PsrpError::PipelineFailed(_)) => false,
            Err(error) => return Err(failed(error)),
        };
        if !went {
            let _ = pool.close().await;
            return Err(refuse(
                Status::GUATIAO_ERR_NOT_FOUND,
                "the session could not be put in the working directory with the environment asked for",
            ));
        }
    }
    Ok(pool)
}

/// The keys and the line editor.
struct Console {
    editor: Editor,
    keys: mpsc::Receiver<Vec<u8>>,
    asks: mpsc::Receiver<Ask>,
    interrupts: Arc<Notify>,
    interrupt: Interrupt,
    columns: Arc<AtomicU16>,
    screen: Arc<Screen>,
    closed: CancellationToken,
    /// What was typed and not read yet.
    held: VecDeque<u8>,
    most_ahead: usize,
}

impl Console {
    async fn run(mut self) {
        let closed = self.closed.clone();
        tokio::select! {
            () = closed.cancelled() => {}
            () = self.serve() => {}
        }
    }

    async fn serve(&mut self) {
        let mut asked: Option<oneshot::Sender<Typed>> = None;
        loop {
            if asked.is_some() {
                let mut out = Vec::new();
                self.editor.resize(self.columns.load(Ordering::Relaxed));
                let typed = self.editor.feed(&mut self.held, &mut out);
                self.screen.send(out).await;
                if let Some(typed) = typed {
                    self.screen.line_ended();
                    if let Some(reply) = asked.take() {
                        let _ = reply.send(typed);
                    }
                    continue;
                }
            }
            let reading = asked.is_some();
            tokio::select! {
                keys = self.keys.recv() => match keys {
                    Some(keys) => self.take(&keys, reading).await,
                    None => return,
                },
                () = self.interrupts.notified() => {
                    if reading {
                        self.held.push_front(CTRL_C);
                    } else {
                        self.take(&[CTRL_C], false).await;
                    }
                }
                ask = self.asks.recv(), if !reading => match ask {
                    Some(ask) => {
                        let mut out = Vec::new();
                        self.editor.resize(self.columns.load(Ordering::Relaxed));
                        self.editor.begin(&self.screen.shown(), &ask.prompt, ask.kind, &mut out);
                        self.screen.send(out).await;
                        asked = Some(ask.reply);
                    }
                    None => return,
                },
                // Whoever asked stopped waiting.
                () = async {
                    match asked.as_mut() {
                        Some(reply) => reply.closed().await,
                        None => std::future::pending().await,
                    }
                } => asked = None,
            }
        }
    }

    /// Keeps what was typed. While a command runs and asks for nothing, Ctrl-C stops it.
    async fn take(&mut self, keys: &[u8], reading: bool) {
        for &key in keys {
            if key == CTRL_C && !reading {
                let running = lock(&self.interrupt).clone();
                if let Some(token) = running {
                    token.cancel();
                    self.held.clear();
                    self.screen.write("^C\n").await;
                    continue;
                }
            }
            if self.held.len() >= self.most_ahead {
                self.screen.send(vec![0x07]).await;
                return;
            }
            self.held.push_back(key);
        }
    }
}

/// Asks for commands and runs them.
struct Runner {
    pool: RunspacePool<Shell>,
    screen: Arc<Screen>,
    keyboard: Keyboard,
    observer: Arc<Observer>,
    interrupt: Interrupt,
    closed: CancellationToken,
    most_input: usize,
}

impl Runner {
    async fn run(mut self, finish: Finish) {
        let closed = self.closed.clone();
        let ended = tokio::select! {
            () = closed.cancelled() => Ok(killed()),
            ended = self.commands() => ended,
        };
        if let Err(failure) = &ended {
            self.screen
                .tell(Told::Error, &failure.to_string(), None, false)
                .await;
        }
        finish.0.set(ended);
        self.screen.end();
        let _ = self.pool.close().await;
    }

    /// Until `exit`, or the session is lost.
    async fn commands(&mut self) -> Result<TerminalExit, Failure> {
        let exit = |code| TerminalExit {
            code: Some(code),
            signal: None,
        };
        loop {
            let prompt = self.prompt().await?;
            let Some(typed) = self.keyboard.ask(&prompt, Kind::Command).await else {
                return Ok(killed());
            };
            let Typed::Line(mut text) = typed else {
                continue;
            };
            if text.trim().is_empty() {
                continue;
            }
            if let Some(code) = exit_code(&text) {
                return Ok(exit(code));
            }
            let mut given_up = false;
            while text.len() < self.most_input && self.incomplete(&text).await {
                match self.keyboard.ask(MORE, Kind::Command).await {
                    // As in a console, an empty line ends what is being typed.
                    Some(Typed::Line(more)) if more.is_empty() => break,
                    Some(Typed::Line(more)) => {
                        text.push('\n');
                        text.push_str(&more);
                    }
                    Some(Typed::Abort) => {
                        given_up = true;
                        break;
                    }
                    None => return Ok(killed()),
                }
            }
            if given_up {
                continue;
            }
            self.command(&text).await;
            if let Some(code) = self.observer.exit() {
                return Ok(exit(code));
            }
        }
    }

    /// A token that Ctrl-C cancels while a pipeline runs.
    fn interruptible(&self) -> CancellationToken {
        self.observer.clear();
        self.screen.forget();
        let token = CancellationToken::new();
        *lock(&self.interrupt) = Some(token.clone());
        token
    }

    fn uninterruptible(&self) {
        *lock(&self.interrupt) = None;
        self.observer.clear();
    }

    /// What the server's `prompt` says.
    async fn prompt(&mut self) -> Result<String, Failure> {
        let cause = Cause::default();
        let token = self.interruptible();
        let ran = Pipeline::new("prompt")
            .run_all_streams_with_cancel(&mut self.pool, token)
            .await;
        self.uninterruptible();
        match ran {
            Ok(result) => {
                let text: String = result.output.iter().map(ToString::to_string).collect();
                Ok(if text.is_empty() {
                    PROMPT.to_owned()
                } else {
                    text
                })
            }
            Err(PsrpError::Cancelled | PsrpError::Stopped | PsrpError::PipelineFailed(_)) => {
                Ok(PROMPT.to_owned())
            }
            Err(error) => Err(session::why(&cause, &error)),
        }
    }

    async fn incomplete(&mut self, text: &str) -> bool {
        let command =
            Command::script(PARSE).with_parameter("Text", PsValue::String(text.to_owned()));
        let token = self.interruptible();
        let ran = Pipeline::empty()
            .add_command(command)
            .run_all_streams_with_cancel(&mut self.pool, token)
            .await;
        self.uninterruptible();
        // A server that will not parse for us is given the line as it is, and says what is wrong with it.
        ran.is_ok_and(|result| result.output.first().and_then(PsValue::as_bool) == Some(true))
    }

    /// Runs what was typed, as a console does. A failure of the session itself shows at the next prompt.
    async fn command(&mut self, text: &str) {
        let token = self.interruptible();
        let pipeline = Pipeline::new(text)
            .add_command(Command::new("Out-Default"))
            .with_history(true);
        let ran = async {
            let mut handle = pipeline.start(&mut self.pool).await?;
            while let Some(event) = handle.next_event_with_cancel(&token).await? {
                show(&self.screen, &event).await;
            }
            Ok::<_, PsrpError>(())
        }
        .await;
        self.uninterruptible();
        match ran {
            Ok(()) | Err(PsrpError::Cancelled | PsrpError::Stopped) => {}
            Err(error) => {
                self.screen
                    .tell(Told::Error, &error.to_string(), None, false)
                    .await;
            }
        }
        self.screen.fresh_line().await;
    }
}

/// Shows a record of a command. What the command writes comes as host calls, not here.
async fn show(screen: &Screen, event: &PipelineEvent) {
    let message = |value: &PsValue| {
        psrp_rs::WarningRecord::from_ps_object(value)
            .map_or_else(|| value.to_string(), |record| record.message)
    };
    match event {
        PipelineEvent::Error(value) => {
            let record = psrp_rs::ErrorRecord::from_ps_object(value);
            let words = record
                .as_ref()
                .and_then(|record| record.exception.as_ref())
                .and_then(|exception| exception.message.clone())
                .unwrap_or_else(|| value.to_string());
            let place = record
                .and_then(|record| record.invocation_info)
                .and_then(|info| info.position_message);
            screen
                .tell(Told::Error, &words, place.as_deref(), false)
                .await;
        }
        PipelineEvent::Warning(value) => {
            screen
                .tell(Told::Warning, &message(value), None, false)
                .await;
        }
        PipelineEvent::Verbose(value) => {
            screen
                .tell(Told::Verbose, &message(value), None, false)
                .await;
        }
        PipelineEvent::Debug(value) => {
            screen.tell(Told::Debug, &message(value), None, false).await;
        }
        // What `Out-Default` did not take.
        PipelineEvent::Output(value) => screen.write(&format!("{value}\n")).await,
        _ => {}
    }
}

/// One open terminal.
pub(crate) struct Session {
    link: Arc<Link>,
    keys: mpsc::Sender<Vec<u8>>,
    interrupts: Arc<Notify>,
    columns: Arc<AtomicU16>,
    output: Mutex<Pieces>,
    closed: CancellationToken,
    outcome: Arc<Outcome>,
}

pub(crate) fn open(link: &Arc<Link>, request: &TerminalOpen) -> Result<Session, ProviderError> {
    if request.program.is_some() {
        return Err(refuse(
            Status::GUATIAO_ERR_BAD_VALUE,
            "a winrm terminal is a PowerShell session: it starts no program",
        ));
    }
    let setup = setup(request)?;
    let settings = &link.client.settings;
    let (out, output) = mpsc::channel(settings.queue_pieces);
    let (keys, typed) = mpsc::channel(settings.queue_pieces);
    let (asks, asked) = mpsc::channel(1);
    let closed = CancellationToken::new();
    let screen = Arc::new(Screen::new(out, closed.clone()));
    let observer = Arc::new(Observer::new(settings.max_value));
    let interrupt = Interrupt::default();
    let keyboard = Keyboard(asks);
    let host = Arc::new(Host {
        screen: Arc::clone(&screen),
        keyboard: keyboard.clone(),
        observer: Arc::clone(&observer),
        interrupt: Arc::clone(&interrupt),
    });
    let info = host_info(request.cols, request.rows);
    // Each request on the way is bounded; this bounds a server that keeps answering and never gets the session ready.
    let limit = settings
        .connect_timeout
        .saturating_add(settings.operation_timeout.saturating_mul(4));
    let client = Arc::clone(&link.client);
    let pool = link.block_on(async {
        tokio::time::timeout(
            limit,
            prepare(&client, host, info, Arc::clone(&observer), setup),
        )
        .await
    });
    let pool = pool.map_err(|_| unavailable("the session was not ready in time"))??;

    let columns = Arc::new(AtomicU16::new(request.cols));
    let interrupts = Arc::new(Notify::new());
    let outcome = Arc::new(Outcome::default());
    let console = Console {
        editor: Editor::new(request.cols, settings.history_lines, settings.max_input),
        keys: typed,
        asks: asked,
        interrupts: Arc::clone(&interrupts),
        interrupt: Arc::clone(&interrupt),
        columns: Arc::clone(&columns),
        screen: Arc::clone(&screen),
        closed: closed.clone(),
        held: VecDeque::new(),
        most_ahead: settings.max_input,
    };
    let runner = Runner {
        pool,
        screen,
        keyboard,
        observer,
        interrupt,
        closed: closed.clone(),
        most_input: settings.max_input,
    };
    link.handle().spawn(console.run());
    link.handle()
        .spawn(runner.run(Finish(Arc::clone(&outcome))));
    Ok(Session {
        link: Arc::clone(link),
        keys,
        interrupts,
        columns,
        output: Pieces::new(output),
        closed,
        outcome,
    })
}

impl Session {
    /// Ends the terminal and waits for the tasks to say so.
    fn end(&self) -> Result<TerminalExit, ProviderError> {
        self.closed.cancel();
        let limit: Duration = self
            .link
            .client
            .settings
            .operation_timeout
            .saturating_mul(2);
        match self.outcome.wait(limit) {
            // A session that was already lost is ended all the same.
            Some(ended) => Ok(ended.unwrap_or_else(|_| TerminalExit::default())),
            None => Err(unavailable("the terminal did not end in time")),
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.closed.cancel();
    }
}

impl Terminal for Session {
    fn read(&self, dst: &mut [u8], wait_ms: u64) -> Result<i64, ProviderError> {
        Ok(lock(&self.output).read(&self.link, dst, wait_ms))
    }

    fn write(&self, data: &[u8]) -> Result<u64, ProviderError> {
        if self.outcome.get().is_some() {
            return Ok(0);
        }
        for piece in data.chunks(self.link.client.settings.piece_bytes) {
            if self.keys.blocking_send(piece.to_vec()).is_err() {
                return Ok(0);
            }
        }
        Ok(data.len() as u64)
    }

    fn kill(&self) -> Result<TerminalExit, ProviderError> {
        self.end()
    }

    fn exit(&self) -> Result<Option<TerminalExit>, ProviderError> {
        Ok(self
            .outcome
            .get()
            .map(|ended| ended.unwrap_or_else(|_| TerminalExit::default())))
    }

    fn resize(&self, cols: u16, _rows: u16) -> Result<(), ProviderError> {
        self.columns.store(cols, Ordering::Relaxed);
        Ok(())
    }

    fn signal(&self, name: &str) -> Result<Delivery, ProviderError> {
        let delivery = |delivered, ended, message: Option<&str>| Delivery {
            delivered,
            ended,
            message: message.map(str::to_owned),
        };
        match name {
            vocab::signal::INTERRUPT => {
                self.interrupts.notify_one();
                Ok(delivery(true, false, None))
            }
            vocab::signal::TERMINATE | vocab::signal::KILL | vocab::signal::HANGUP => {
                self.end()?;
                Ok(delivery(true, true, Some("the session was ended")))
            }
            vocab::signal::QUIT | vocab::signal::USER1 | vocab::signal::USER2 => Ok(delivery(
                false,
                false,
                Some("PowerShell on Windows has no such signal"),
            )),
            _ => Err(refuse(Status::GUATIAO_ERR_BAD_VALUE, "not a signal")),
        }
    }

    fn ending(&self) -> Result<Option<Ending>, ProviderError> {
        Ok(match self.outcome.get() {
            Some(Err(failure)) => Some(Ending {
                why: vocab::ending::LOST.to_owned(),
                text: Some(failure.to_string()),
            }),
            _ => None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bohio_api::model::EnvVar;

    #[test]
    fn exit_is_read_here_and_anything_more_is_the_servers() {
        assert_eq!(exit_code("exit"), Some(0));
        assert_eq!(exit_code("  EXIT 3 "), Some(3));
        assert_eq!(exit_code("exit $code"), None);
        assert_eq!(exit_code("exit 1; dir"), None);
        assert_eq!(exit_code("exitcode"), None);
    }

    #[test]
    fn a_session_is_set_up_only_when_asked() {
        assert!(setup(&TerminalOpen::default()).unwrap().is_none());
        let mut asked = TerminalOpen {
            cwd: Some("C:\\".to_owned()),
            ..TerminalOpen::default()
        };
        assert!(setup(&asked).unwrap().is_some());
        asked.env.push(EnvVar {
            name: "A=B".to_owned(),
            value: None,
        });
        assert!(setup(&asked).is_err());
    }
}
