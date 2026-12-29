//! The console: VNC in the messages of a WebSocket, with messages of the vendor's between them.
//!
//! Every message is either the vendor's or a piece of VNC. The vendor's come at any time, in the middle of the login too.

use std::collections::VecDeque;
use std::future::poll_fn;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use coqui_vnc::{Connection, Encoding, Login, LoginOptions, Options, Session as Desktop, Tls};
use futures::{Sink as _, SinkExt as _, Stream as _, StreamExt as _};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::Notify;
use tokio::time::{Instant, Interval, Sleep, sleep, timeout};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;

use crate::error::{Error, Result};
use crate::socket::{self, Place};
use crate::tls::{self, TlsStream, Trust};
use crate::vendor::{self, ClientOp, ShutdownReason};
use crate::web::{Session, TokenPair};

/// How long the controller may take for each step until the desktop is there.
const STEP: Duration = Duration::from_secs(15);
/// How often the controller has to hear that the console is still there.
const HEARTBEAT: Duration = Duration::from_secs(20);
/// How long nothing may come before the picture is asked for again: the controller forgets requests.
const QUIET: Duration = Duration::from_secs(1);
/// How long the goodbye may take to be sent, and how long the controller is then given to act on it.
const GOODBYE: (Duration, Duration) = (Duration::from_secs(2), Duration::from_secs(1));

/// What happens in a console.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum ConsoleEvent {
    /// Something of the desktop's.
    Desktop(coqui_vnc::Event),
    /// The server was switched on or off. What the numbers mean is not documented.
    HostPower(u8),
    /// Somebody else has the console. This one gets no picture until they agree to share it.
    SessionShared,
    /// The controller ends the console, or threatens to.
    ShuttingDown(ShutdownReason),
    /// The lamps of the keyboard, one bit each.
    KeyboardLamps(u8),
    /// Who this console belongs to.
    Identity {
        /// The number the controller lists the session under.
        client_id: u32,
        /// What the account may do, one bit each.
        privileges: u32,
    },
    /// Any other message of the vendor's.
    Vendor {
        /// Which one it is.
        code: u8,
        /// What it holds.
        payload: Vec<u8>,
    },
}

#[derive(Debug)]
struct Shared {
    connection: Mutex<Connection>,
    /// The vendor's messages that are to be sent.
    vendor: Mutex<Vec<Vec<u8>>>,
    /// Told when there is something to send.
    acted: Notify,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Acts in a console from anywhere, while its [`Console`] waits for the controller. Cheap to clone.
#[derive(Debug, Clone)]
pub struct Controls(Arc<Shared>);

impl Controls {
    /// Does something in the desktop, such as pressing a key or looking at the picture.
    ///
    /// The controller's data waits meanwhile, so `act` should not take long.
    pub fn act<T>(&self, act: impl FnOnce(&mut Desktop) -> T) -> T {
        let done = act(lock(&self.0.connection).session_mut());
        self.0.acted.notify_one();
        done
    }

    /// Sends one of the vendor's messages. Some of them act on the server at once and cannot be taken back, among them
    /// [`ClientOp::PowerOperation`] and [`ClientOp::SetBootDevice`].
    pub fn send(&self, operation: ClientOp, arguments: &[u8]) {
        lock(&self.0.vendor).push(operation.encode(arguments));
        self.0.acted.notify_one();
    }
}

/// A WebSocket whose other end hears a goodbye, whatever happens here. Without one the controller keeps the console taken,
/// for good as it is set up at the factory, and it has only a few.
#[derive(Debug)]
struct Line<S: AsyncRead + AsyncWrite + Unpin + Send + 'static>(Option<WebSocketStream<S>>);

impl<S: AsyncRead + AsyncWrite + Unpin + Send + 'static> Line<S> {
    fn socket(&mut self) -> Result<&mut WebSocketStream<S>> {
        self.0.as_mut().ok_or(Error::Closed)
    }

    async fn send(&mut self, message: Vec<u8>) -> Result<()> {
        let sent = self.socket()?.send(Message::binary(message));
        timeout(STEP, sent)
            .await
            .map_err(|_| Error::Protocol("the controller takes nothing".into()))?
            .map_err(broken)
    }

    /// The next message with something in it.
    async fn receive(&mut self, what: &str) -> Result<Vec<u8>> {
        let limit = Instant::now() + STEP;
        loop {
            let next = tokio::time::timeout_at(limit, self.socket()?.next())
                .await
                .map_err(|_| Error::Protocol(format!("the controller sent no {what} in time")))?;
            match next {
                Some(Ok(Message::Binary(data))) => return Ok(data.into()),
                Some(Ok(Message::Close(_))) | None => return Err(Error::Closed),
                Some(Ok(_)) => {}
                Some(Err(why)) => return Err(broken(why)),
            }
        }
    }

    async fn close(&mut self) -> Result<()> {
        match self.0.take() {
            Some(socket) => goodbye(socket).await,
            None => Ok(()),
        }
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin + Send + 'static> Drop for Line<S> {
    fn drop(&mut self) {
        if let Some(socket) = self.0.take()
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            runtime.spawn(goodbye(socket));
        }
    }
}

async fn goodbye<S: AsyncRead + AsyncWrite + Unpin>(mut socket: WebSocketStream<S>) -> Result<()> {
    let (sending, acting) = GOODBYE;
    let message = Message::binary(ClientOp::WindowClose.encode(&[]));
    let sent = timeout(sending, socket.send(message)).await;
    if !matches!(sent, Ok(Ok(()))) {
        return Err(Error::Closed);
    }
    // It ends the connection itself once it has let go of the console.
    let _ = timeout(acting, async {
        while let Some(Ok(_)) = socket.next().await {}
    })
    .await;
    let _ = timeout(sending, socket.close(None)).await;
    Ok(())
}

fn broken(why: tokio_tungstenite::tungstenite::Error) -> Error {
    use tokio_tungstenite::tungstenite::Error as Socket;
    match why {
        Socket::ConnectionClosed | Socket::AlreadyClosed => Error::Closed,
        Socket::Io(why) => Error::Io(why),
        other => Error::Protocol(format!("the WebSocket failed: {other}")),
    }
}

/// An open console.
///
/// It is let go of with [`Console::close`]. One that is dropped says goodbye in a task of its own, which a program that ends
/// right after may not get to.
#[derive(Debug)]
pub struct Console<S: AsyncRead + AsyncWrite + Unpin + Send + 'static = TlsStream> {
    line: Line<S>,
    shared: Arc<Shared>,
    told: VecDeque<ConsoleEvent>,
    outgoing: VecDeque<Vec<u8>>,
    heartbeat: Interval,
    quiet: std::pin::Pin<Box<Sleep>>,
}

impl Console {
    /// Opens the console of the server that `web` is logged in to.
    ///
    /// # Errors
    ///
    /// Why there is none, [`Error::Http`] where the controller gives no token for one.
    pub async fn open(web: &Session) -> Result<Self> {
        let tokens = web.mint_console_tokens().await?;
        let (host, tls) = (web.host(), tls::config(web.trust())?);
        let stream = web.dialer().connect(host, tokens.kvmport, &tls).await?;
        Self::over(stream, host, web.cookie(), &tokens).await
    }

    /// Opens a console with tokens that were asked for before. They open one, once.
    ///
    /// # Errors
    ///
    /// As [`Console::open`].
    pub async fn connect(
        host: &str,
        cookie: &str,
        tokens: &TokenPair,
        trust: &Trust,
    ) -> Result<Self> {
        let tls = tls::config(trust)?;
        let stream = tls::dialer().connect(host, tokens.kvmport, &tls).await?;
        Self::over(stream, host, cookie, tokens).await
    }

    async fn over(stream: TlsStream, host: &str, cookie: &str, tokens: &TokenPair) -> Result<Self> {
        let place = Place {
            host,
            port: tokens.kvmport,
            path: "/vnc/vconsole",
            parameter: "vck",
            token: &tokens.vcsid,
            cookie,
        };
        let socket = timeout(STEP, socket::upgrade(stream, place))
            .await
            .map_err(|_| Error::Protocol("the controller opened no WebSocket in time".into()))??;
        Self::begin(socket, &tokens.vcsid2).await
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin + Send + 'static> Console<S> {
    async fn begin(socket: WebSocketStream<S>, second_token: &str) -> Result<Self> {
        let reply = vendor::second_token(second_token)?;
        let mut line = Line(Some(socket));
        let first = line.receive("question for the second token").await?;
        match vendor::read(&first) {
            Some(ConsoleEvent::Vendor {
                code: vendor::SECOND_TOKEN,
                ..
            }) => {}
            Some(ConsoleEvent::ShuttingDown(reason)) => {
                return Err(Error::Auth(format!(
                    "the controller refused the token (reason {})",
                    reason.0
                )));
            }
            _ => {
                let why = "the controller did not begin with a question for the second token";
                return Err(Error::Protocol(why.into()));
            }
        }
        line.send(reply).await?;

        let mut told = VecDeque::new();
        // The token was the login. The name is for certificates, of which there are none in here.
        let mut login = Login::new(LoginOptions::new("").tls(Tls::Never));
        while !login.is_done() {
            let output = login.take_output();
            if !output.is_empty() {
                line.send(output).await?;
            }
            if login.question().is_some() {
                return Err(Error::Auth("the console wants another login".into()));
            }
            let message = line.receive("desktop").await?;
            match vendor::read(&message) {
                Some(ConsoleEvent::ShuttingDown(reason)) if !reason.is_recoverable() => {
                    return Err(Error::Auth(format!(
                        "the controller ended the console (reason {})",
                        reason.0
                    )));
                }
                Some(event) => told.push_back(event),
                None => login.receive(&message)?,
            }
        }
        // It stumbles over anything newer, and stops sending when asked for other pixels than its own.
        let options = Options::basic([Encoding::Hextile, Encoding::CopyRect, Encoding::Raw]);
        let connection = Connection::new(login, options)?;
        let mut heartbeat = tokio::time::interval_at(Instant::now() + HEARTBEAT, HEARTBEAT);
        heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        Ok(Self {
            line,
            shared: Arc::new(Shared {
                connection: Mutex::new(connection),
                vendor: Mutex::default(),
                acted: Notify::new(),
            }),
            told,
            outgoing: VecDeque::new(),
            heartbeat,
            quiet: Box::pin(sleep(QUIET)),
        })
    }

    /// Acts in the console, also from other tasks.
    #[must_use]
    pub fn controls(&self) -> Controls {
        Controls(Arc::clone(&self.shared))
    }

    /// Waits for the next thing to happen, and sends meanwhile what there is to send. `None` when the controller has closed
    /// the connection.
    ///
    /// Nothing is sent and nothing read while nobody waits here, and the controller ends a console it does not hear from. A
    /// wait that is given up loses nothing.
    ///
    /// # Errors
    ///
    /// What the controller sent wrong, or why the connection failed.
    pub async fn next_event(&mut self) -> Result<Option<ConsoleEvent>> {
        let shared = Arc::clone(&self.shared);
        let mut acted = std::pin::pin!(shared.acted.notified());
        poll_fn(|context| {
            while acted.as_mut().poll(context).is_ready() {
                acted.set(shared.acted.notified());
            }
            loop {
                self.gather()?;
                self.poll_send(context)?;
                if let Some(event) = self.told.pop_front() {
                    return Poll::Ready(Ok(Some(event)));
                }
                let next = std::pin::Pin::new(self.line.socket()?).poll_next(context);
                match next {
                    Poll::Ready(Some(Ok(Message::Binary(data)))) => {
                        self.quiet.as_mut().reset(Instant::now() + QUIET);
                        self.take(&data)?;
                        continue;
                    }
                    Poll::Ready(None | Some(Ok(Message::Close(_)))) => {
                        return Poll::Ready(Ok(None));
                    }
                    Poll::Ready(Some(Ok(_))) => continue,
                    Poll::Ready(Some(Err(why))) => {
                        return Poll::Ready(match broken(why) {
                            Error::Closed => Ok(None),
                            why => Err(why),
                        });
                    }
                    Poll::Pending => {}
                }
                if self.heartbeat.poll_tick(context).is_ready() {
                    self.outgoing.push_back(ClientOp::Heartbeat.encode(&[]));
                } else if self.quiet.as_mut().poll(context).is_ready() {
                    self.quiet.as_mut().reset(Instant::now() + QUIET);
                    lock(&shared.connection).session_mut().request_update(true);
                } else {
                    return Poll::Pending;
                }
            }
        })
        .await
    }

    /// Collects what is to be sent, the vendor's messages first. Not while something still waits: a program can then see
    /// that the controller takes nothing.
    fn gather(&mut self) -> Result<()> {
        if !self.outgoing.is_empty() {
            return Ok(());
        }
        self.outgoing.extend(lock(&self.shared.vendor).drain(..));
        let output = lock(&self.shared.connection).take_output()?;
        self.outgoing.extend(messages(&output));
        Ok(())
    }

    /// Sends what the WebSocket takes. The rest waits, and the task is woken for it.
    fn poll_send(&mut self, context: &mut Context<'_>) -> Result<()> {
        let mut socket = std::pin::Pin::new(self.line.socket()?);
        while !self.outgoing.is_empty() {
            match socket.as_mut().poll_ready(context) {
                Poll::Ready(ready) => ready.map_err(broken)?,
                Poll::Pending => return Ok(()),
            }
            if let Some(message) = self.outgoing.pop_front() {
                let message = Message::binary(message);
                socket.as_mut().start_send(message).map_err(broken)?;
            }
        }
        match socket.poll_flush(context) {
            Poll::Ready(sent) => sent.map_err(broken),
            Poll::Pending => Ok(()),
        }
    }

    fn take(&mut self, message: &[u8]) -> Result<()> {
        if let Some(event) = vendor::read(message) {
            if matches!(&event, ConsoleEvent::ShuttingDown(reason) if reason.is_recoverable()) {
                self.outgoing.push_back(ClientOp::Heartbeat.encode(&[]));
            }
            self.told.push_back(event);
            return Ok(());
        }
        let mut connection = lock(&self.shared.connection);
        connection.receive(message)?;
        while let Some(event) = connection.next_event() {
            self.told.push_back(ConsoleEvent::Desktop(event));
        }
        Ok(())
    }

    /// Lets go of the console, and waits until the controller has heard it.
    ///
    /// # Errors
    ///
    /// [`Error::Closed`] where it could not be told. It may keep the console taken then, until somebody ends the session
    /// with [`Session::reclaim_oem_sessions`] or in the web pages.
    pub async fn close(mut self) -> Result<()> {
        self.line.close().await
    }
}

/// Cuts what a client says into its messages: the vendor's own client sends each in a message of the WebSocket's.
fn messages(mut bytes: &[u8]) -> Vec<Vec<u8>> {
    let mut messages = Vec::new();
    while let Some(&kind) = bytes.first() {
        let size = match kind {
            0 => 20,
            2 => {
                let count = |at: usize| usize::from(bytes.get(at).copied().unwrap_or(0));
                4 + 4 * (count(2) << 8 | count(3))
            }
            3 => 10,
            4 => 8,
            5 => 6,
            _ => bytes.len(),
        };
        let (message, rest) = bytes.split_at(size.min(bytes.len()));
        messages.push(message.to_vec());
        bytes = rest;
    }
    messages
}

#[cfg(test)]
mod tests;
