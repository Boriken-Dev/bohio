// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! One shell of the server as the transport of a runspace pool: WS-Management's Create, Command, Send, Receive,
//! Signal and Delete (MS-WSMV, MS-PSRP).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use psrp_rs::{PsrpError, PsrpTransport};
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::client::{Client, lock, name};
use crate::errors::Failure;
use crate::observe::Observer;
use crate::soap::{Answer, Request, STOP};

/// What ends a pipeline's command once its output is all read.
const TERMINATE: &str = "http://schemas.microsoft.com/wbem/wsman/1/windows/shell/signal/terminate";
/// What of a message is not the bytes it carries, at most.
const AROUND: usize = 4096;
/// How long a stop waits for its own answer: the server may give it only once the output is read.
const STOP_GRACE: Duration = Duration::from_millis(500);
/// How long a stopped pipeline's last output is read for.
const DRAIN: Duration = Duration::from_secs(5);
/// An empty answer sooner than this did not wait for output, so the next request is held back.
const QUICK: Duration = Duration::from_millis(250);

/// A wait for output that is under way. It goes on when the reader of it is dropped.
struct Parked {
    command: Option<String>,
    asked: Instant,
    task: JoinHandle<Result<Answer, Failure>>,
}

pub(crate) struct Shell {
    client: Arc<Client>,
    id: String,
    /// The pipeline that runs.
    command: Option<String>,
    receive: Option<Parked>,
    stopping: AtomicBool,
    /// Empty answers in a row that came at once.
    quick: u32,
    closed: bool,
    observer: Option<Arc<Observer>>,
    /// The last failure, which the error of the runspace pool only says in words.
    failure: Arc<Mutex<Option<Failure>>>,
}

impl Shell {
    /// Creates a shell, opened with the first fragments of its runspace pool.
    pub(crate) async fn create(
        client: Arc<Client>,
        creation: &[u8],
        observer: Option<Arc<Observer>>,
        failure: Arc<Mutex<Option<Failure>>>,
    ) -> Result<Self, Failure> {
        let wanted = name();
        let request = Request::Create {
            shell: &wanted,
            creation,
        };
        let answer = client.call(None, &request, Duration::ZERO).await?;
        Ok(Self {
            id: answer.shell.unwrap_or(wanted),
            client,
            command: None,
            receive: None,
            stopping: AtomicBool::new(false),
            quick: 0,
            closed: false,
            observer,
            failure,
        })
    }

    fn kept(&self, failure: Failure) -> PsrpError {
        *lock(&self.failure) = Some(failure.clone());
        failure.into()
    }

    /// The most bytes of fragments one message carries: they are written in base64.
    fn room(&self) -> usize {
        (self.client.settings.max_envelope - AROUND) / 4 * 3
    }

    async fn send(&self, command: Option<&str>, bytes: &[u8]) -> Result<(), PsrpError> {
        for data in bytes.chunks(self.room()) {
            let request = Request::Send { command, data };
            self.client
                .call(Some(&self.id), &request, Duration::ZERO)
                .await
                .map_err(|failure| self.kept(failure))?;
        }
        Ok(())
    }

    fn forget_receive(&mut self) {
        if let Some(parked) = self.receive.take() {
            parked.task.abort();
        }
    }

    /// The next answer to a wait for the output of what runs now.
    async fn receive(&mut self) -> (Result<Answer, Failure>, Duration) {
        if self
            .receive
            .as_ref()
            .is_some_and(|parked| parked.command != self.command)
        {
            self.forget_receive();
        }
        let parked = self.receive.get_or_insert_with(|| {
            let client = Arc::clone(&self.client);
            let shell = self.id.clone();
            let command = self.command.clone();
            Parked {
                command: command.clone(),
                asked: Instant::now(),
                task: tokio::spawn(async move {
                    let request = Request::Receive {
                        command: command.as_deref(),
                    };
                    let wait = client.settings.poll_wait;
                    client.call(Some(&shell), &request, wait).await
                }),
            }
        });
        // Cancel safe: the task stays in `self` until it has answered.
        let joined = (&mut parked.task).await;
        let took = parked.asked.elapsed();
        self.receive = None;
        let answer = joined.unwrap_or_else(|why| {
            Err(Failure::Protocol(format!("a wait for output broke: {why}")))
        });
        (answer, took)
    }
}

#[async_trait]
impl PsrpTransport for Shell {
    async fn send_fragment(&self, bytes: &[u8]) -> Result<(), PsrpError> {
        self.send(None, bytes).await
    }

    async fn send_pipeline_fragment(
        &mut self,
        bytes: &[u8],
        pipeline_id: Uuid,
    ) -> Result<(), PsrpError> {
        if pipeline_id.is_nil() {
            return self.send(None, bytes).await;
        }
        let Some(command) = self.command.clone() else {
            return Err(PsrpError::Protocol("the pipeline has ended".to_owned()));
        };
        self.send(Some(&command), bytes).await?;
        if let Some(observer) = &self.observer {
            observer.sent();
        }
        Ok(())
    }

    async fn recv_chunk(&mut self) -> Result<Vec<u8>, PsrpError> {
        loop {
            let (answer, took) = self.receive().await;
            match answer {
                Ok(answer) => {
                    if answer.done
                        && let Some(command) = self.command.take()
                    {
                        // Not waited for: the output is here, and a reader that stops waiting must not lose it.
                        let client = Arc::clone(&self.client);
                        let shell = self.id.clone();
                        tokio::spawn(async move {
                            let request = Request::Signal {
                                command: &command,
                                code: TERMINATE,
                            };
                            let _ = client.call(Some(&shell), &request, Duration::ZERO).await;
                        });
                    }
                    if answer.data.is_empty() && !answer.done {
                        if took < QUICK {
                            self.quick = self.quick.saturating_add(1);
                        }
                        if self.quick > 2 {
                            let pause = 50_u64 << (self.quick - 3).min(5);
                            tokio::time::sleep(Duration::from_millis(pause.min(1000))).await;
                        }
                        continue;
                    }
                    self.quick = 0;
                    if let Some(observer) = &self.observer {
                        observer.see(&answer.data);
                    }
                    return Ok(answer.data);
                }
                Err(failure) if failure.timed_out() => {}
                Err(Failure::Fault { .. }) if self.stopping.load(Ordering::SeqCst) => {
                    self.command = None;
                    return Err(PsrpError::Stopped);
                }
                Err(failure) => return Err(self.kept(failure)),
            }
        }
    }

    async fn signal_stop(&self) -> Result<(), PsrpError> {
        let Some(command) = self.command.clone() else {
            return Ok(());
        };
        self.stopping.store(true, Ordering::SeqCst);
        let client = Arc::clone(&self.client);
        let shell = self.id.clone();
        let sent = tokio::spawn(async move {
            let request = Request::Signal {
                command: &command,
                code: STOP,
            };
            client.call(Some(&shell), &request, Duration::ZERO).await
        });
        match tokio::time::timeout(STOP_GRACE, sent).await {
            // Still under way: it is answered as the output is read.
            Err(_) => Ok(()),
            Ok(Ok(Ok(_))) => Ok(()),
            Ok(Ok(Err(failure))) if failure.timed_out() => Ok(()),
            Ok(Ok(Err(failure))) => Err(self.kept(failure)),
            Ok(Err(why)) => Err(PsrpError::Protocol(format!("the stop broke: {why}"))),
        }
    }

    async fn close_shell(&mut self) -> Result<(), PsrpError> {
        if std::mem::replace(&mut self.closed, true) {
            return Ok(());
        }
        self.forget_receive();
        self.client
            .call(Some(&self.id), &Request::Delete, Duration::ZERO)
            .await
            .map(drop)
            .map_err(|failure| self.kept(failure))
    }

    async fn execute_pipeline(
        &mut self,
        fragment_bytes: &[u8],
        pipeline_id: Uuid,
    ) -> Result<(), PsrpError> {
        self.stopping.store(false, Ordering::SeqCst);
        self.forget_receive();
        let (first, rest) = fragment_bytes.split_at(fragment_bytes.len().min(self.room()));
        let wanted = pipeline_id.hyphenated().to_string().to_ascii_uppercase();
        let request = Request::Command {
            command: &wanted,
            first,
        };
        let answer = self
            .client
            .call(Some(&self.id), &request, Duration::ZERO)
            .await
            .map_err(|failure| self.kept(failure))?;
        let command = answer.command.unwrap_or(wanted);
        self.command = Some(command.clone());
        self.send(Some(&command), rest).await
    }

    fn pipeline_has_its_own_stream(&self) -> bool {
        true
    }

    async fn abandon_pipeline(&mut self) {
        if self.command.is_none() {
            return;
        }
        let drain = async {
            while self.command.is_some() {
                if self.recv_chunk().await.is_err() {
                    break;
                }
            }
        };
        let _ = tokio::time::timeout(DRAIN, drain).await;
        self.command = None;
        self.forget_receive();
    }
}

impl Drop for Shell {
    /// A shell dropped unclosed is still deleted, so what runs in it ends.
    fn drop(&mut self) {
        self.forget_receive();
        if !self.closed
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            let client = Arc::clone(&self.client);
            let shell = std::mem::take(&mut self.id);
            runtime.spawn(async move {
                let _ = client
                    .call(Some(&shell), &Request::Delete, Duration::ZERO)
                    .await;
            });
        }
    }
}
