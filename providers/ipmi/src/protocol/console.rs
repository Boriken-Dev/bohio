//! The serial console of a controller, open. A thread of its own receives: what the console prints is kept until it is
//! read, what is typed is sent until it is acknowledged, and a quiet session is asked something so that it lasts.
//!
//! The controller ends a session it has heard nothing from for about a minute, and one that is left open keeps the console
//! from everybody else.

use alloc::collections::VecDeque;
use alloc::sync::Arc;
use core::time::Duration;
use std::io::ErrorKind;
use std::net::UdpSocket;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::Instant;

use super::Error;
use super::message;
use super::packet::kind;
use super::session::{
    Access, DATAGRAM, Session, Timing, Wire, deactivate_console, end_session, receive, send,
};
use super::sol::{Link, Transmit};

/// The most typed characters that wait to be sent; a write waits while they are this many.
const TYPED: usize = 64 * 1024;
/// The most output kept for a reader; what does not fit is not acknowledged, and the controller sends it again.
const PRINTED: usize = 1024 * 1024;
/// The longest one wait lasts, so that the end is noticed.
const LOOK: Duration = Duration::from_millis(100);
/// How often a new session tries for a console that may be held by the one before it.
const AGAIN: u32 = 2;

/// Why a console is over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Over {
    /// [`Console::close`] ended it.
    Closed,
    /// The controller ended it: somebody else took it, or it was switched off.
    Taken,
    /// The controller stopped answering.
    Lost,
    Network(ErrorKind),
}

/// Something the reader should be told, while the console goes on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Trouble {
    /// The controller lost some of the console's output.
    Overrun,
    /// The controller did not take what was typed.
    NotTyped,
}

/// What a read brought.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Read {
    Printed(usize),
    /// Nothing within the wait.
    Idle,
    /// The console was over before, and this was said.
    End,
    /// The console is over. Answered once.
    Over(Over),
}

/// Why a Break was not sent.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum BreakFailed {
    Over(Over),
    NotTaken,
}

/// The question that keeps the session: its number, and how often it was sent.
struct Probe {
    number: u8,
    sends: u32,
    at: Instant,
    heard: bool,
}

struct State {
    wire: Wire,
    link: Link,
    printed: VecDeque<u8>,
    over: Option<Over>,
    closed: bool,
    told: bool,
    troubles: Vec<Trouble>,
    probe: Option<Probe>,
    probe_due: Instant,
}

impl State {
    fn note(&mut self, trouble: Trouble) {
        if !self.troubles.contains(&trouble) {
            self.troubles.push(trouble);
        }
    }
}

struct Shared {
    socket: UdpSocket,
    timing: Timing,
    keepalive: Duration,
    state: Mutex<State>,
    changed: Condvar,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    fn wait<'a>(&self, state: MutexGuard<'a, State>, limit: Duration) -> MutexGuard<'a, State> {
        self.changed
            .wait_timeout(state, limit)
            .unwrap_or_else(PoisonError::into_inner)
            .0
    }

    /// Sends a packet of the session. One that cannot be sent is one that is lost, and is sent again like any other.
    fn put(&self, state: &State, kind: u8, payload: &[u8]) {
        let _ = send(&self.socket, &state.wire.seal(kind, payload));
    }

    fn ask(&self, state: &State, number: u8) {
        let question = message::request(message::APP, message::GET_DEVICE_ID, number, &[]);
        self.put(state, kind::IPMI, &question);
    }

    /// Does what is due at `now`.
    fn tick(&self, state: &mut State, now: Instant) {
        if state.over.is_some() {
            return;
        }
        loop {
            match state.link.transmit(now) {
                Transmit::Idle => break,
                Transmit::Send(payload) => {
                    self.put(state, kind::SOL, &payload);
                    break;
                }
                Transmit::Dropped => state.note(Trouble::NotTyped),
                Transmit::Lost => {
                    state.over = Some(Over::Lost);
                    return;
                }
            }
        }
        match &mut state.probe {
            None if now >= state.probe_due => {
                let number = state.wire.number();
                state.probe = Some(Probe {
                    number,
                    sends: 1,
                    at: now,
                    heard: false,
                });
                self.ask(state, number);
            }
            Some(probe) if now >= probe.at + self.timing.timeout => {
                if probe.sends < self.timing.sends {
                    probe.sends += 1;
                    probe.at = now;
                    let number = probe.number;
                    self.ask(state, number);
                } else if probe.heard {
                    state.probe = None;
                    state.probe_due = now + self.keepalive;
                } else {
                    state.over = Some(Over::Lost);
                }
            }
            _ => {}
        }
    }

    /// Takes in a datagram. One that the controller did not sign is left aside.
    fn take(&self, datagram: &[u8]) {
        let mut state = lock(&self.state);
        if state.over.is_some() {
            return;
        }
        let Some(opened) = state.wire.open(datagram) else {
            return;
        };
        let now = Instant::now();
        state.link.heard();
        if let Some(probe) = &mut state.probe {
            probe.heard = true;
        }
        match opened.kind {
            kind::IPMI => {
                let answered = message::answer(&opened.payload).is_some_and(|answer| {
                    state.probe.as_ref().is_some_and(|probe| {
                        answer.command == message::GET_DEVICE_ID && answer.number == probe.number
                    })
                });
                if answered {
                    state.probe = None;
                    state.probe_due = now + self.keepalive;
                }
            }
            kind::SOL => {
                let room = PRINTED.saturating_sub(state.printed.len());
                let received = state
                    .link
                    .receive(opened.sequence, &opened.payload, room, now);
                state.printed.extend(received.printed);
                if let Some(reply) = &received.reply {
                    self.put(&state, kind::SOL, reply);
                }
                if received.overrun {
                    state.note(Trouble::Overrun);
                }
                if received.dropped {
                    state.note(Trouble::NotTyped);
                }
                if received.deactivated {
                    state.over = Some(Over::Taken);
                }
            }
            _ => {}
        }
        self.tick(&mut state, now);
        self.changed.notify_all();
    }

    /// Receives until the console is over.
    fn pump(&self) {
        let mut buffer = vec![0; DATAGRAM];
        loop {
            let wait = {
                let mut state = lock(&self.state);
                let now = Instant::now();
                self.tick(&mut state, now);
                if state.over.is_some() {
                    self.changed.notify_all();
                    return;
                }
                let next = state.link.deadline();
                next.map_or(LOOK, |next| next.saturating_duration_since(now).min(LOOK))
            };
            let received = self
                .socket
                .set_read_timeout(Some(wait.max(Duration::from_millis(1))))
                .map_err(|why| Error::Network(why.kind()))
                .and_then(|()| receive(&self.socket, &mut buffer));
            match received {
                Ok(Some(count)) => self.take(&buffer[..count]),
                Ok(None) => {}
                Err(why) => {
                    let kind = match why {
                        Error::Network(kind) => kind,
                        _ => ErrorKind::Other,
                    };
                    lock(&self.state).over.get_or_insert(Over::Network(kind));
                    self.changed.notify_all();
                    return;
                }
            }
        }
    }
}

/// An open serial console. It is ended by [`Console::close`], or by being dropped.
pub(crate) struct Console {
    shared: Arc<Shared>,
    pump: Mutex<Option<JoinHandle<()>>>,
}

impl Console {
    /// Signs in and opens the console. A console that somebody else has is left to them: [`Error::ConsoleBusy`].
    pub(crate) fn open(
        host: &str,
        port: u16,
        access: &Access<'_>,
        timing: Timing,
        keepalive: Duration,
    ) -> Result<Self, Error> {
        let mut session = Session::connect(host, port, access, timing)?;
        let (mut activated, mut resent) = session.activate_console();
        for _ in 0..AGAIN {
            if !(resent && activated == Err(Error::ConsoleBusy)) {
                break;
            }
            // The first answer may have been lost, and the console be this session's. Leaving releases only our own.
            session.close_surely();
            session = Session::connect(host, port, access, timing)?;
            (activated, resent) = session.activate_console();
        }
        let chunk = match activated {
            Ok(chunk) => chunk,
            Err(why) => {
                session.close();
                return Err(why);
            }
        };
        let (socket, wire, timing) = session.into_parts();
        let shared = Arc::new(Shared {
            socket,
            timing,
            keepalive,
            state: Mutex::new(State {
                wire,
                link: Link::new(chunk, timing.timeout, timing.sends),
                printed: VecDeque::new(),
                over: None,
                closed: false,
                told: false,
                troubles: Vec::new(),
                probe: None,
                probe_due: Instant::now() + keepalive,
            }),
            changed: Condvar::new(),
        });
        let pumping = Arc::clone(&shared);
        let pump = std::thread::Builder::new()
            .name("ipmi-console".to_owned())
            .spawn(move || pumping.pump());
        match pump {
            Ok(pump) => Ok(Self {
                shared,
                pump: Mutex::new(Some(pump)),
            }),
            Err(why) => {
                let state = lock(&shared.state);
                end_session(&shared.socket, &state.wire, timing.leaving());
                Err(Error::Network(why.kind()))
            }
        }
    }

    /// Takes printed characters into `dst`, waiting up to `wait` for some.
    pub(crate) fn read(&self, dst: &mut [u8], wait: Duration) -> Read {
        let shared = &self.shared;
        let until = Instant::now().checked_add(wait);
        let mut state = lock(&shared.state);
        loop {
            if !state.printed.is_empty() {
                let count = dst.len().min(state.printed.len());
                for (slot, byte) in dst.iter_mut().zip(state.printed.drain(..count)) {
                    *slot = byte;
                }
                return Read::Printed(count);
            }
            if state.closed {
                return Read::End;
            }
            if let Some(over) = state.over {
                if core::mem::replace(&mut state.told, true) {
                    return Read::End;
                }
                return Read::Over(over);
            }
            let left = until.map_or(LOOK, |until| {
                until.saturating_duration_since(Instant::now())
            });
            if left.is_zero() {
                return Read::Idle;
            }
            state = shared.wait(state, left.min(LOOK));
        }
    }

    /// Types `data`, waiting while too much waits to be sent. Answers the characters taken, all of them unless the
    /// console ends meanwhile.
    pub(crate) fn write(&self, data: &[u8]) -> Result<usize, Over> {
        let shared = &self.shared;
        let mut state = lock(&shared.state);
        let mut taken = 0;
        loop {
            if let Some(over) = state.over {
                return if taken > 0 { Ok(taken) } else { Err(over) };
            }
            let room = TYPED.saturating_sub(state.link.waiting());
            let count = room.min(data.len() - taken);
            if count > 0 {
                state.link.push(&data[taken..taken + count]);
                taken += count;
                shared.tick(&mut state, Instant::now());
            }
            if taken == data.len() {
                return Ok(taken);
            }
            state = shared.wait(state, LOOK);
        }
    }

    /// Asks the controller for a Break on the serial line, behind what was typed, and waits until it has taken that. How
    /// long the Break lasts is the controller's.
    pub(crate) fn send_break(&self) -> Result<(), BreakFailed> {
        let shared = &self.shared;
        let mut state = lock(&shared.state);
        if let Some(over) = state.over {
            return Err(BreakFailed::Over(over));
        }
        let number = state.link.push_break();
        shared.tick(&mut state, Instant::now());
        loop {
            match state.link.broke(number) {
                Some(true) => return Ok(()),
                Some(false) => return Err(BreakFailed::NotTaken),
                None => {}
            }
            if let Some(over) = state.over {
                return Err(BreakFailed::Over(over));
            }
            state = shared.wait(state, LOOK);
        }
    }

    /// What there is to tell since this was last asked.
    pub(crate) fn troubles(&self) -> Vec<Trouble> {
        core::mem::take(&mut lock(&self.shared.state).troubles)
    }

    /// Why the console is over, unless [`Console::close`] is what ended it.
    pub(crate) fn over(&self) -> Option<Over> {
        lock(&self.shared.state)
            .over
            .filter(|over| *over != Over::Closed)
    }

    /// Ends the console and the session on the controller, waiting briefly for it to say so.
    pub(crate) fn close(&self) {
        let Some(pump) = lock(&self.pump).take() else {
            return;
        };
        let shared = &self.shared;
        let was = {
            let mut state = lock(&shared.state);
            state.closed = true;
            let was = state.over;
            state.over.get_or_insert(Over::Closed);
            was
        };
        shared.changed.notify_all();
        // The thread must be gone first: two receivers on one socket would take each other's answers.
        let _ = pump.join();
        let state = lock(&shared.state);
        let mut timing = shared.timing.leaving();
        if matches!(was, Some(Over::Lost | Over::Network(_))) {
            // It is told all the same, in case only its answers are lost, and is not waited for.
            timing = Timing {
                timeout: Duration::from_millis(50),
                sends: 1,
            };
        }
        // A console that the controller ended may be somebody else's by now, and is not to be ended for them.
        if was != Some(Over::Taken) {
            deactivate_console(&shared.socket, &state.wire, timing);
        }
        end_session(&shared.socket, &state.wire, timing);
    }
}

impl Drop for Console {
    fn drop(&mut self) {
        self.close();
    }
}
