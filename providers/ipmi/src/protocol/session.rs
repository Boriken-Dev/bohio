//! A session on a management controller: finding it, signing in, commands and their answers, and leaving.

use core::cell::Cell;
use core::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use core::time::Duration;
use std::io::ErrorKind;
use std::net::{ToSocketAddrs, UdpSocket};
use std::time::Instant;

use super::crypto::{Keys, Suite};
use super::message::{self, Answer};
use super::packet::{self, Opened, kind};
use super::rakp::{self, Handshake};
use super::{Error, PASSWORD_BYTES, USER_BYTES, rmcp};

/// Room for any datagram, so that none is cut off.
pub(super) const DATAGRAM: usize = 65_535;

/// The longest one send of a command that leaves is waited for.
const LEAVING: Duration = Duration::from_secs(1);
/// The characters a packet to the console carries where the controller does not say.
const CHUNK: usize = 128;

/// How long one answer is waited for, and how often a request is sent before it is given up.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Timing {
    pub(crate) timeout: Duration,
    pub(crate) sends: u32,
}

impl Timing {
    /// For what ends a session: whoever closes is not made to wait long for a controller that is gone.
    pub(super) fn leaving(self) -> Self {
        Self {
            timeout: self.timeout.min(LEAVING),
            sends: self.sends.min(3),
        }
    }
}

/// The privilege a session works at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Level {
    User = 2,
    Operator = 3,
    Administrator = 4,
}

/// Who signs in. It has no `Debug`.
#[derive(Clone, Copy)]
pub(crate) struct Account<'a> {
    pub(crate) user: &'a str,
    pub(crate) password: &'a [u8],
}

/// What a session is asked for.
#[derive(Clone, Copy)]
pub(crate) struct Access<'a> {
    pub(crate) account: Account<'a>,
    pub(crate) level: Level,
    /// `None` takes suite 17, and 3 from a controller that does not offer 17.
    pub(crate) suite: Option<Suite>,
}

/// What the chassis is told to do (table 28-4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Chassis {
    Off = 0,
    On = 1,
    Cycle = 2,
    Reset = 3,
    SoftOff = 5,
}

/// What a signed-in session numbers and signs its packets with.
pub(super) struct Wire {
    keys: Keys,
    console: u32,
    controller: u32,
    sequence: Cell<u32>,
    number: Cell<u8>,
}

impl Wire {
    /// `payload` as the next packet of the session.
    pub(super) fn seal(&self, kind: u8, payload: &[u8]) -> Vec<u8> {
        // 0 is what a packet outside a session has.
        let sequence = self.sequence.get().checked_add(1).unwrap_or(1);
        self.sequence.set(sequence);
        packet::seal(&self.keys, kind, self.controller, sequence, payload)
    }

    pub(super) fn open(&self, datagram: &[u8]) -> Option<Opened> {
        packet::open(&self.keys, self.console, datagram)
    }

    /// The number of the next command.
    pub(super) fn number(&self) -> u8 {
        let number = (self.number.get() + 1) & 0x3F;
        self.number.set(number);
        number
    }
}

/// Sends `datagram`. A controller that refused an earlier one is heard of here, and is only silence.
pub(super) fn send(socket: &UdpSocket, datagram: &[u8]) -> Result<(), Error> {
    match socket.send(datagram) {
        Err(why)
            if !matches!(
                why.kind(),
                ErrorKind::ConnectionRefused | ErrorKind::ConnectionReset
            ) =>
        {
            Err(Error::Network(why.kind()))
        }
        _ => Ok(()),
    }
}

/// One datagram, if one comes within the socket's read timeout.
pub(super) fn receive(socket: &UdpSocket, buffer: &mut [u8]) -> Result<Option<usize>, Error> {
    match socket.recv(buffer) {
        Ok(count) => Ok(Some(count)),
        Err(why) => match why.kind() {
            ErrorKind::TimedOut | ErrorKind::WouldBlock | ErrorKind::Interrupted => Ok(None),
            // The machine said that nothing listens. It is silence, and must not be spun on.
            ErrorKind::ConnectionRefused | ErrorKind::ConnectionReset => {
                std::thread::sleep(Duration::from_millis(10));
                Ok(None)
            }
            other => Err(Error::Network(other)),
        },
    }
}

/// Sends what `datagrams` makes until `answer` takes something that comes back, at most `timing.sends` times. Answers
/// what it took, and how often it sent.
///
/// [`Error::Silent`] when nothing was taken.
fn exchange<T>(
    socket: &UdpSocket,
    timing: Timing,
    mut datagrams: impl FnMut() -> Vec<Vec<u8>>,
    mut answer: impl FnMut(&[u8]) -> Option<T>,
) -> Result<(T, u32), Error> {
    let mut buffer = vec![0; DATAGRAM];
    for sends in 1..=timing.sends {
        for datagram in datagrams() {
            send(socket, &datagram)?;
        }
        let until = Instant::now() + timing.timeout;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            socket
                .set_read_timeout(Some(left.max(Duration::from_millis(1))))
                .map_err(|why| Error::Network(why.kind()))?;
            if let Some(count) = receive(socket, &mut buffer)?
                && let Some(taken) = answer(&buffer[..count])
            {
                return Ok((taken, sends));
            }
        }
    }
    Err(Error::Silent)
}

/// A command of the session and its answer, whatever its completion code, and how often it was sent.
pub(super) fn command(
    socket: &UdpSocket,
    wire: &Wire,
    timing: Timing,
    function: u8,
    command: u8,
    data: &[u8],
) -> Result<(Answer, u32), Error> {
    let number = wire.number();
    let request = message::request(function, command, number, data);
    exchange(
        socket,
        timing,
        || vec![wire.seal(kind::IPMI, &request)],
        |datagram| {
            let opened = wire.open(datagram)?;
            if opened.kind != kind::IPMI {
                return None;
            }
            let answer = message::answer(&opened.payload)?;
            let ours = answer.function == function | 1
                && answer.command == command
                && answer.number == number;
            ours.then_some(answer)
        },
    )
    .map_err(|why| match why {
        Error::Silent => Error::Lost,
        other => other,
    })
}

/// Ends the console of the session, if it has one.
pub(super) fn deactivate_console(socket: &UdpSocket, wire: &Wire, timing: Timing) {
    // Payload type SOL, instance 1. Nothing is to be done about a failure: the session ends too.
    let data = [kind::SOL, 1, 0, 0, 0, 0];
    let _ = command(
        socket,
        wire,
        timing,
        message::APP,
        message::DEACTIVATE_PAYLOAD,
        &data,
    );
}

/// Ends the session on the controller.
pub(super) fn end_session(socket: &UdpSocket, wire: &Wire, timing: Timing) {
    let data = wire.controller.to_le_bytes();
    let _ = command(
        socket,
        wire,
        timing,
        message::APP,
        message::CLOSE_SESSION,
        &data,
    );
}

/// The answer's data when the command was done.
fn done(command: &'static str, answer: Answer) -> Result<Vec<u8>, Error> {
    match answer.completion {
        0 => Ok(answer.data),
        0xD4 => Err(Error::Privilege),
        code => Err(Error::Completion { command, code }),
    }
}

/// A socket that hears `host` and nobody else.
fn socket(host: &str, port: u16) -> Result<UdpSocket, Error> {
    let network = |why: std::io::Error| Error::Network(why.kind());
    let place = (host, port)
        .to_socket_addrs()
        .map_err(network)?
        .next()
        .ok_or(Error::Network(ErrorKind::NotFound))?;
    // What is on this machine is reached from the loopback address, and no other is opened for it.
    let from = match place.ip() {
        ip if ip.is_loopback() => ip,
        IpAddr::V4(_) => Ipv4Addr::UNSPECIFIED.into(),
        IpAddr::V6(_) => Ipv6Addr::UNSPECIFIED.into(),
    };
    let socket = UdpSocket::bind((from, 0)).map_err(network)?;
    socket.connect(place).map_err(network)?;
    Ok(socket)
}

/// Whether a controller answers there, and can be signed in to with IPMI 2.0.
fn find(socket: &UdpSocket, level: Level, timing: Timing) -> Result<(), Error> {
    // This channel, with the fields IPMI 2.0 added.
    let ask = message::request(
        message::APP,
        message::GET_AUTHENTICATION,
        0,
        &[0x8E, level as u8],
    );
    let both = vec![rmcp::ping(rand::random()), packet::wrap_v15(&ask)];
    let mut pong = false;
    let answer = exchange(
        socket,
        timing,
        || both.clone(),
        |datagram| {
            if rmcp::pong(datagram).is_some() {
                pong = true;
                return None;
            }
            let answer = message::answer(packet::open_v15(datagram)?)?;
            let ours = answer.function == message::APP | 1
                && answer.command == message::GET_AUTHENTICATION;
            ours.then_some(answer)
        },
    );
    let data = match answer {
        // A controller that knows only IPMI 1.5 does not know the question.
        Ok((answer, _)) if answer.completion == 0xCC => return Err(Error::NotIpmi2),
        Ok((answer, _)) => done("asking how to sign in", answer)?,
        Err(Error::Silent) if pong => return Err(Error::NoLan),
        Err(why) => return Err(why),
    };
    let [_channel, types, status, extended, ..] = data[..] else {
        return Err(Error::Malformed("how to sign in"));
    };
    if types & 0x80 == 0 || extended & 0x02 == 0 {
        return Err(Error::NotIpmi2);
    }
    if status & 0x20 != 0 {
        return Err(Error::KeyNeeded);
    }
    Ok(())
}

/// The status an Open Session request was refused with.
fn not_opened(status: u8, suite: Suite) -> Error {
    match status {
        0x01 => Error::NoSlot,
        // An algorithm, or the three together, that it does not have.
        0x04..=0x07 | 0x10 | 0x11 => Error::SuiteRefused(suite.number()),
        0x09..=0x0B => Error::Privilege,
        status => Error::Status {
            step: "opening a session",
            status,
        },
    }
}

/// The status a RAKP message was refused with.
fn not_signed_in(status: u8) -> Error {
    match status {
        0x01 => Error::NoSlot,
        0x09..=0x0B => Error::Privilege,
        0x0D => Error::NoSuchUser,
        0x0F => Error::WrongPassword,
        status => Error::Status {
            step: "signing in",
            status,
        },
    }
}

/// Sends a message of the sign-in, its payload type and payload, until `read` takes the answer of type `expected`.
fn ask<T>(
    socket: &UdpSocket,
    timing: Timing,
    (sent, payload): (u8, &[u8]),
    expected: u8,
    mut read: impl FnMut(&[u8]) -> Option<T>,
) -> Result<T, Error> {
    let datagram = packet::plain(sent, payload);
    let answered = exchange(
        socket,
        timing,
        || vec![datagram.clone()],
        |datagram| {
            let (kind, payload) = packet::open_plain(datagram)?;
            if kind != expected {
                return None;
            }
            read(payload)
        },
    );
    match answered {
        Ok((taken, _)) => Ok(taken),
        // Once the controller has answered, silence is a controller that stopped.
        Err(Error::Silent) => Err(Error::Lost),
        Err(why) => Err(why),
    }
}

/// Signs in with `suite`: a session is opened, and each side proves that it knows the password.
fn sign_in(
    socket: &UdpSocket,
    suite: Suite,
    access: &Access<'_>,
    timing: Timing,
) -> Result<Wire, Error> {
    let Account { user, password } = access.account;
    let console = rand::random::<u32>().max(1);
    let mut tag: u8 = rand::random();

    let accepted = ask(
        socket,
        timing,
        (kind::OPEN_REQUEST, &rakp::open_request(tag, console, suite)),
        kind::OPEN_RESPONSE,
        |payload| rakp::open_response(payload, tag, console),
    )?
    .map_err(|status| not_opened(status, suite))?;
    if accepted.algorithms != suite.algorithms() {
        return Err(Error::Weakened);
    }

    let mut handshake = Handshake {
        suite,
        console,
        controller: accepted.controller,
        ours: rand::random(),
        theirs: [0; 16],
        guid: [0; 16],
        privilege: access.level as u8,
        user: user.as_bytes(),
    };
    tag = tag.wrapping_add(1);
    let second = ask(
        socket,
        timing,
        (kind::RAKP1, &handshake.first(tag)),
        kind::RAKP2,
        |payload| handshake.second(payload, tag),
    )?
    .map_err(not_signed_in)?;
    if !handshake.take(&second, password) {
        // The controller is told, so that it does not keep the half-made session.
        let give_up = handshake.third(tag.wrapping_add(1), 0x0F, password);
        send(socket, &packet::plain(kind::RAKP3, &give_up))?;
        return Err(Error::WrongPassword);
    }

    let key = handshake.key(password);
    tag = tag.wrapping_add(1);
    let check = ask(
        socket,
        timing,
        (kind::RAKP3, &handshake.third(tag, 0, password)),
        kind::RAKP4,
        |payload| handshake.fourth(payload, tag),
    )?
    .map_err(not_signed_in)?;
    if !handshake.confirmed(&key, &check) {
        return Err(Error::Unproven);
    }
    Ok(Wire {
        keys: Keys::derive(suite, &key),
        console,
        controller: accepted.controller,
        sequence: Cell::new(0),
        number: Cell::new(0),
    })
}

/// A signed-in session. It is ended by [`Session::close`].
pub(crate) struct Session {
    socket: UdpSocket,
    wire: Wire,
    timing: Timing,
}

impl Session {
    /// Signs in to the controller at `host` and `port`, and raises the session to the privilege asked for.
    pub(crate) fn connect(
        host: &str,
        port: u16,
        access: &Access<'_>,
        timing: Timing,
    ) -> Result<Self, Error> {
        // What is longer would have to be cut, and would then be another name or password.
        debug_assert!(access.account.user.len() <= USER_BYTES);
        debug_assert!(access.account.password.len() <= PASSWORD_BYTES);
        let socket = socket(host, port)?;
        find(&socket, access.level, timing)?;
        let wire = match access.suite {
            Some(suite) => sign_in(&socket, suite, access, timing)?,
            None => match sign_in(&socket, Suite::Sha256, access, timing) {
                Err(Error::SuiteRefused(_)) => sign_in(&socket, Suite::Sha1, access, timing)
                    .map_err(|why| match why {
                        Error::SuiteRefused(_) => Error::NoSuite,
                        other => other,
                    })?,
                other => other?,
            },
        };
        let session = Self {
            socket,
            wire,
            timing,
        };
        if let Err(why) = session.raise(access.level) {
            session.close();
            return Err(why);
        }
        Ok(session)
    }

    fn command(&self, function: u8, code: u8, data: &[u8]) -> Result<(Answer, u32), Error> {
        command(&self.socket, &self.wire, self.timing, function, code, data)
    }

    /// A session starts as a user's, whatever it signed in for.
    fn raise(&self, level: Level) -> Result<(), Error> {
        let (answer, _) = self.command(message::APP, message::SET_PRIVILEGE, &[level as u8])?;
        match answer.completion {
            // Not for this user, or above the channel's or the user's limit.
            0x80 | 0x81 => Err(Error::Privilege),
            _ => done("raising the privilege", answer).map(drop),
        }
    }

    /// Whether the chassis is powered.
    pub(crate) fn powered(&self) -> Result<bool, Error> {
        let (answer, _) = self.command(message::CHASSIS, message::CHASSIS_STATUS, &[])?;
        let data = done("reading the power's state", answer)?;
        let state = data.first().ok_or(Error::Malformed("the power's state"))?;
        Ok(state & 0x01 != 0)
    }

    pub(crate) fn chassis(&self, order: Chassis) -> Result<(), Error> {
        let (answer, _) =
            self.command(message::CHASSIS, message::CHASSIS_CONTROL, &[order as u8])?;
        done("switching the power", answer).map(drop)
    }

    /// Opens the serial console, encrypted and signed, and answers the characters a packet to it may carry. The flag says
    /// that the request had to be sent again, so that a console said to be in use may be in use by this session.
    pub(super) fn activate_console(&self) -> (Result<usize, Error>, bool) {
        // Payload type SOL, instance 1, encrypted and authenticated.
        let data = [kind::SOL, 1, 0xC0, 0, 0, 0];
        let (answer, sends) = match self.command(message::APP, message::ACTIVATE_PAYLOAD, &data) {
            Ok(answered) => answered,
            Err(why) => return (Err(why), false),
        };
        let opened = match answer.completion {
            // Active on another session, or as many active as there may be.
            0x80 | 0x82 => Err(Error::ConsoleBusy),
            0x81 => Err(Error::ConsoleOff),
            _ => done("opening the console", answer).map(|data| {
                // The largest payload the controller takes, four bytes of which are the packet's own.
                let largest = data.get(4..6).map_or(0, |bytes| {
                    usize::from(u16::from_le_bytes([bytes[0], bytes[1]]))
                });
                match largest {
                    0..=4 => CHUNK,
                    largest => (largest - 4).min(255),
                }
            }),
        };
        (opened, sends > 1)
    }

    pub(super) fn into_parts(self) -> (UdpSocket, Wire, Timing) {
        (self.socket, self.wire, self.timing)
    }

    /// Ends the session, waiting briefly for the controller to say so.
    pub(crate) fn close(self) {
        end_session(&self.socket, &self.wire, self.timing.leaving());
    }

    /// Ends the session, and tries as long as for any other command: what comes next depends on it being gone.
    pub(super) fn close_surely(self) {
        end_session(&self.socket, &self.wire, self.timing);
    }
}
