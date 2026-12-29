//! Serial over LAN (IPMI 2.0, section 15): its packets, and the console's side of the exchange.
//!
//! Each side numbers the packets that carry something from 1 to 15 and sends one at a time, again until the other side
//! acknowledges it. An acknowledgement says how many characters were taken. [`Link`] does no input or output, and is
//! told what time it is.

use alloc::collections::VecDeque;
use core::time::Duration;
use std::time::Instant;

/// What the console tells the controller, in the fourth byte (table 15-2).
const BREAK: u8 = 0x10;

/// What the controller tells the console, in the same byte.
const NACK: u8 = 0x40;
const UNAVAILABLE: u8 = 0x20;
const DEACTIVATING: u8 = 0x10;
const OVERRUN: u8 = 0x08;

/// How long a controller that takes nothing for now is left alone.
const HOLD: Duration = Duration::from_millis(200);
/// How often in a row it may take nothing before what waits is given up: ten seconds of [`HOLD`].
const REFUSALS: u32 = 50;
/// A packet is given up after this many times the usual sends, from a controller that answers but not to it.
const PATIENCE: u32 = 4;

/// The four bytes of a packet, and its characters.
#[derive(Debug, PartialEq, Eq)]
struct Packet<'a> {
    /// 0 for one that carries nothing to acknowledge.
    sequence: u8,
    /// The other side's number that is acknowledged, or 0.
    acknowledged: u8,
    /// How many of that packet's characters were taken.
    taken: u8,
    /// Operation from the console, status from the controller.
    control: u8,
    data: &'a [u8],
}

impl<'a> Packet<'a> {
    fn encode(&self) -> Vec<u8> {
        let mut payload = vec![self.sequence, self.acknowledged, self.taken, self.control];
        payload.extend_from_slice(self.data);
        payload
    }

    fn decode(payload: &'a [u8]) -> Option<Self> {
        let [sequence, acknowledged, taken, control, ref data @ ..] = *payload else {
            return None;
        };
        Some(Self {
            sequence: sequence & 0x0F,
            acknowledged: acknowledged & 0x0F,
            taken,
            control,
            data,
        })
    }
}

/// Whether the session sequence number `session` comes before `newest`.
fn older(session: u32, newest: Option<u32>) -> bool {
    newest.is_some_and(|newest| matches!(newest.wrapping_sub(session), 1..0x8000_0000))
}

/// What waits to be sent.
enum Waiting {
    Text(VecDeque<u8>),
    Break,
}

/// The packet that is not acknowledged yet.
struct Flight {
    sequence: u8,
    data: Vec<u8>,
    /// It asks for a Break, and has no data.
    r#break: bool,
    sends: u32,
    at: Instant,
    /// The controller has said anything since it was first sent.
    heard: bool,
}

impl Flight {
    fn encode(&self) -> Vec<u8> {
        Packet {
            sequence: self.sequence,
            acknowledged: 0,
            taken: 0,
            control: if self.r#break { BREAK } else { 0 },
            data: &self.data,
        }
        .encode()
    }
}

/// What is to be done about what waits.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Transmit {
    Idle,
    /// Send this payload.
    Send(Vec<u8>),
    /// What waited was given up, and is not sent.
    Dropped,
    /// The controller has answered nothing to any of the sends.
    Lost,
}

/// What a packet of the controller's brought.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Received<'a> {
    /// Characters the console has printed that were not given before.
    pub(super) printed: &'a [u8],
    /// The acknowledgement to send back.
    pub(super) reply: Option<Vec<u8>>,
    /// The controller is ending the console.
    pub(super) deactivated: bool,
    /// It lost characters of the console's output.
    pub(super) overrun: bool,
    /// What waited to be sent was given up.
    pub(super) dropped: bool,
}

/// The console's side: what waits to be sent, what is in flight, and what was received.
pub(super) struct Link {
    /// The characters one packet may carry.
    chunk: usize,
    timeout: Duration,
    sends: u32,

    queue: VecDeque<Waiting>,
    /// The characters in `queue`.
    waiting: usize,
    flight: Option<Flight>,
    sequence: u8,
    held: Option<Instant>,
    refusals: u32,
    /// Breaks asked for, and how many of them are settled; those of `failed` were given up.
    breaks: u64,
    settled: u64,
    failed: (u64, u64),

    /// The highest session sequence number a packet has had, and one that carried characters.
    newest: Option<u32>,
    newest_output: Option<u32>,
    /// The number of the last packet whose characters were given, and how many there were.
    last: u8,
    given: usize,
}

impl Link {
    pub(super) fn new(chunk: usize, timeout: Duration, sends: u32) -> Self {
        Self {
            chunk: chunk.clamp(1, 255),
            timeout,
            sends,
            queue: VecDeque::new(),
            waiting: 0,
            flight: None,
            sequence: 0,
            held: None,
            refusals: 0,
            breaks: 0,
            settled: 0,
            failed: (0, 0),
            newest: None,
            newest_output: None,
            last: 0,
            given: 0,
        }
    }

    /// The characters that wait to be sent.
    pub(super) fn waiting(&self) -> usize {
        self.waiting
    }

    /// Adds characters behind everything that waits.
    pub(super) fn push(&mut self, data: &[u8]) {
        self.waiting += data.len();
        match self.queue.back_mut() {
            Some(Waiting::Text(text)) => text.extend(data),
            _ => self
                .queue
                .push_back(Waiting::Text(data.iter().copied().collect())),
        }
    }

    /// Adds a Break behind everything that waits, and answers the number [`Link::broke`] knows it by.
    pub(super) fn push_break(&mut self) -> u64 {
        self.queue.push_back(Waiting::Break);
        self.breaks += 1;
        self.breaks
    }

    /// Whether the Break was taken; `None` while it is not settled.
    pub(super) fn broke(&self, number: u64) -> Option<bool> {
        let (after, through) = self.failed;
        (number <= self.settled).then_some(!(number > after && number <= through))
    }

    /// The controller has said something.
    pub(super) fn heard(&mut self) {
        if let Some(flight) = &mut self.flight {
            flight.heard = true;
        }
    }

    /// When [`Link::transmit`] has something to do again.
    pub(super) fn deadline(&self) -> Option<Instant> {
        match &self.flight {
            Some(flight) => Some(flight.at + self.timeout),
            None => self.held,
        }
    }

    fn give_up(&mut self) {
        self.flight = None;
        self.queue.clear();
        self.waiting = 0;
        if self.breaks > self.settled {
            self.failed = (self.settled, self.breaks);
            self.settled = self.breaks;
        }
        self.refusals = 0;
        self.held = None;
    }

    /// What is to be done at `now`: the packet in flight again, or the next one.
    pub(super) fn transmit(&mut self, now: Instant) -> Transmit {
        if let Some(flight) = &mut self.flight {
            if now < flight.at + self.timeout {
                return Transmit::Idle;
            }
            if flight.sends >= self.sends && !flight.heard {
                return Transmit::Lost;
            }
            if flight.sends >= self.sends.saturating_mul(PATIENCE) {
                self.give_up();
                return Transmit::Dropped;
            }
            flight.sends += 1;
            flight.at = now;
            return Transmit::Send(flight.encode());
        }
        if self.held.is_some_and(|until| now < until) {
            return Transmit::Idle;
        }
        self.held = None;
        let (data, r#break) = match self.queue.front_mut() {
            None => return Transmit::Idle,
            Some(Waiting::Break) => {
                self.queue.pop_front();
                (Vec::new(), true)
            }
            Some(Waiting::Text(text)) => {
                let count = text.len().min(self.chunk);
                let data: Vec<u8> = text.drain(..count).collect();
                if text.is_empty() {
                    self.queue.pop_front();
                }
                self.waiting -= count;
                (data, false)
            }
        };
        self.sequence = self.sequence % 15 + 1;
        let flight = Flight {
            sequence: self.sequence,
            data,
            r#break,
            sends: 1,
            at: now,
            heard: false,
        };
        let payload = flight.encode();
        self.flight = Some(flight);
        Transmit::Send(payload)
    }

    /// Settles the packet in flight with the controller's answer to it. Whether what waited was given up.
    fn acknowledged(&mut self, taken: usize, refused: bool, now: Instant) -> bool {
        let Some(flight) = self.flight.take() else {
            return false;
        };
        let taken = taken.min(flight.data.len());
        // Some firmware counts nothing for a packet it took, so a plain acknowledgement of none means all of it:
        // sending it again would type it twice.
        let rest = if refused || taken > 0 {
            &flight.data[taken..]
        } else {
            &[]
        };
        if !rest.is_empty() {
            self.waiting += rest.len();
            self.queue
                .push_front(Waiting::Text(rest.iter().copied().collect()));
        }
        if !refused {
            self.refusals = 0;
            if flight.r#break {
                self.settled += 1;
            }
            return false;
        }
        if flight.r#break {
            self.queue.push_front(Waiting::Break);
        }
        if taken > 0 {
            self.refusals = 0;
        }
        self.refusals += 1;
        if self.refusals > REFUSALS {
            self.give_up();
            return true;
        }
        self.held = Some(now + HOLD);
        false
    }

    /// Takes in a payload that came with the session sequence number `session`, while `room` characters can be kept.
    pub(super) fn receive<'a>(
        &mut self,
        session: u32,
        payload: &'a [u8],
        room: usize,
        now: Instant,
    ) -> Received<'a> {
        let mut received = Received::default();
        let Some(packet) = Packet::decode(payload) else {
            return received;
        };
        // A packet that was overtaken on the way, or sent again by somebody who caught it, says nothing new.
        if !older(session, self.newest) {
            self.newest = Some(session);
            let in_flight = self.flight.as_ref().map(|flight| flight.sequence);
            if packet.acknowledged != 0 && in_flight == Some(packet.acknowledged) {
                let refused = packet.control & (NACK | UNAVAILABLE) != 0;
                received.dropped = self.acknowledged(usize::from(packet.taken), refused, now);
            }
            received.deactivated = packet.control & DEACTIVATING != 0;
            received.overrun = packet.control & OVERRUN != 0;
        }
        if packet.sequence == 0 {
            return received;
        }
        // Characters are only late behind other characters: an acknowledgement may well have passed them.
        let overtaken = older(session, self.newest_output);
        if !overtaken && !packet.data.is_empty() {
            self.newest_output = Some(session);
        }
        // A packet sent again may hold more than it did.
        let again = packet.sequence == self.last;
        let known = if again { self.given } else { 0 };
        if !overtaken && packet.data.len() > known {
            let fresh = &packet.data[known..];
            if fresh.len() > room {
                // Not acknowledged, so it comes again.
                return received;
            }
            received.printed = fresh;
            self.last = packet.sequence;
            self.given = packet.data.len();
        } else if !again && !packet.data.is_empty() {
            return received;
        }
        received.reply = Some(
            Packet {
                sequence: 0,
                acknowledged: packet.sequence,
                taken: u8::try_from(packet.data.len()).unwrap_or(u8::MAX),
                control: 0,
                data: &[],
            }
            .encode(),
        );
        received
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TIMEOUT: Duration = Duration::from_secs(1);

    fn link(chunk: usize) -> Link {
        Link::new(chunk, TIMEOUT, 3)
    }

    fn sent(link: &mut Link, now: Instant) -> Vec<u8> {
        match link.transmit(now) {
            Transmit::Send(payload) => payload,
            other => panic!("expected a packet, got {other:?}"),
        }
    }

    #[test]
    fn the_operation_and_status_bits_are_those_of_the_specification() {
        assert_eq!(BREAK, 0x10);
        assert_eq!(
            [NACK, UNAVAILABLE, DEACTIVATING, OVERRUN],
            [0x40, 0x20, 0x10, 0x08]
        );
    }

    #[test]
    fn what_is_typed_goes_out_in_packets_one_at_a_time() {
        let now = Instant::now();
        let mut link = link(4);
        link.push(b"abcdef");
        assert_eq!(sent(&mut link, now), [1, 0, 0, 0, b'a', b'b', b'c', b'd']);
        assert_eq!(link.transmit(now), Transmit::Idle);
        // Acknowledged whole.
        link.receive(1, &[0, 1, 4, 0], 0, now);
        assert_eq!(sent(&mut link, now), [2, 0, 0, 0, b'e', b'f']);
        assert_eq!(link.waiting(), 0);
    }

    #[test]
    fn the_number_of_a_packet_goes_from_15_to_1() {
        let now = Instant::now();
        let mut link = link(1);
        let mut numbers = Vec::new();
        for session in 0..17 {
            link.push(b"x");
            let number = sent(&mut link, now)[0];
            numbers.push(number);
            link.receive(session + 1, &[0, number, 1, 0], 0, now);
        }
        assert_eq!(numbers[13..], [14, 15, 1, 2]);
    }

    #[test]
    fn what_is_not_acknowledged_is_sent_again_under_the_same_number_and_no_longer_than_asked() {
        let mut now = Instant::now();
        let mut link = link(8);
        link.push(b"ls");
        let first = sent(&mut link, now);
        for _ in 0..2 {
            now += TIMEOUT;
            assert_eq!(sent(&mut link, now), first);
        }
        now += TIMEOUT;
        assert_eq!(link.transmit(now), Transmit::Lost);
    }

    #[test]
    fn a_controller_that_talks_but_never_acknowledges_makes_it_give_up_the_characters() {
        let mut now = Instant::now();
        let mut link = link(8);
        link.push(b"ls");
        let number = link.push_break();
        sent(&mut link, now);
        link.heard();
        for _ in 1..3 * PATIENCE {
            now += TIMEOUT;
            sent(&mut link, now);
        }
        now += TIMEOUT;
        assert_eq!(link.transmit(now), Transmit::Dropped);
        assert_eq!(link.broke(number), Some(false));
        assert_eq!(link.transmit(now), Transmit::Idle);
    }

    #[test]
    fn what_was_taken_in_part_is_sent_on_under_a_new_number() {
        let now = Instant::now();
        let mut link = link(8);
        link.push(b"abcdef");
        sent(&mut link, now);
        link.receive(1, &[0, 1, 2, 0], 0, now);
        assert_eq!(sent(&mut link, now), [2, 0, 0, 0, b'c', b'd', b'e', b'f']);
    }

    #[test]
    fn a_plain_acknowledgement_that_counts_nothing_means_all_of_it() {
        let now = Instant::now();
        let mut link = link(8);
        link.push(b"abc");
        sent(&mut link, now);
        link.receive(1, &[0, 1, 0, 0], 0, now);
        assert_eq!(link.transmit(now), Transmit::Idle);
    }

    #[test]
    fn what_is_refused_is_sent_again_after_a_while() {
        for status in [NACK, UNAVAILABLE] {
            let now = Instant::now();
            let mut link = link(8);
            link.push(b"abc");
            sent(&mut link, now);
            link.receive(1, &[0, 1, 0, status], 0, now);
            assert_eq!(link.transmit(now), Transmit::Idle);
            assert_eq!(link.deadline(), Some(now + HOLD));
            assert_eq!(sent(&mut link, now + HOLD), [2, 0, 0, 0, b'a', b'b', b'c']);
        }
    }

    #[test]
    fn what_is_refused_over_and_over_is_given_up() {
        let mut now = Instant::now();
        let mut link = link(8);
        link.push(b"abc");
        let mut dropped = false;
        for session in 0..=REFUSALS {
            let number = sent(&mut link, now)[0];
            dropped = link
                .receive(session + 1, &[0, number, 0, NACK], 0, now)
                .dropped;
            now += HOLD;
        }
        assert!(dropped);
        assert_eq!(link.transmit(now), Transmit::Idle);
    }

    #[test]
    fn a_break_has_its_own_packet_behind_what_was_typed_before_it() {
        let now = Instant::now();
        let mut link = link(8);
        link.push(b"ab");
        let number = link.push_break();
        link.push(b"g");
        assert_eq!(sent(&mut link, now), [1, 0, 0, 0, b'a', b'b']);
        link.receive(1, &[0, 1, 2, 0], 0, now);
        assert_eq!(sent(&mut link, now), [2, 0, 0, 0x10]);
        assert_eq!(link.broke(number), None);
        link.receive(2, &[0, 2, 0, 0], 0, now);
        assert_eq!(link.broke(number), Some(true));
        assert_eq!(sent(&mut link, now), [3, 0, 0, 0, b'g']);
    }

    #[test]
    fn what_is_printed_is_acknowledged_and_given_once() {
        let now = Instant::now();
        let mut link = link(8);
        let first = link.receive(1, &[1, 0, 0, 0, b'h', b'i'], 100, now);
        assert_eq!(first.printed, b"hi");
        assert_eq!(first.reply, Some(vec![0, 1, 2, 0]));
        // Sent again because the acknowledgement was lost: acknowledged again, and not printed again.
        for session in [2, 1] {
            let again = link.receive(session, &[1, 0, 0, 0, b'h', b'i'], 100, now);
            assert_eq!(again.printed, b"");
            assert_eq!(again.reply, Some(vec![0, 1, 2, 0]));
        }
        // Sent again with more.
        let more = link.receive(3, &[1, 0, 0, 0, b'h', b'i', b'!'], 100, now);
        assert_eq!(
            (more.printed, more.reply),
            (&b"!"[..], Some(vec![0, 1, 3, 0]))
        );
    }

    #[test]
    fn a_packet_that_arrives_late_prints_nothing() {
        let now = Instant::now();
        let mut link = link(8);
        link.receive(5, &[1, 0, 0, 0, b'a'], 100, now);
        link.receive(7, &[2, 0, 0, 0, b'b'], 100, now);
        let late = link.receive(4, &[15, 0, 0, 0, b'z'], 100, now);
        assert_eq!((late.printed, late.reply), (&b""[..], None));
    }

    #[test]
    fn output_that_an_acknowledgement_passed_on_the_way_is_printed() {
        let now = Instant::now();
        let mut link = link(8);
        link.receive(6, &[0, 1, 1, 0], 100, now);
        let passed = link.receive(5, &[1, 0, 0, 0, b'a'], 100, now);
        assert_eq!(passed.printed, b"a");
    }

    #[test]
    fn a_late_acknowledgement_does_not_settle_a_newer_packet() {
        let now = Instant::now();
        let mut link = link(8);
        link.receive(9, &[1, 0, 0, 0, b'a'], 100, now);
        link.push(b"x");
        sent(&mut link, now);
        link.receive(3, &[0, 1, 1, 0], 100, now);
        assert_eq!(link.transmit(now), Transmit::Idle, "still in flight");
        link.receive(10, &[0, 1, 1, 0], 100, now);
        link.push(b"y");
        assert_eq!(sent(&mut link, now), [2, 0, 0, 0, b'y']);
    }

    #[test]
    fn output_there_is_no_room_for_is_not_acknowledged() {
        let now = Instant::now();
        let mut link = link(8);
        let full = link.receive(1, &[1, 0, 0, 0, b'a', b'b'], 1, now);
        assert_eq!((full.printed, full.reply), (&b""[..], None));
        let later = link.receive(2, &[1, 0, 0, 0, b'a', b'b'], 2, now);
        assert_eq!(later.printed, b"ab");
    }

    #[test]
    fn a_status_is_told() {
        let now = Instant::now();
        let mut link = link(8);
        let status = link.receive(1, &[0, 0, 0, DEACTIVATING | OVERRUN], 0, now);
        assert!(status.deactivated && status.overrun);
    }

    #[test]
    fn any_bytes_are_taken_without_a_panic() {
        let now = Instant::now();
        let mut link = link(8);
        for round in 0..5000_u32 {
            let bytes: Vec<u8> = (0..round % 12)
                .map(|_| rand::random::<u8>() & 0x7F)
                .collect();
            link.receive(rand::random(), &bytes, 64, now);
            if round % 7 == 0 {
                link.push(b"abc");
                let _ = link.transmit(now);
            }
        }
    }
}
