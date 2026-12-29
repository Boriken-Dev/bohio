//! A connection over a stream of Tokio's.

use alloc::sync::Arc;
use core::future::{Future, poll_fn};
use core::pin::{Pin, pin};
use core::task::{Context, Poll};
use core::time::Duration;
use std::sync::{Mutex, MutexGuard, PoisonError};

use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _, ReadBuf};
use tokio::sync::Notify;
use tokio::time::timeout;

use crate::connection::Connection;
use crate::login::{Credentials, Login, LoginOptions, Question};
use crate::options::Options;
use crate::session::Session;
use crate::{Error, Event};

/// How much is read at a time.
const CHUNK: usize = 64 * 1024;
/// How long a server may at least take from the login to the desktop: macOS first starts a session for whoever has none.
const SESSION: Duration = Duration::from_secs(90);
/// How long a server may take to accept the end of a connection.
const GOODBYE: Duration = Duration::from_secs(5);

/// What a program says to a [`Question`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// The certificate or the key is the server's.
    Trust,
    /// Who logs in.
    LogIn(Credentials),
    /// Nothing that would let the login go on.
    Decline,
}

/// Who answers the questions of a login.
///
/// [`Credentials`] answer by themselves: they log in, and trust only a certificate with which nothing is wrong.
pub trait Host: Send {
    /// Answers a question. The login waits for as long as that takes.
    fn answer(&mut self, question: &Question) -> impl Future<Output = Answer> + Send;

    /// Hears that the login was accepted. Until the desktop comes it may still be a minute, where a session has to be
    /// started for the user first.
    fn accepted(&mut self) {}
}

impl Host for Credentials {
    async fn answer(&mut self, question: &Question) -> Answer {
        match question {
            Question::Credentials { .. } => Answer::LogIn(self.clone()),
            Question::Certificate { problem: None, .. } => Answer::Trust,
            _ => Answer::Decline,
        }
    }
}

#[derive(Debug)]
struct Shared {
    connection: Mutex<Connection>,
    /// Told when there is something to send.
    acted: Notify,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Connection> {
        self.connection
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// Acts in a session from anywhere, while its [`Client`] waits for the server. Cheap to clone.
#[derive(Debug, Clone)]
pub struct Controls(Arc<Shared>);

impl Controls {
    /// Does something in the session, such as pressing a key or looking at the picture. What it has to send is sent
    /// as soon as the client is waiting in [`Client::next_event`].
    ///
    /// The server's data waits meanwhile, so `act` should not take long.
    pub fn act<T>(&self, act: impl FnOnce(&mut Session) -> T) -> T {
        let done = act(self.0.lock().session_mut());
        self.0.acted.notify_one();
        done
    }
}

async fn within<T>(
    limit: Duration,
    work: impl Future<Output = std::io::Result<T>>,
) -> Result<T, Error> {
    Ok(timeout(limit, work).await.map_err(|_| Error::TimedOut)??)
}

/// A client on a stream: connected, logged in, and waiting for what the server tells.
///
/// ```no_run
/// # async fn example() -> Result<(), Box<dyn std::error::Error>> {
/// use coqui_vnc::{Client, Credentials, Event, LoginOptions, Options};
///
/// let stream = tokio::net::TcpStream::connect("desk.example:5900").await?;
/// let login = LoginOptions::new("desk.example");
/// let mut client = Client::connect(stream, login, Options::new(), &mut Credentials::new("me", "secret")).await?;
/// let controls = client.controls();
/// while let Some(event) = client.next_event().await? {
///     if let Event::Updated(parts) = event {
///         controls.act(|session| println!("{parts:?} of {}", session.name()));
///     }
/// }
/// # Ok(())
/// # }
/// ```
#[derive(Debug)]
pub struct Client<S> {
    stream: S,
    shared: Arc<Shared>,
    /// What is being sent, and how much of it has been.
    output: Vec<u8>,
    sent: usize,
    flushed: bool,
    input: Vec<u8>,
    ended: bool,
}

impl<S: AsyncRead + AsyncWrite + Unpin + Send> Client<S> {
    /// Logs in on a stream that has just been opened, and starts a session.
    ///
    /// # Errors
    ///
    /// Why the login failed: [`Error::TimedOut`] when the server is silent for longer than [`LoginOptions::timeout`],
    /// and [`Error::Declined`] when `host` has no answer.
    pub async fn connect(
        mut stream: S,
        login: LoginOptions,
        options: Options,
        host: &mut impl Host,
    ) -> Result<Self, Error> {
        let mut limit = login.limit();
        let mut accepted = false;
        let mut login = Login::new(login);
        let mut input = vec![0; CHUNK];
        while !login.is_done() {
            if login.is_accepted() && !accepted {
                accepted = true;
                limit = limit.max(SESSION);
                host.accepted();
            }
            // Sent before anybody is asked, who may take long: the server would take that for silence.
            let output = login.take_output();
            let send = async {
                stream.write_all(&output).await?;
                stream.flush().await
            };
            within(limit, send).await?;
            if let Some(question) = login.question() {
                match host.answer(question).await {
                    Answer::Trust => login.trust()?,
                    Answer::LogIn(who) => login.log_in(&who)?,
                    Answer::Decline => return Err(Error::Declined),
                }
            } else {
                let size = within(limit, stream.read(&mut input)).await?;
                if size == 0 {
                    return Err(login.closed());
                }
                login.receive(&input[..size])?;
            }
        }
        let connection = Connection::new(login, options)?;
        Ok(Self {
            stream,
            shared: Arc::new(Shared {
                connection: Mutex::new(connection),
                acted: Notify::new(),
            }),
            output: Vec::new(),
            sent: 0,
            flushed: true,
            input,
            ended: false,
        })
    }

    /// Acts in the session, also from other tasks.
    #[must_use]
    pub fn controls(&self) -> Controls {
        Controls(self.shared.clone())
    }

    /// Whether the connection is encrypted.
    #[must_use]
    pub fn is_encrypted(&self) -> bool {
        self.shared.lock().is_encrypted()
    }

    /// Waits for the next thing the server tells, and sends meanwhile what there is to send. `None` when the server has
    /// closed the connection.
    ///
    /// Nothing is sent and nothing read while nobody waits here. A wait that is given up loses nothing.
    ///
    /// # Errors
    ///
    /// What the server sent wrong, or why the stream failed.
    pub async fn next_event(&mut self) -> Result<Option<Event>, Error> {
        let shared = self.shared.clone();
        let mut acted = pin!(shared.acted.notified());
        poll_fn(|context| {
            loop {
                while acted.as_mut().poll(context).is_ready() {
                    acted.set(shared.acted.notified());
                }
                let written = self.poll_write(context)?;
                if let Some(event) = shared.lock().next_event() {
                    return Poll::Ready(Ok(Some(event)));
                }
                if self.ended {
                    return Poll::Ready(Ok(None));
                }
                let mut buffer = ReadBuf::new(&mut self.input);
                match Pin::new(&mut self.stream).poll_read(context, &mut buffer)? {
                    Poll::Ready(()) if buffer.filled().is_empty() => self.ended = true,
                    Poll::Ready(()) => shared.lock().receive(buffer.filled())?,
                    // Both the stream and the notice are waited for by now.
                    Poll::Pending if written.is_pending() || !shared.lock().has_output() => {
                        return Poll::Pending;
                    }
                    Poll::Pending => {}
                }
            }
        })
        .await
    }

    /// Sends what there is, as far as the stream takes it.
    fn poll_write(&mut self, context: &mut Context<'_>) -> Poll<Result<(), Error>> {
        loop {
            if self.sent == self.output.len() {
                self.output = self.shared.lock().take_output()?;
                self.sent = 0;
                if self.output.is_empty() {
                    break;
                }
            }
            self.flushed = false;
            let rest = &self.output[self.sent..];
            match Pin::new(&mut self.stream).poll_write(context, rest)? {
                Poll::Ready(0) => return Poll::Ready(Err(Error::Closed)),
                Poll::Ready(size) => self.sent += size,
                Poll::Pending => return Poll::Pending,
            }
        }
        // A stream may keep what was written to it until it is told to send it.
        if !self.flushed {
            core::task::ready!(Pin::new(&mut self.stream).poll_flush(context))?;
            self.flushed = true;
        }
        Poll::Ready(Ok(()))
    }

    /// Sends what is left and closes the connection.
    ///
    /// # Errors
    ///
    /// Why that failed, or [`Error::TimedOut`] when the server does not take it.
    pub async fn close(mut self) -> Result<(), Error> {
        self.shared.lock().close();
        let goodbye = async {
            poll_fn(|context| self.poll_write(context)).await?;
            Ok(self.stream.shutdown().await?)
        };
        timeout(GOODBYE, goodbye)
            .await
            .unwrap_or(Err(Error::TimedOut))
    }
}
