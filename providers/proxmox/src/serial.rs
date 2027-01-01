//! A machine's serial port and a container's console, by Proxmox's terminal service.
//!
//! After the WebSocket opens, the client says `USER:TICKET` and a new line, and the service answers `OK`. From then on
//! what it sends is the terminal's output as it is, and what it is sent is framed: `0:LENGTH:DATA` for input, the length
//! in bytes; `1:COLUMNS:ROWS:` for the size; `2` as a sign of life, without which it hangs up after a few minutes.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use bohio_api::ask::Nobody;
use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::guatiao::{FromValue, Provider, Schema, ToValue};
use bohio_api::model::{Delivery, Ending, LineModel, SourceInfo, TerminalExit, TerminalOpen};
use bohio_api::vocab::{ending, terminal as word};
use bohio_api::{Asker, Interval, Terminal, TerminalSource, unavailable};
use futures_util::{SinkExt, StreamExt};
use tokio::sync::Notify;
use tokio_tungstenite::tungstenite::Message;

use crate::api::{Access, Api, Failure, Kind, ProxyAnswer, Right, has_serial, sign_in};
use crate::socket::{self, Socket};
use crate::{Cluster, Reach, checked_machine, not_configured, refuse, run, runtime};

/// The most one message of a terminal holds.
const MESSAGE: usize = 1024 * 1024;

/// How much output waits to be read, about, before no more is taken from the node.
const UNREAD: usize = 256 * 1024;

/// How much input waits to be sent, at most, before a write waits.
const UNSENT: usize = 64 * 1024;

/// The most input of one frame: the service reads a frame into a buffer of its own.
const FRAME: usize = 4000;

/// How long the node may take to take what is sent.
const STALL: Duration = Duration::from_secs(10);

/// `[source.<name>]` of the serial port of one machine, or the console of one container. `host`, `node` and `vmid` are
/// needed.
#[derive(ToValue, FromValue, Schema, Debug, Clone)]
#[map(crate = ::bohio_api::guatiao)]
pub struct SerialConfig {
    /// The cluster.
    #[map(flatten)]
    #[schema(title = "Cluster")]
    pub cluster: Cluster,
    /// The node the machine is on.
    #[schema(title = "Node", destination)]
    pub node: String,
    /// The machine's or container's number.
    #[schema(title = "Number", destination)]
    pub vmid: u32,
    /// How often a sign of life is sent. Not zero. Default `30s`, which is what Proxmox's own page does.
    #[map(default = Interval::from_secs(30))]
    #[schema(title = "Sign of life every", advanced)]
    pub keepalive: Interval,
}

impl SerialConfig {
    /// The settings of the terminal of machine `vmid` on `node` of `cluster`.
    #[must_use]
    pub fn new(cluster: Cluster, node: &str, vmid: u32) -> Self {
        Self {
            cluster,
            node: node.to_owned(),
            vmid,
            keepalive: Interval::from_secs(30),
        }
    }
}

struct Settings {
    reach: Reach,
    node: String,
    vmid: u32,
    keepalive: Duration,
}

/// The serial port of a virtual machine, or the console of a container.
#[derive(Default, Provider)]
#[provider(
    TerminalSource,
    id = "proxmox-serial",
    name = "Proxmox VE serial port",
    crate = ::bohio_api::guatiao,
    config = SerialConfig
)]
pub struct Serial {
    config: Option<Settings>,
}

impl TryFrom<SerialConfig> for Serial {
    type Error = ProviderError;

    fn try_from(config: SerialConfig) -> Result<Self, Self::Error> {
        checked_machine(&config.node, config.vmid)?;
        if config.keepalive.get().is_zero() {
            return Err(refuse("keepalive is a time above zero, such as 30s"));
        }
        Ok(Self {
            config: Some(Settings {
                reach: config.cluster.checked()?,
                node: config.node,
                vmid: config.vmid,
                keepalive: config.keepalive.get(),
            }),
        })
    }
}

impl TerminalSource for Serial {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        Ok(SourceInfo::new(
            "proxmox-serial",
            &[word::READ, word::WRITE, word::RESIZE, word::ASKS],
            &[
                word::PROGRAMS,
                word::SIGNALS,
                word::EXIT_STATUS,
                word::BREAK,
                word::LINE,
            ],
        ))
    }

    fn open(&self, request: TerminalOpen) -> Result<Object<dyn Terminal>, ProviderError> {
        self.open_asking(request, Asker::into_object(Nobody))
    }

    fn open_asking(
        &self,
        request: TerminalOpen,
        asker: Object<dyn Asker>,
    ) -> Result<Object<dyn Terminal>, ProviderError> {
        if request.program.is_some() {
            return Err(refuse(
                "Proxmox's terminal starts no program: it is what the machine puts on it",
            ));
        }
        let settings = self.config.as_ref().ok_or_else(not_configured)?;
        let (node, vmid) = (settings.node.as_str(), settings.vmid);
        let machine = format!("machine {vmid} on {node} at {}", settings.reach.machine());
        let label = &machine;
        let (access, kind) = run(|| async move {
            let access = sign_in(&settings.reach, asker).await?;
            let api = Api::new(&access)?;
            let (kind, guest) = api.find(node, vmid).await?;
            if !guest.is_running() {
                return Err(unavailable(&format!("{label} is not running")));
            }
            if kind == Kind::Qemu && !has_serial(&api.pending(node, vmid).await?) {
                return Err(ProviderError::unsupported(&format!(
                    "{label} has no serial port. Add serial0 as a socket, then stop and start it"
                )));
            }
            Ok((access, kind))
        })?;
        let size = match (request.cols, request.rows) {
            (0, _) | (_, 0) => (80, 24),
            size => size,
        };
        let door = Door {
            access,
            node: node.to_owned(),
            kind,
            vmid,
            size,
            keepalive: settings.keepalive,
        };
        Ok(Session::open(door, machine)?.into_object())
    }
}

/// What a connection is made of.
struct Door {
    access: Access,
    node: String,
    kind: Kind,
    vmid: u32,
    size: (u16, u16),
    keepalive: Duration,
}

impl Door {
    /// Fetches a ticket, uses it, and answers the socket with what the terminal printed already.
    async fn open(&self) -> Result<(Socket, Vec<u8>), Failure> {
        let machine = self.access.reach.machine();
        let api = Api::new(&self.access)?;
        let number = self.vmid.to_string();
        // It takes no field at all.
        let answer: ProxyAnswer = api
            .post(
                &["nodes", &self.node, self.kind.path(), &number, "termproxy"],
                "",
                Right::Console,
            )
            .await?;
        let url = api.console(&self.node, self.kind, self.vmid, &answer)?;
        let mut socket = socket::open(&self.access, url, MESSAGE).await?;
        let gone = |why: &str| Failure::Gone(format!("{machine}: {why}"));
        let signed_in = self.access.login.name();
        let user = answer.user.as_deref().unwrap_or(&signed_in);
        let ticket = answer.ticket.as_ref().ok_or_else(|| gone("no ticket"))?;
        let hello = format!("{user}:{}\n", ticket.expose());
        let greeting = async {
            socket
                .send(Message::binary(hello.into_bytes()))
                .await
                .map_err(|_| gone("the terminal's connection broke"))?;
            let mut said = Vec::new();
            while said.len() < 2 {
                match socket.next().await {
                    Some(Ok(message @ (Message::Binary(_) | Message::Text(_)))) => {
                        said.extend_from_slice(&message.into_data());
                    }
                    Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_))) => {}
                    _ => break,
                }
            }
            if !said.starts_with(b"OK") {
                return Err(Failure::Refused(format!(
                    "{machine}: the terminal refused its ticket"
                )));
            }
            said.drain(..2);
            let (cols, rows) = self.size;
            // What runs in the machine draws itself again when it is told a size.
            socket
                .send(Message::binary(size_frame(cols, rows)))
                .await
                .map_err(|_| gone("the terminal's connection broke"))?;
            Ok(said)
        };
        let said = tokio::time::timeout(self.access.reach.limit, greeting)
            .await
            .map_err(|_| gone("the terminal did not answer in time"))??;
        Ok((socket, said))
    }
}

fn size_frame(cols: u16, rows: u16) -> Vec<u8> {
    format!("1:{cols}:{rows}:").into_bytes()
}

fn input_frame(data: &[u8]) -> Vec<u8> {
    let mut frame = format!("0:{}:", data.len()).into_bytes();
    frame.extend_from_slice(data);
    frame
}

#[derive(Default)]
struct State {
    unread: VecDeque<u8>,
    frames: VecDeque<Vec<u8>>,
    /// The bytes of the frames that are not sent yet.
    unsent: usize,
    ended: Option<Ending>,
    /// Whoever opened it lets it go.
    closed: bool,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    /// There is something to send, or an end to make.
    send: Notify,
    /// Output was read.
    room: Notify,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn close(&self) {
        let mut state = self.state();
        state.closed = true;
        state.ended.get_or_insert(Ending {
            why: ending::CLOSED.to_owned(),
            text: None,
        });
        drop(state);
        self.send.notify_one();
        self.changed.notify_all();
    }

    fn lost(&self, why: String) {
        self.state().ended.get_or_insert(Ending {
            why: ending::LOST.to_owned(),
            text: Some(why),
        });
        self.changed.notify_all();
    }

    async fn carry(&self, socket: Socket, keepalive: Duration) {
        let (mut sink, mut stream) = socket.split();
        let reading = async {
            loop {
                while self.state().unread.len() >= UNREAD {
                    self.room.notified().await;
                }
                match stream.next().await {
                    Some(Ok(message @ (Message::Binary(_) | Message::Text(_)))) => {
                        self.state().unread.extend(message.into_data().iter());
                        self.changed.notify_all();
                    }
                    Some(Ok(Message::Close(_))) | None => return "Proxmox closed the terminal",
                    Some(Ok(_)) => {}
                    Some(Err(_)) => return "the terminal's connection broke",
                }
            }
        };
        let writing = async {
            let Some(first) = tokio::time::Instant::now().checked_add(keepalive) else {
                return "the sign of life has no time";
            };
            let mut alive = tokio::time::interval_at(first, keepalive);
            loop {
                loop {
                    let frame = {
                        let mut state = self.state();
                        if state.closed {
                            return "closed";
                        }
                        state.frames.pop_front()
                    };
                    let Some(frame) = frame else { break };
                    let length = frame.len();
                    let sent = sink.send(Message::binary(frame));
                    if !matches!(tokio::time::timeout(STALL, sent).await, Ok(Ok(()))) {
                        return "the node takes nothing any more";
                    }
                    self.state().unsent -= length;
                    self.changed.notify_all();
                }
                tokio::select! {
                    () = self.send.notified() => {}
                    _ = alive.tick() => {
                        let sent = sink.send(Message::binary(b"2".to_vec()));
                        if !matches!(tokio::time::timeout(STALL, sent).await, Ok(Ok(()))) {
                            return "the node takes nothing any more";
                        }
                    }
                }
            }
        };
        let why = tokio::select! {
            why = reading => why,
            why = writing => why,
        };
        self.lost(why.to_owned());
        let _ = tokio::time::timeout(Duration::from_secs(1), sink.close()).await;
    }
}

struct Session {
    machine: String,
    shared: Arc<Shared>,
}

impl Session {
    fn open(door: Door, machine: String) -> Result<Self, ProviderError> {
        let shared = Arc::new(Shared::default());
        let theirs = Arc::clone(&shared);
        let runtime = runtime()?;
        let (opened, answer) = std::sync::mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("proxmox-serial".to_owned())
            .spawn(move || {
                runtime.block_on(async {
                    match door.open().await {
                        Ok((socket, said)) => {
                            theirs.state().unread.extend(said);
                            if opened.send(Ok(())).is_ok() {
                                theirs.carry(socket, door.keepalive).await;
                            }
                        }
                        Err(why) => {
                            let _ = opened.send(Err(ProviderError::from(why)));
                        }
                    }
                });
            })
            .map_err(|why| unavailable(&why.to_string()))?;
        answer
            .recv()
            .map_err(|_| unavailable(&format!("{machine}: the connection broke")))??;
        Ok(Self { machine, shared })
    }

    fn over(&self) -> ProviderError {
        unavailable(&format!("{}: the terminal is over", self.machine))
    }
}

impl Terminal for Session {
    fn read(&self, dst: &mut [u8], wait_ms: u64) -> Result<i64, ProviderError> {
        if dst.is_empty() {
            return Ok(0);
        }
        let (mut state, _) = self
            .shared
            .changed
            .wait_timeout_while(
                self.shared.state(),
                Duration::from_millis(wait_ms),
                |state| state.unread.is_empty() && state.ended.is_none(),
            )
            .unwrap_or_else(PoisonError::into_inner);
        if state.unread.is_empty() {
            return Ok(if state.ended.is_some() { -1 } else { 0 });
        }
        let count = dst.len().min(state.unread.len());
        for (slot, byte) in dst.iter_mut().zip(state.unread.drain(..count)) {
            *slot = byte;
        }
        drop(state);
        self.shared.room.notify_one();
        Ok(i64::try_from(count).unwrap_or(i64::MAX))
    }

    fn write(&self, data: &[u8]) -> Result<u64, ProviderError> {
        let started = Instant::now();
        let mut state = self.shared.state();
        while state.ended.is_none() && state.unsent >= UNSENT {
            let left = STALL.saturating_sub(started.elapsed());
            if left.is_zero() {
                return Err(ProviderError::busy("the node takes nothing at the moment"));
            }
            state = self
                .shared
                .changed
                .wait_timeout(state, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        if state.ended.is_some() {
            return Err(self.over());
        }
        for piece in data.chunks(FRAME) {
            let frame = input_frame(piece);
            state.unsent += frame.len();
            state.frames.push_back(frame);
        }
        drop(state);
        self.shared.send.notify_one();
        Ok(data.len() as u64)
    }

    fn resize(&self, cols: u16, rows: u16) -> Result<(), ProviderError> {
        if cols == 0 || rows == 0 {
            return Err(refuse("a terminal has at least one column and one row"));
        }
        let mut state = self.shared.state();
        if state.ended.is_some() {
            return Err(self.over());
        }
        let frame = size_frame(cols, rows);
        state.unsent += frame.len();
        state.frames.push_back(frame);
        drop(state);
        self.shared.send.notify_one();
        Ok(())
    }

    fn kill(&self) -> Result<TerminalExit, ProviderError> {
        self.shared.close();
        Ok(TerminalExit::default())
    }

    fn exit(&self) -> Result<Option<TerminalExit>, ProviderError> {
        Ok(None)
    }

    fn signal(&self, name: &str) -> Result<Delivery, ProviderError> {
        let _ = name;
        Err(ProviderError::unsupported(
            "Proxmox's terminal sends no signal to what runs in the machine",
        ))
    }

    fn send_break(&self, millis: u64) -> Result<(), ProviderError> {
        let _ = millis;
        Err(ProviderError::unsupported(
            "Proxmox's terminal has no Break to send",
        ))
    }

    fn line(&self) -> Result<LineModel, ProviderError> {
        Err(no_line())
    }

    fn set_line(&self, line: LineModel) -> Result<LineModel, ProviderError> {
        let _ = line;
        Err(no_line())
    }

    fn ending(&self) -> Result<Option<Ending>, ProviderError> {
        Ok(self.shared.state().ended.clone())
    }
}

fn no_line() -> ProviderError {
    ProviderError::unsupported("Proxmox's terminal has no line settings: the port is a virtual one")
}

impl Drop for Session {
    fn drop(&mut self) {
        self.shared.close();
    }
}
