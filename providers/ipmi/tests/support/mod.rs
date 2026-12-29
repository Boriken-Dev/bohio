//! A management controller in the test's own process, on a link that can lose, repeat and reorder datagrams. It is
//! written from the specification apart from the provider's code, and holds what it is sent to the letter.

// Each test binary uses its own part of this.
#![allow(dead_code)]

use std::collections::{HashMap, HashSet, VecDeque};
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use aes::Aes128;
use bohio_api::guatiao::library::Object;
use bohio_api::model::TerminalOpen;
use bohio_api::{Interval, Terminal, TerminalSource};
use bohio_ipmi::{Ipmi, IpmiConfig};
use cbc::cipher::{BlockModeDecrypt, BlockModeEncrypt, KeyIvInit};
use hmac::{Hmac, KeyInit, Mac};

pub const USER: &str = "admin";
pub const PASSWORD: &str = "a-test-password";
const GUID: [u8; 16] = *b"fake-bmc-guid-16";

/// How the controller behaves.
#[derive(Clone)]
pub struct Behaviour {
    pub suites: Vec<u16>,
    pub ipmi2: bool,
    /// Answers IPMI over the LAN at all.
    pub lan: bool,
    pub pong: bool,
    /// Has a BMC key (K_g).
    pub key_set: bool,
    /// The highest privilege of the account.
    pub limit: u8,
    pub console_off: bool,
    /// Somebody else has the console.
    pub console_held: bool,
    pub sessions_full: bool,
    /// Agrees to sign in, and proposes neither signing nor encrypting after.
    pub weak: bool,
    /// Does not prove at the end that it has the key.
    pub forged_proof: bool,
    /// Ends a session it has heard nothing from for this long.
    pub idle_limit: Option<Duration>,
    /// The largest payload taken from a console, its four bytes of header included.
    pub largest: u16,
    /// The characters a packet of output holds.
    pub chunk: usize,
    pub echo: bool,
    pub greeting: &'static [u8],
    /// The most characters taken of one packet.
    pub takes: Option<usize>,
    /// This many packets of typed characters are refused first.
    pub refusals: u32,
    /// The console is opened, and the answer that says so is lost.
    pub lose_activation: bool,
}

impl Default for Behaviour {
    fn default() -> Self {
        Self {
            suites: vec![3, 17],
            ipmi2: true,
            lan: true,
            pong: true,
            key_set: false,
            limit: 4,
            console_off: false,
            console_held: false,
            sessions_full: false,
            weak: false,
            forged_proof: false,
            idle_limit: None,
            largest: 36,
            chunk: 16,
            echo: true,
            greeting: b"login: ",
            takes: None,
            refusals: 0,
            lose_activation: false,
        }
    }
}

/// What the link does, of a hundred datagrams each way.
#[derive(Clone, Copy, Default)]
pub struct Faults {
    pub lost: u64,
    pub twice: u64,
    pub late: u64,
}

/// What the controller was asked and told.
#[derive(Clone, Default, Debug)]
pub struct Seen {
    pub typed: Vec<u8>,
    pub breaks: u32,
    /// The chassis control orders, in order.
    pub orders: Vec<u8>,
    pub signed_in: u32,
    pub closed: u32,
    pub activated: u32,
    pub deactivated: u32,
    pub questions: u32,
    /// The suite and privilege of the last sign-in.
    pub suite: u16,
    pub privilege: u8,
    /// Packets of a session that were not signed, encrypted or padded as they are to be.
    pub spoiled: u32,
    /// How many of the link's faults happened.
    pub lost: u32,
    pub twice: u32,
    pub late: u32,
}

struct Session {
    console: u32,
    suite: u16,
    rm: [u8; 16],
    rc: [u8; 16],
    role: u8,
    user: Vec<u8>,
    keys: Option<(Vec<u8>, [u8; 16])>,
    privilege: u8,
    sent: u32,
    /// The session sequence numbers that were taken: a controller drops a datagram it has had.
    had: HashSet<u32>,
    /// The highest session sequence number of a packet with characters.
    typed_at: u32,
    heard: Instant,
    peer: SocketAddr,
    /// The serial over LAN packet that is not acknowledged: its number, characters, and when it went.
    flight: Option<(u8, Vec<u8>, Instant)>,
    number: u8,
    last: u8,
    took: usize,
}

struct State {
    behaviour: Behaviour,
    seen: Seen,
    powered: bool,
    gone: bool,
    take_away: bool,
    printing: VecDeque<u8>,
    sessions: HashMap<u32, Session>,
    console: Option<u32>,
    ids: u32,
}

fn hmac(suite: u16, key: &[u8], parts: &[&[u8]]) -> Vec<u8> {
    if suite == 3 {
        let mut mac = <Hmac<sha1::Sha1>>::new_from_slice(key).unwrap();
        parts.iter().for_each(|part| mac.update(part));
        mac.finalize().into_bytes().to_vec()
    } else {
        let mut mac = <Hmac<sha2::Sha256>>::new_from_slice(key).unwrap();
        parts.iter().for_each(|part| mac.update(part));
        mac.finalize().into_bytes().to_vec()
    }
}

fn code_len(suite: u16) -> usize {
    if suite == 3 { 12 } else { 16 }
}

fn le32(bytes: &[u8]) -> u32 {
    u32::from_le_bytes(bytes[..4].try_into().unwrap())
}

fn checksum(bytes: &[u8]) -> u8 {
    0_u8.wrapping_sub(
        bytes
            .iter()
            .fold(0, |sum: u8, byte| sum.wrapping_add(*byte)),
    )
}

/// A payload outside a session, in RMCP+'s header.
fn plain(kind: u8, payload: &[u8]) -> Vec<u8> {
    let mut datagram = vec![0x06, 0x00, 0xFF, 0x07, 0x06, kind, 0, 0, 0, 0, 0, 0, 0, 0];
    datagram.extend(u16::try_from(payload.len()).unwrap().to_le_bytes());
    datagram.extend_from_slice(payload);
    datagram
}

impl Session {
    fn seal(&mut self, kind: u8, payload: &[u8]) -> Vec<u8> {
        let (k1, k2) = self.keys.clone().expect("a session that is signed in");
        self.sent += 1;
        let iv: [u8; 16] = std::array::from_fn(|at| (self.sent as u8).wrapping_add(at as u8));
        let mut inner = payload.to_vec();
        let pad = (16 - (inner.len() + 1) % 16) % 16;
        inner.extend((1..=pad).map(|each| each as u8));
        inner.push(pad as u8);
        let mut cipher = cbc::Encryptor::<Aes128>::new(&k2.into(), &iv.into());
        for block in inner.as_chunks_mut::<16>().0 {
            cipher.encrypt_block(block.into());
        }
        let mut datagram = vec![0x06, 0x00, 0xFF, 0x07, 0x06, kind | 0xC0];
        datagram.extend(self.console.to_le_bytes());
        datagram.extend(self.sent.to_le_bytes());
        datagram.extend(u16::try_from(16 + inner.len()).unwrap().to_le_bytes());
        datagram.extend(iv);
        datagram.extend(inner);
        let pad = (4 - (datagram.len() - 4 + 2) % 4) % 4;
        datagram.extend(std::iter::repeat_n(0xFF, pad));
        datagram.extend([pad as u8, 0x07]);
        let code = hmac(self.suite, &k1, &[&datagram[4..]]);
        datagram.extend(&code[..code_len(self.suite)]);
        datagram
    }

    /// The payload type, sequence number and payload of a packet of this session that is as it is to be.
    fn open(&self, datagram: &[u8]) -> Option<(u8, u32, Vec<u8>)> {
        let (k1, k2) = self.keys.as_ref()?;
        let kind = datagram[5];
        if kind & 0xC0 != 0xC0 {
            return None;
        }
        let length = usize::from(u16::from_le_bytes([datagram[14], datagram[15]]));
        let signed = datagram.len().checked_sub(code_len(self.suite))?;
        if signed < 16 + length + 2 || (signed - 4) % 4 != 0 {
            return None;
        }
        let code = hmac(self.suite, k1, &[&datagram[4..signed]]);
        if datagram[signed..] != code[..code_len(self.suite)] {
            return None;
        }
        let pad = usize::from(datagram[signed - 2]);
        if datagram[signed - 1] != 0x07 || 16 + length + pad + 2 != signed {
            return None;
        }
        if datagram[16 + length..signed - 2].iter().any(|b| *b != 0xFF) {
            return None;
        }
        let payload = &datagram[16..16 + length];
        if length < 32 || length % 16 != 0 {
            return None;
        }
        let iv: [u8; 16] = payload[..16].try_into().unwrap();
        let mut inner = payload[16..].to_vec();
        let mut cipher = cbc::Decryptor::<Aes128>::new(&(*k2).into(), &iv.into());
        for block in inner.as_chunks_mut::<16>().0 {
            cipher.decrypt_block(block.into());
        }
        let pad = usize::from(*inner.last()?);
        let whole = inner.len().checked_sub(pad + 1)?;
        if !inner[whole..inner.len() - 1]
            .iter()
            .enumerate()
            .all(|(at, byte)| usize::from(*byte) == at + 1)
        {
            return None;
        }
        inner.truncate(whole);
        Some((kind & 0x3F, le32(&datagram[10..14]), inner))
    }
}

/// What is to be sent, and to whom.
type Out = Vec<(Vec<u8>, SocketAddr)>;

impl State {
    fn take(&mut self, datagram: &[u8], from: SocketAddr, out: &mut Out) {
        if self.gone || datagram.len() < 12 || datagram[..3] != [0x06, 0x00, 0xFF] {
            return;
        }
        match datagram[3] {
            0x06 if self.behaviour.pong && datagram[8] == 0x80 => {
                let mut pong = vec![0x06, 0x00, 0xFF, 0x06, 0x00, 0x00, 0x11, 0xBE];
                pong.extend([0x40, datagram[9], 0, 16]);
                pong.extend([0, 0, 0x11, 0xBE, 0, 0, 0, 0, 0x81, 0, 0, 0, 0, 0, 0, 0]);
                out.push((pong, from));
            }
            0x07 if datagram[4] == 0x00 => self.ask_how(datagram, from, out),
            0x07 if datagram[4] == 0x06 && datagram.len() >= 16 => {
                let to = le32(&datagram[6..10]);
                if to == 0 {
                    let length = usize::from(u16::from_le_bytes([datagram[14], datagram[15]]));
                    let payload = &datagram[16..16 + length];
                    let answer = match datagram[5] {
                        0x10 => Some(plain(0x11, &self.open_session(payload, from))),
                        0x12 => Some(plain(0x13, &self.rakp1(payload))),
                        0x14 => self.rakp3(payload).map(|answer| plain(0x15, &answer)),
                        _ => None,
                    };
                    out.extend(answer.map(|answer| (answer, from)));
                } else {
                    self.in_session(to, datagram, from, out);
                }
            }
            _ => {}
        }
    }

    /// Get Channel Authentication Capabilities, before there is a session.
    fn ask_how(&mut self, datagram: &[u8], from: SocketAddr, out: &mut Out) {
        let message = &datagram[14..14 + usize::from(datagram[13])];
        if !self.behaviour.lan || message[5] != 0x38 {
            return;
        }
        let ipmi2 = self.behaviour.ipmi2;
        let status = if self.behaviour.key_set { 0x24 } else { 0x04 };
        let data = [
            1,
            if ipmi2 { 0x80 } else { 0x14 },
            status,
            if ipmi2 { 0x02 } else { 0x00 },
            0,
            0,
            0,
            0,
        ];
        let answer = response(message, 0, &data);
        let mut wrapped = vec![0x06, 0x00, 0xFF, 0x07, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        wrapped.push(u8::try_from(answer.len()).unwrap());
        wrapped.extend(answer);
        out.push((wrapped, from));
    }

    fn open_session(&mut self, payload: &[u8], from: SocketAddr) -> Vec<u8> {
        let tag = payload[0];
        let console = le32(&payload[4..8]);
        let refused = |status| {
            let mut answer = vec![tag, status, 0, 0];
            answer.extend(console.to_le_bytes());
            answer
        };
        assert_eq!(payload.len(), 32, "an Open Session request");
        let algorithms = (payload[12], payload[20], payload[28]);
        let suite = match algorithms {
            (1, 1, 1) => 3,
            (3, 4, 1) => 17,
            _ => return refused(0x11),
        };
        if !self.behaviour.suites.contains(&suite) {
            return refused(0x11);
        }
        if self.behaviour.sessions_full {
            return refused(0x01);
        }
        // The same request sent again is the same session.
        let same = self
            .sessions
            .iter()
            .find(|(_, session)| session.console == console && session.peer == from)
            .map(|(id, _)| *id);
        let id = same.unwrap_or_else(|| {
            self.ids += 1;
            let id = 0xB000_0000 + self.ids;
            let session = Session {
                console,
                suite,
                rm: [0; 16],
                rc: std::array::from_fn(|at| (self.ids as u8).wrapping_mul(31) ^ at as u8),
                role: 0,
                user: Vec::new(),
                keys: None,
                privilege: 2,
                sent: 0,
                had: HashSet::new(),
                typed_at: 0,
                heard: Instant::now(),
                peer: from,
                flight: None,
                number: 0,
                last: 0,
                took: 0,
            };
            self.sessions.insert(id, session);
            id
        });
        let mut answer = vec![tag, 0, 4, 0];
        answer.extend(console.to_le_bytes());
        answer.extend(id.to_le_bytes());
        let agreed = if self.behaviour.weak {
            [payload[12], 0, 0]
        } else {
            [payload[12], payload[20], payload[28]]
        };
        for (which, algorithm) in (0..).zip(agreed) {
            answer.extend([which, 0, 0, 8, algorithm, 0, 0, 0]);
        }
        answer
    }

    fn rakp1(&mut self, payload: &[u8]) -> Vec<u8> {
        let tag = payload[0];
        let id = le32(&payload[4..8]);
        let Some(session) = self.sessions.get_mut(&id) else {
            return vec![tag, 0x02, 0, 0, 0, 0, 0, 0];
        };
        let mut answer = vec![tag, 0, 0, 0];
        answer.extend(session.console.to_le_bytes());
        session.rm = payload[8..24].try_into().unwrap();
        session.role = payload[24];
        session.user = payload[28..28 + usize::from(payload[27])].to_vec();
        if session.user != USER.as_bytes() {
            answer[1] = 0x0D;
            self.sessions.remove(&id);
            return answer;
        }
        let length = [session.role, payload[27]];
        let code = hmac(
            session.suite,
            PASSWORD.as_bytes(),
            &[
                &session.console.to_le_bytes(),
                &id.to_le_bytes(),
                &session.rm,
                &session.rc,
                &GUID,
                &length,
                &session.user,
            ],
        );
        answer.extend(session.rc);
        answer.extend(GUID);
        answer.extend(code);
        answer
    }

    fn rakp3(&mut self, payload: &[u8]) -> Option<Vec<u8>> {
        let (tag, status) = (payload[0], payload[1]);
        let id = le32(&payload[4..8]);
        if status != 0 {
            self.sessions.remove(&id);
            return None;
        }
        let forged = self.behaviour.forged_proof;
        let session = self.sessions.get_mut(&id)?;
        let console = session.console.to_le_bytes();
        let length = [session.role, u8::try_from(session.user.len()).unwrap()];
        let password = PASSWORD.as_bytes();
        let code = hmac(
            session.suite,
            password,
            &[&session.rc, &console, &length, &session.user],
        );
        let mut answer = vec![tag, 0, 0, 0];
        answer.extend(console);
        if payload[8..] != code[..] {
            answer[1] = 0x0F;
            return Some(answer);
        }
        let key = hmac(
            session.suite,
            password,
            &[&session.rm, &session.rc, &length, &session.user],
        );
        let k1 = hmac(session.suite, &key, &[&[0x01; 20]]);
        let k2 = hmac(session.suite, &key, &[&[0x02; 20]]);
        if session.keys.is_none() {
            session.keys = Some((k1, k2[..16].try_into().unwrap()));
            self.seen.signed_in += 1;
            self.seen.suite = session.suite;
        }
        let mut check = hmac(
            session.suite,
            &key,
            &[&session.rm, &id.to_le_bytes(), &GUID],
        );
        check.truncate(code_len(session.suite));
        if forged {
            check[0] ^= 1;
        }
        answer.extend(check);
        Some(answer)
    }

    fn in_session(&mut self, id: u32, datagram: &[u8], from: SocketAddr, out: &mut Out) {
        let Some(session) = self.sessions.get_mut(&id) else {
            return;
        };
        let Some((kind, sequence, payload)) = session.open(datagram) else {
            self.seen.spoiled += 1;
            return;
        };
        if !session.had.insert(sequence) {
            return;
        }
        session.heard = Instant::now();
        session.peer = from;
        match kind {
            0x00 => self.command(id, &payload, out),
            0x01 => self.serial(id, sequence, &payload, out),
            _ => self.seen.spoiled += 1,
        }
    }

    fn command(&mut self, id: u32, message: &[u8], out: &mut Out) {
        let sound = message.len() >= 7
            && message[0] == 0x20
            && message[3] == 0x81
            && checksum(&message[..2]) == message[2]
            && checksum(&message[3..message.len() - 1]) == message[message.len() - 1];
        if !sound {
            self.seen.spoiled += 1;
            return;
        }
        let (function, command) = (message[1] >> 2, message[5]);
        let data = message[6..message.len() - 1].to_vec();
        let privilege = self.sessions[&id].privilege;
        let mut ends = false;
        let (completion, answer): (u8, Vec<u8>) = match (function, command) {
            (0x06, 0x01) => {
                self.seen.questions += 1;
                (0, vec![0x20, 0x81, 1, 0, 2, 0, 0, 0, 0, 0, 0])
            }
            (0x06, 0x3B) if data[0] > self.behaviour.limit => (0x81, Vec::new()),
            (0x06, 0x3B) => {
                self.sessions.get_mut(&id).unwrap().privilege = data[0];
                self.seen.privilege = data[0];
                (0, vec![data[0]])
            }
            (0x06, 0x3C) => {
                assert_eq!(
                    le32(&data),
                    id,
                    "a session closes itself by the controller's id"
                );
                ends = true;
                self.seen.closed += 1;
                (0, Vec::new())
            }
            (0x06, 0x48) => {
                assert_eq!(
                    data,
                    [1, 1, 0xC0, 0, 0, 0],
                    "serial over LAN, signed and encrypted"
                );
                if privilege < 3 {
                    (0xD4, Vec::new())
                } else if self.behaviour.console_off {
                    (0x81, Vec::new())
                } else if self.behaviour.console_held || self.console.is_some() {
                    (0x80, Vec::new())
                } else {
                    self.console = Some(id);
                    self.seen.activated += 1;
                    self.printing.extend(self.behaviour.greeting);
                    if std::mem::take(&mut self.behaviour.lose_activation) {
                        return;
                    }
                    let mut answer = vec![0; 4];
                    answer.extend(self.behaviour.largest.to_le_bytes());
                    answer.extend(255_u16.to_le_bytes());
                    answer.extend(623_u16.to_le_bytes());
                    answer.extend([0xFF, 0xFF]);
                    (0, answer)
                }
            }
            (0x06, 0x49) if self.console == Some(id) => {
                self.console = None;
                self.seen.deactivated += 1;
                (0, Vec::new())
            }
            (0x06, 0x49) => (0x80, Vec::new()),
            (0x00, 0x01) => (0, vec![u8::from(self.powered), 0, 0]),
            (0x00, 0x02) if privilege < 3 => (0xD4, Vec::new()),
            (0x00, 0x02) => {
                self.seen.orders.push(data[0]);
                match data[0] {
                    // Off, on and soft off are taken either way; a cycle and a reset need the power on.
                    0 | 1 | 5 => (0, Vec::new()),
                    2 | 3 if self.powered => (0, Vec::new()),
                    _ => (0xD5, Vec::new()),
                }
            }
            _ => (0xC1, Vec::new()),
        };
        if (function, command, completion) == (0x00, 0x02, 0) {
            match data[0] {
                0 | 5 => self.powered = false,
                1 => self.powered = true,
                _ => {}
            }
        }
        let response = response(message, completion, &answer);
        let session = self.sessions.get_mut(&id).unwrap();
        out.push((session.seal(0x00, &response), session.peer));
        if ends {
            self.sessions.remove(&id);
            if self.console == Some(id) {
                self.console = None;
            }
        }
    }

    fn serial(&mut self, id: u32, sequence: u32, payload: &[u8], out: &mut Out) {
        if self.console != Some(id) || payload.len() < 4 {
            return;
        }
        let [number, acknowledged, accepted, operation] = payload[..4].try_into().unwrap();
        let data = &payload[4..];
        let session = self.sessions.get_mut(&id).unwrap();
        if let Some((sent, characters, _)) = &session.flight
            && *sent == acknowledged
        {
            for byte in characters[usize::from(accepted).min(characters.len())..]
                .iter()
                .rev()
            {
                self.printing.push_front(*byte);
            }
            session.flight = None;
        }
        if number == 0 {
            return;
        }
        let (took, status) = if number == session.last {
            (session.took, 0)
        } else if sequence <= session.typed_at {
            return;
        } else if self.behaviour.refusals > 0 && !data.is_empty() {
            session.typed_at = sequence;
            self.behaviour.refusals -= 1;
            (0, 0x40)
        } else {
            session.typed_at = sequence;
            let took = self
                .behaviour
                .takes
                .map_or(data.len(), |most| data.len().min(most));
            self.seen.typed.extend_from_slice(&data[..took]);
            if self.behaviour.echo {
                self.printing.extend(&data[..took]);
            }
            if operation & 0x10 != 0 {
                self.seen.breaks += 1;
            }
            session.last = number;
            session.took = took;
            (took, 0)
        };
        let reply = [0, number, u8::try_from(took).unwrap(), status];
        out.push((session.seal(0x01, &reply), session.peer));
    }

    /// What the controller does of its own: ends idle sessions, and prints.
    fn tick(&mut self, out: &mut Out) {
        if self.gone {
            return;
        }
        if let Some(limit) = self.behaviour.idle_limit {
            self.sessions
                .retain(|_, session| session.heard.elapsed() < limit);
        }
        if self
            .console
            .is_some_and(|id| !self.sessions.contains_key(&id))
        {
            self.console = None;
        }
        let Some(id) = self.console else {
            return;
        };
        let session = self.sessions.get_mut(&id).unwrap();
        if std::mem::take(&mut self.take_away) {
            out.push((session.seal(0x01, &[0, 0, 0, 0x10]), session.peer));
            self.console = None;
            return;
        }
        let payload = match &mut session.flight {
            Some((number, data, at)) if at.elapsed() >= Duration::from_millis(60) => {
                *at = Instant::now();
                [&[*number, 0, 0, 0][..], data].concat()
            }
            Some(_) => return,
            None if self.printing.is_empty() => return,
            None => {
                let count = self.printing.len().min(self.behaviour.chunk);
                let data: Vec<u8> = self.printing.drain(..count).collect();
                session.number = session.number % 15 + 1;
                let payload = [&[session.number, 0, 0, 0][..], &data].concat();
                session.flight = Some((session.number, data, Instant::now()));
                payload
            }
        };
        out.push((session.seal(0x01, &payload), session.peer));
    }
}

/// The answer to the command in `message`.
fn response(message: &[u8], completion: u8, data: &[u8]) -> Vec<u8> {
    let mut answer = vec![0x81, message[1] | 0x04];
    answer.push(checksum(&answer));
    answer.extend([0x20, message[4], message[5], completion]);
    answer.extend_from_slice(data);
    answer.push(checksum(&answer[3..]));
    answer
}

/// One direction of the link.
struct Way {
    faults: Faults,
    random: u64,
    held: Option<(Out, Instant)>,
}

impl Way {
    fn happens(&mut self, of_a_hundred: u64) -> bool {
        // Xorshift, from a fixed start: the same faults each run.
        self.random ^= self.random << 13;
        self.random ^= self.random >> 7;
        self.random ^= self.random << 17;
        self.random % 100 < of_a_hundred
    }

    /// What arrives when `datagram` is sent.
    fn carry(&mut self, datagram: Vec<u8>, peer: SocketAddr, seen: &mut Seen) -> Out {
        if self.happens(self.faults.lost) {
            seen.lost += 1;
            return Vec::new();
        }
        let mut arrives = vec![(datagram, peer)];
        if self.happens(self.faults.twice) {
            seen.twice += 1;
            arrives.push(arrives[0].clone());
        }
        match self.held.take() {
            Some((held, _)) => arrives.extend(held),
            None if self.happens(self.faults.late) => {
                seen.late += 1;
                self.held = Some((arrives, Instant::now()));
                return Vec::new();
            }
            None => {}
        }
        arrives
    }

    /// What was held back and nothing overtook.
    fn overdue(&mut self) -> Out {
        match &self.held {
            Some((_, since)) if since.elapsed() >= Duration::from_millis(30) => {
                self.held.take().map(|(held, _)| held).unwrap_or_default()
            }
            _ => Vec::new(),
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct Bmc {
    pub port: u16,
    faulty: bool,
    state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Bmc {
    pub fn start(behaviour: Behaviour) -> Self {
        Self::over(behaviour, Faults::default())
    }

    /// A controller behind a link with `faults`.
    pub fn over(behaviour: Behaviour, faults: Faults) -> Self {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        socket
            .set_read_timeout(Some(Duration::from_millis(5)))
            .unwrap();
        let port = socket.local_addr().unwrap().port();
        let state = Arc::new(Mutex::new(State {
            behaviour,
            seen: Seen::default(),
            powered: true,
            gone: false,
            take_away: false,
            printing: VecDeque::new(),
            sessions: HashMap::new(),
            console: None,
            ids: 0,
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let thread = std::thread::spawn({
            let (state, stop) = (Arc::clone(&state), Arc::clone(&stop));
            let mut inward = Way {
                faults,
                random: 0x2545_F491_4F6C_DD1D,
                held: None,
            };
            let mut outward = Way {
                faults,
                random: 0x9E37_79B9_7F4A_7C15,
                held: None,
            };
            move || {
                let mut buffer = [0; 4096];
                while !stop.load(Ordering::Acquire) {
                    let received = socket.recv_from(&mut buffer).ok();
                    let mut state = lock(&state);
                    let mut arrived = inward.overdue();
                    if let Some((count, from)) = received {
                        arrived.extend(inward.carry(
                            buffer[..count].to_vec(),
                            from,
                            &mut state.seen,
                        ));
                    }
                    let mut out = Vec::new();
                    for (datagram, from) in arrived {
                        state.take(&datagram, from, &mut out);
                    }
                    state.tick(&mut out);
                    let mut leaving = outward.overdue();
                    for (datagram, to) in out {
                        leaving.extend(outward.carry(datagram, to, &mut state.seen));
                    }
                    for (datagram, to) in leaving {
                        let _ = socket.send_to(&datagram, to);
                    }
                }
            }
        });
        Self {
            port,
            faulty: faults.lost + faults.twice + faults.late > 0,
            state,
            stop,
            thread: Some(thread),
        }
    }

    /// Settings that reach this controller, quick enough for a test.
    pub fn config(&self) -> IpmiConfig {
        let mut config = IpmiConfig::new("127.0.0.1");
        config.port = self.port;
        config.user = Some(USER.to_owned());
        config.password = Some(PASSWORD.to_owned());
        config.timeout = Interval::from_millis(200);
        config.keepalive = Interval::from_millis(500);
        if self.faulty {
            config.timeout = Interval::from_millis(100);
            config.retries = 12;
        }
        config
    }

    pub fn source(&self) -> Ipmi {
        Ipmi::try_from(self.config()).expect("settings that are right")
    }

    /// An open console.
    pub fn console(&self) -> Object<dyn Terminal> {
        TerminalSource::open(&self.source(), TerminalOpen::default()).expect("the console opens")
    }

    pub fn seen(&self) -> Seen {
        lock(&self.state).seen.clone()
    }

    /// How many sessions are open on the controller, half-made ones not counted.
    pub fn sessions(&self) -> usize {
        lock(&self.state)
            .sessions
            .values()
            .filter(|session| session.keys.is_some())
            .count()
    }

    /// Whether some session has the console.
    pub fn console_taken(&self) -> bool {
        lock(&self.state).console.is_some()
    }

    pub fn print(&self, output: &[u8]) {
        lock(&self.state).printing.extend(output);
    }

    pub fn powered(&self) -> bool {
        lock(&self.state).powered
    }

    pub fn set_powered(&self, powered: bool) {
        lock(&self.state).powered = powered;
    }

    /// Stops answering, as a controller that is pulled from the network.
    pub fn vanish(&self) {
        lock(&self.state).gone = true;
    }

    /// Ends the console from its side.
    pub fn take_console_away(&self) {
        lock(&self.state).take_away = true;
    }
}

impl Drop for Bmc {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            // A panic of the controller's is a failure of the test.
            if thread.join().is_err() && !std::thread::panicking() {
                panic!("the fake controller failed");
            }
        }
    }
}

/// Reads until `wanted` has come, and answers all that came.
pub fn expect(terminal: &dyn Terminal, wanted: &[u8]) -> Vec<u8> {
    let mut seen = Vec::new();
    let until = Instant::now() + Duration::from_secs(20);
    let mut buffer = [0; 1024];
    while !seen.windows(wanted.len()).any(|window| window == wanted) {
        assert!(
            Instant::now() < until,
            "waited for {:?}, got {:?}",
            String::from_utf8_lossy(wanted),
            String::from_utf8_lossy(&seen)
        );
        let count = terminal.read(&mut buffer, 100).expect("the console reads");
        assert!(count >= 0, "the console ended");
        seen.extend_from_slice(&buffer[..usize::try_from(count).unwrap()]);
    }
    seen
}

/// Waits until `done`, or fails with `what`.
pub fn until(what: &str, mut done: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < until, "waited for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}
