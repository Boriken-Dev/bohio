//! One connection: its bytes, and what both sides agree on while it lasts.

use std::collections::VecDeque;
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use bohio_api::guatiao::library::ProviderError;
use bohio_api::model::{Notice, TerminalExit, TerminalOpen};
use bohio_api::{Terminal, unavailable, vocab};
use coqui_telnet::{Change, Decoder, Event, Negotiator, Side, cmd, opt};
use coqui_transport::tcp::{self, WriteHalf};
use coqui_transport::{Interrupt, Split};

use crate::Reach;
use crate::line::{Line, Told};

/// The longest one read waits, so that a terminal let go of is noticed: on Windows a socket's end does not wake a read.
const LOOK: Duration = Duration::from_millis(100);

/// The terminal's type when the request names none.
const TERM: &str = "xterm-256color";

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the connection is to.
#[derive(Clone, Copy)]
pub(crate) enum Kind {
    /// A machine that speaks telnet, asked for all eight bits when `binary`.
    Terminal { binary: bool },
    /// A serial line whose server takes its settings, in telnet's way.
    Line(Line),
    /// Bytes and nothing else.
    Raw,
}

/// What arrives.
struct Arriving {
    stream: TcpStream,
    decoder: Decoder,
    /// Read and not yet taken.
    ready: VecDeque<u8>,
    ended: bool,
}

/// What both sides agreed on.
struct Agreed {
    options: Negotiator,
    columns: u16,
    rows: u16,
    /// What the server of a line said it set.
    told: Told,
    /// The server takes no settings.
    unsettled: bool,
    /// What a person was told last of how the line is set.
    said: String,
}

/// The locks are taken in the order they stand here.
pub(crate) struct Session {
    machine: String,
    kind: Kind,
    term: String,
    arriving: Mutex<Arriving>,
    agreed: Mutex<Agreed>,
    leaving: Mutex<WriteHalf>,
    interrupt: Option<Interrupt>,
    closed: AtomicBool,
}

impl Session {
    pub(crate) fn open(
        config: &Reach,
        kind: Kind,
        request: &TerminalOpen,
    ) -> Result<Self, ProviderError> {
        let machine = if config.host.contains(':') {
            format!("[{}]:{}", config.host, config.port)
        } else {
            format!("{}:{}", config.host, config.port)
        };
        let gone = |why: std::io::Error| unavailable(&format!("{machine}: {why}"));
        let (host, port) = &config.dialled;
        let places = (host.as_str(), *port).to_socket_addrs().map_err(gone)?;
        let stream = tcp::Connector::new(places)
            .connect(config.connect_timeout.get())
            .map_err(gone)?;
        stream
            .set_write_timeout(Some(config.write_stall.get()))
            .map_err(gone)?;
        // On Windows a copy of a socket that was connected with a time limit cannot always be shut down (`NotConnected`), and
        // the machine then hears nothing of the end. Once the socket was asked for its peer, every copy can.
        let _ = stream.peer_addr();
        let halves = stream.split().map_err(gone)?;
        let mut options = Negotiator::new();
        let offers = offers(&mut options, kind);
        let term = request
            .env
            .iter()
            .find(|each| each.name == "TERM")
            .and_then(|each| each.value.clone())
            .filter(|term| !term.is_empty())
            .unwrap_or_else(|| TERM.to_owned());
        let session = Self {
            machine,
            kind,
            term,
            arriving: Mutex::new(Arriving {
                stream: halves.reader,
                decoder: Decoder::new(),
                ready: VecDeque::new(),
                ended: false,
            }),
            agreed: Mutex::new(Agreed {
                options,
                columns: request.cols,
                rows: request.rows,
                told: Told::default(),
                unsettled: false,
                said: String::new(),
            }),
            leaving: Mutex::new(halves.writer),
            interrupt: halves.interrupt,
            closed: AtomicBool::new(false),
        };
        session.send(&offers)?;
        Ok(session)
    }

    /// Sends all of `bytes`. A command cut short would be taken for something else, so a failure ends the connection.
    fn send(&self, bytes: &[u8]) -> Result<(), ProviderError> {
        let sent = lock(&self.leaving).write_all(bytes);
        sent.map_err(|why| {
            self.close();
            match why.kind() {
                ErrorKind::TimedOut | ErrorKind::WouldBlock => {
                    unavailable(&format!("{} takes nothing any more", self.machine))
                }
                _ => unavailable(&format!("{}: {why}", self.machine)),
            }
        })
    }

    fn close(&self) {
        self.closed.store(true, Ordering::Release);
        if let Some(interrupt) = &self.interrupt {
            interrupt.interrupt();
        }
    }

    /// Waits up to `limit` for the server to say how it set the line.
    ///
    /// # Errors
    ///
    /// When it takes no settings. One that has the line in another way is told in [`Terminal::notices`].
    pub(crate) fn settle(&self, limit: Duration) -> Result<(), ProviderError> {
        let Kind::Line(line) = self.kind else {
            return Ok(());
        };
        let end = Instant::now() + limit;
        let mut arriving = lock(&self.arriving);
        loop {
            let agreed = lock(&self.agreed);
            let left = end.saturating_duration_since(Instant::now());
            let whole = line.open_ones(&agreed.told).is_empty();
            if whole || agreed.unsettled || left.is_zero() {
                if !agreed.options.local_enabled(opt::COM_PORT_OPTION) {
                    return Err(ProviderError::unsupported(&format!(
                        "{} takes no settings for a serial line (RFC 2217). It may pass on the line's bytes alone",
                        self.machine
                    )));
                }
                return Ok(());
            }
            drop(agreed);
            self.fill(&mut arriving, left)?;
            if arriving.ended {
                let mut words = format!("{} hung up before the line was set", self.machine);
                // A server prints why, such as a line that somebody else has.
                let printed: Vec<u8> = arriving.ready.iter().copied().take(200).collect();
                let printed = String::from_utf8_lossy(&printed).replace(char::is_control, " ");
                if !printed.trim().is_empty() {
                    words = format!("{words}. It says: {}", printed.trim());
                }
                return Err(unavailable(&words));
            }
        }
    }

    /// Reads once, waiting up to `left` and no longer than [`LOOK`].
    fn fill(&self, arriving: &mut Arriving, left: Duration) -> Result<(), ProviderError> {
        let mut read = [0; 4096];
        // A time of zero would wait for ever.
        let wait = left.clamp(Duration::from_millis(1), LOOK);
        let taken = arriving
            .stream
            .set_read_timeout(Some(wait))
            .and_then(|()| arriving.stream.read(&mut read));
        match taken {
            Ok(0) => arriving.ended = true,
            Ok(count) => {
                if let Err(why) = self.take(arriving, &read[..count]) {
                    arriving.ended = true;
                    return Err(why);
                }
            }
            Err(why) => match why.kind() {
                ErrorKind::TimedOut | ErrorKind::WouldBlock | ErrorKind::Interrupted => {}
                _ if self.closed.load(Ordering::Acquire) => arriving.ended = true,
                _ => {
                    arriving.ended = true;
                    return Err(unavailable(&format!("{}: {why}", self.machine)));
                }
            },
        }
        Ok(())
    }

    /// Takes in what was read: the terminal's bytes to `ready`, and an answer to what the machine asks.
    fn take(&self, arriving: &mut Arriving, read: &[u8]) -> Result<(), ProviderError> {
        if matches!(self.kind, Kind::Raw) {
            arriving.ready.extend(read);
            return Ok(());
        }
        for event in arriving.decoder.feed(read) {
            match event {
                Event::Data(bytes) => arriving.ready.extend(bytes),
                Event::Negotiation { command, option } => {
                    let mut agreed = lock(&self.agreed);
                    let mut answer = Vec::new();
                    let change = agreed.options.receive(command, option, &mut answer);
                    // A machine that agrees to be told the size waits for it.
                    if let Some(Change {
                        side: Side::Local,
                        option: opt::NAWS,
                        enabled: true,
                    }) = change
                    {
                        answer.extend(agreed.size());
                    }
                    if let (Kind::Line(line), opt::COM_PORT_OPTION) = (self.kind, option) {
                        if change.is_some_and(|change| change.enabled) {
                            answer.extend(line.asked());
                        }
                        agreed.unsettled |= command == cmd::DONT;
                    }
                    if !answer.is_empty() {
                        self.send(&answer)?;
                    }
                }
                Event::Subnegotiation { option, body } if option == opt::COM_PORT_OPTION => {
                    lock(&self.agreed).told.take(&body);
                }
                Event::Subnegotiation { option, body } => {
                    let asked = option == opt::TERMINAL_TYPE && body.first() == Some(&opt::SEND);
                    if asked && lock(&self.agreed).options.local_enabled(option) {
                        // One name, given again each time it is asked, is also how a list of them ends (RFC 1091).
                        let mut name = vec![opt::IS];
                        name.extend_from_slice(self.term.as_bytes());
                        self.send(&coqui_telnet::subnegotiation(option, &name))?;
                    }
                }
                Event::Command(_) => {}
            }
        }
        Ok(())
    }
}

impl Agreed {
    /// The size as the machine is told it (RFC 1073).
    fn size(&self) -> Vec<u8> {
        let ([wide, narrow], [high, low]) = (self.columns.to_be_bytes(), self.rows.to_be_bytes());
        coqui_telnet::subnegotiation(opt::NAWS, &[wide, narrow, high, low])
    }
}

/// Sets what is agreed to, and answers the bytes that ask for it.
fn offers(options: &mut Negotiator, kind: Kind) -> Vec<u8> {
    let mut asked = Vec::new();
    let binary = match kind {
        Kind::Raw => return asked,
        Kind::Line(_) => {
            options.request_local(opt::COM_PORT_OPTION, &mut asked);
            for option in [opt::BINARY, opt::SUPPRESS_GO_AHEAD] {
                options.request_local(option, &mut asked);
                options.request_remote(option, &mut asked);
            }
            return asked;
        }
        Kind::Terminal { binary } => binary,
    };
    // Without this a machine may hold back what it prints until it is its turn.
    options.request_local(opt::SUPPRESS_GO_AHEAD, &mut asked);
    options.request_remote(opt::SUPPRESS_GO_AHEAD, &mut asked);
    // The machine echoes, and stops while a password is typed.
    options.request_remote(opt::ECHO, &mut asked);
    options.request_local(opt::TERMINAL_TYPE, &mut asked);
    options.request_local(opt::NAWS, &mut asked);
    options.accept_remote(opt::BINARY);
    if binary {
        options.request_local(opt::BINARY, &mut asked);
        options.request_remote(opt::BINARY, &mut asked);
    }
    asked
}

impl Terminal for Session {
    fn read(&self, dst: &mut [u8], wait_ms: u64) -> Result<i64, ProviderError> {
        if dst.is_empty() {
            return Ok(0);
        }
        let end = Instant::now().checked_add(Duration::from_millis(wait_ms));
        let mut arriving = lock(&self.arriving);
        loop {
            if !arriving.ready.is_empty() {
                let count = dst.len().min(arriving.ready.len());
                for (slot, byte) in dst.iter_mut().zip(arriving.ready.drain(..count)) {
                    *slot = byte;
                }
                return Ok(i64::try_from(count).unwrap_or(i64::MAX));
            }
            if arriving.ended || self.closed.load(Ordering::Acquire) {
                arriving.ended = true;
                return Ok(-1);
            }
            let left = end.map_or(LOOK, |end| end.saturating_duration_since(Instant::now()));
            self.fill(&mut arriving, left)?;
            if left.is_zero() && arriving.ready.is_empty() && !arriving.ended {
                return Ok(0);
            }
        }
    }

    fn write(&self, data: &[u8]) -> Result<u64, ProviderError> {
        if self.closed.load(Ordering::Acquire) {
            return Err(unavailable("the connection is over"));
        }
        let binary = lock(&self.agreed).options.local_enabled(opt::BINARY);
        match self.kind {
            Kind::Raw => self.send(data)?,
            // A line has every byte as it is: a Return with something behind it would be two.
            Kind::Line(_) => self.send(&coqui_telnet::escape(data))?,
            Kind::Terminal { .. } if binary => self.send(&coqui_telnet::escape(data))?,
            Kind::Terminal { .. } => self.send(&coqui_telnet::escape_nvt(data))?,
        }
        Ok(data.len() as u64)
    }

    fn resize(&self, cols: u16, rows: u16) -> Result<(), ProviderError> {
        if !matches!(self.kind, Kind::Terminal { .. }) {
            return Err(ProviderError::unsupported("a serial line has no size"));
        }
        let mut agreed = lock(&self.agreed);
        (agreed.columns, agreed.rows) = (cols, rows);
        if !agreed.options.local_enabled(opt::NAWS) {
            // It is kept: a machine that agrees later is told then.
            return Err(ProviderError::unsupported(
                "the machine did not ask for the terminal's size",
            ));
        }
        self.send(&agreed.size())
    }

    fn kill(&self) -> Result<TerminalExit, ProviderError> {
        self.close();
        Ok(TerminalExit::default())
    }

    fn exit(&self) -> Result<Option<TerminalExit>, ProviderError> {
        Ok(None)
    }

    fn notices(&self) -> Result<Vec<Notice>, ProviderError> {
        let Kind::Line(line) = self.kind else {
            return Ok(Vec::new());
        };
        let mut agreed = lock(&self.agreed);
        let open = line.open_ones(&agreed.told).join(", ");
        let words = match line.differs(&agreed.told) {
            Some(words) => format!("{} has the line with {words}", self.machine),
            None if open.is_empty() => return Ok(Vec::new()),
            None => format!("{} does not say how it set {open}", self.machine),
        };
        if words == agreed.said {
            return Ok(Vec::new());
        }
        agreed.said.clone_from(&words);
        Ok(vec![Notice {
            severity: vocab::severity::WARNING.to_owned(),
            code: "line_settings".to_owned(),
            text: words,
        }])
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.close();
    }
}
