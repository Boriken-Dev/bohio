//! Option negotiation: the RFC 1143 state machine.
//!
//! Telnet's `WILL`/`WONT`/`DO`/`DONT` looks like two booleans and is not.
//! Each option is two independent switches — one for what *this* side
//! does, one for what the *peer* does — and each switch is a request/
//! confirmation protocol in its own right, where the same four commands
//! mean different things depending on who spoke first.
//!
//! RFC 1143 ("The Q Method of Implementing TELNET Option Negotiation")
//! exists because the obvious implementation loops forever: a peer that
//! answers every `WILL` with a `DO` and every `DO` with a `WILL` will
//! happily do so until one of them runs out of buffer. The fix is to
//! track, per option per side, whether a request is outstanding, and to
//! answer only genuine *requests* — never confirmations of one's own.
//! That is what [`Negotiator`] implements.

use crate::cmd;

/// Per-option, per-side state. The names are RFC 1143's own; `Opposite`
/// is that document's queued "opposite" bit folded into the state rather
/// than kept beside it, since the pair only ever occurs together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Q {
    No,
    WantNo,
    WantNoOpposite,
    WantYes,
    WantYesOpposite,
    Yes,
}

/// Which end of an option a [`Change`] is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// This side does the thing: negotiated with `WILL`/`WONT`.
    Local,
    /// The peer does the thing: negotiated with `DO`/`DONT`.
    Remote,
}

/// An option actually switching on or off — the only negotiation result
/// a caller usually has to act on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Change {
    pub side: Side,
    pub option: u8,
    pub enabled: bool,
}

/// The negotiation state of every option, for both sides.
///
/// **Everything is refused by default.** An option must be named through
/// [`Negotiator::offer_local`] or [`Negotiator::accept_remote`] before
/// this will agree to it; anything else gets a correct `WONT`/`DONT`.
/// That default is the safe one: an implementation that agreed to an
/// option it does not implement leaves the peer waiting for
/// subnegotiations that never come, which is a worse failure than a
/// refusal because it looks like a working connection.
#[derive(Debug)]
pub struct Negotiator {
    /// State of the options *this* side performs (`WILL`/`WONT`).
    us: [Q; 256],
    /// State of the options the *peer* performs (`DO`/`DONT`).
    them: [Q; 256],
    /// Options this side is willing to perform if asked.
    offered: [bool; 256],
    /// Options this side is willing to let the peer perform.
    accepted: [bool; 256],
}

impl Default for Negotiator {
    fn default() -> Self {
        Negotiator::new()
    }
}

impl Negotiator {
    pub fn new() -> Negotiator {
        Negotiator {
            us: [Q::No; 256],
            them: [Q::No; 256],
            offered: [false; 256],
            accepted: [false; 256],
        }
    }

    /// Declares that this side is willing to perform `option` if the peer
    /// asks (`IAC DO <option>` will be answered `IAC WILL <option>`).
    ///
    /// Policy only — it sends nothing. Use [`Negotiator::request_local`]
    /// to offer it first.
    pub fn offer_local(&mut self, option: u8) -> &mut Negotiator {
        self.offered[option as usize] = true;
        self
    }

    /// Declares that this side is willing to let the peer perform
    /// `option` (`IAC WILL <option>` will be answered `IAC DO <option>`).
    pub fn accept_remote(&mut self, option: u8) -> &mut Negotiator {
        self.accepted[option as usize] = true;
        self
    }

    /// Offers to perform `option` on this side, appending
    /// `IAC WILL <option>` to `out` if that is not already outstanding or
    /// agreed.
    ///
    /// Implies [`Negotiator::offer_local`]: a side that asks to enable an
    /// option must also be willing to enable it when the request crosses
    /// with the peer's own.
    pub fn request_local(&mut self, option: u8, out: &mut Vec<u8>) {
        self.offered[option as usize] = true;
        let slot = &mut self.us[option as usize];
        match *slot {
            Q::No => {
                *slot = Q::WantYes;
                out.extend_from_slice(&super::negotiation(cmd::WILL, option));
            }
            Q::Yes | Q::WantYes | Q::WantNoOpposite => {}
            Q::WantNo => *slot = Q::WantNoOpposite,
            Q::WantYesOpposite => *slot = Q::WantYes,
        }
    }

    /// Asks the peer to perform `option`, appending `IAC DO <option>` to
    /// `out`. Implies [`Negotiator::accept_remote`], for the same reason
    /// [`Negotiator::request_local`] implies its counterpart.
    pub fn request_remote(&mut self, option: u8, out: &mut Vec<u8>) {
        self.accepted[option as usize] = true;
        let slot = &mut self.them[option as usize];
        match *slot {
            Q::No => {
                *slot = Q::WantYes;
                out.extend_from_slice(&super::negotiation(cmd::DO, option));
            }
            Q::Yes | Q::WantYes | Q::WantNoOpposite => {}
            Q::WantNo => *slot = Q::WantNoOpposite,
            Q::WantYesOpposite => *slot = Q::WantYes,
        }
    }

    /// Withdraws an option this side performs, appending
    /// `IAC WONT <option>` to `out`.
    ///
    /// The mirror of [`Negotiator::request_local`], and the reason this
    /// state machine has "opposite" states at all: a disable requested
    /// while an enable is still unanswered cannot be sent yet, so it is
    /// queued and sent when the answer arrives. Doing it the obvious way
    /// — sending `WONT` immediately — leaves the two sides disagreeing
    /// about which reply belongs to which request.
    pub fn disable_local(&mut self, option: u8, out: &mut Vec<u8>) {
        self.offered[option as usize] = false;
        let slot = &mut self.us[option as usize];
        match *slot {
            Q::No | Q::WantNo | Q::WantYesOpposite => {}
            Q::Yes => {
                *slot = Q::WantNo;
                out.extend_from_slice(&super::negotiation(cmd::WONT, option));
            }
            Q::WantNoOpposite => *slot = Q::WantNo,
            Q::WantYes => *slot = Q::WantYesOpposite,
        }
    }

    /// Asks the peer to stop performing an option, appending
    /// `IAC DONT <option>` to `out`. The mirror of
    /// [`Negotiator::request_remote`]; see [`Negotiator::disable_local`]
    /// for why a queue is involved.
    pub fn disable_remote(&mut self, option: u8, out: &mut Vec<u8>) {
        self.accepted[option as usize] = false;
        let slot = &mut self.them[option as usize];
        match *slot {
            Q::No | Q::WantNo | Q::WantYesOpposite => {}
            Q::Yes => {
                *slot = Q::WantNo;
                out.extend_from_slice(&super::negotiation(cmd::DONT, option));
            }
            Q::WantNoOpposite => *slot = Q::WantNo,
            Q::WantYes => *slot = Q::WantYesOpposite,
        }
    }

    /// Feeds one received negotiation in, appending whatever answer RFC
    /// 1143 requires to `out`, and reporting an option that actually
    /// changed state.
    ///
    /// A command that is not one of the four negotiation commands is
    /// ignored and answers nothing — [`crate::Event::Command`] carries
    /// those, and they are not negotiation.
    pub fn receive(&mut self, command: u8, option: u8, out: &mut Vec<u8>) -> Option<Change> {
        match command {
            cmd::WILL => self.receive_positive(Side::Remote, option, out),
            cmd::WONT => self.receive_negative(Side::Remote, option, out),
            cmd::DO => self.receive_positive(Side::Local, option, out),
            cmd::DONT => self.receive_negative(Side::Local, option, out),
            _ => None,
        }
    }

    /// True once this side has agreed to perform `option`.
    pub fn local_enabled(&self, option: u8) -> bool {
        self.us[option as usize] == Q::Yes
    }

    /// True once the peer has agreed to perform `option`.
    pub fn remote_enabled(&self, option: u8) -> bool {
        self.them[option as usize] == Q::Yes
    }

    /// Every option this side has agreed to perform, ascending.
    ///
    /// For reporting what a connection actually negotiated — which is
    /// worth printing, because "the session opened" and "the options the
    /// session needs were agreed" are different facts and only the second
    /// one predicts whether the terminal will behave.
    pub fn enabled_local(&self) -> Vec<u8> {
        Self::enabled(&self.us)
    }

    /// Every option the peer has agreed to perform, ascending.
    pub fn enabled_remote(&self) -> Vec<u8> {
        Self::enabled(&self.them)
    }

    fn enabled(states: &[Q; 256]) -> Vec<u8> {
        states
            .iter()
            .enumerate()
            .filter(|&(_, &q)| q == Q::Yes)
            .map(|(i, _)| i as u8)
            .collect()
    }

    /// `WILL` (about the peer) and `DO` (about us) are the same state
    /// machine with the answers swapped, which is why they share this
    /// function rather than being written twice with one transition
    /// different.
    fn receive_positive(&mut self, side: Side, option: u8, out: &mut Vec<u8>) -> Option<Change> {
        let (yes, no) = Self::answers(side);
        let willing = match side {
            Side::Local => self.offered[option as usize],
            Side::Remote => self.accepted[option as usize],
        };
        let slot = self.slot(side, option);
        match *slot {
            Q::No => {
                if willing {
                    *slot = Q::Yes;
                    out.extend_from_slice(&super::negotiation(yes, option));
                    Some(Change { side, option, enabled: true })
                } else {
                    // The refusal that must not be skipped: a request left
                    // unanswered can stall a peer indefinitely.
                    out.extend_from_slice(&super::negotiation(no, option));
                    None
                }
            }
            // Already on, and this is a duplicate offer, not a request.
            // Answering would start a loop.
            Q::Yes => None,
            // RFC 1143: "Error: DONT answered by WILL." Take the peer's
            // word for the resulting state rather than arguing.
            Q::WantNo => {
                *slot = Q::No;
                None
            }
            Q::WantNoOpposite => {
                *slot = Q::Yes;
                Some(Change { side, option, enabled: true })
            }
            // The confirmation of our own request. Silence is required
            // here; a reply would be a fresh request and would loop.
            Q::WantYes => {
                *slot = Q::Yes;
                Some(Change { side, option, enabled: true })
            }
            // We asked to enable, then queued a disable behind it.
            Q::WantYesOpposite => {
                *slot = Q::WantNo;
                out.extend_from_slice(&super::negotiation(no, option));
                None
            }
        }
    }

    fn receive_negative(&mut self, side: Side, option: u8, out: &mut Vec<u8>) -> Option<Change> {
        let (yes, no) = Self::answers(side);
        let slot = self.slot(side, option);
        match *slot {
            // Already off. Answering a refusal with a refusal loops.
            Q::No => None,
            // A peer may disable an option unilaterally at any time, and
            // the acknowledgement is required.
            Q::Yes => {
                *slot = Q::No;
                out.extend_from_slice(&super::negotiation(no, option));
                Some(Change { side, option, enabled: false })
            }
            Q::WantNo => {
                *slot = Q::No;
                None
            }
            Q::WantNoOpposite => {
                *slot = Q::WantYes;
                out.extend_from_slice(&super::negotiation(yes, option));
                None
            }
            // Our request was refused. Nothing changed state, so there is
            // nothing to report -- a caller learns the option is off by
            // it never having come on.
            Q::WantYes | Q::WantYesOpposite => {
                *slot = Q::No;
                None
            }
        }
    }

    /// The two commands used to speak about `side`: the agreement and the
    /// refusal.
    fn answers(side: Side) -> (u8, u8) {
        match side {
            Side::Local => (cmd::WILL, cmd::WONT),
            Side::Remote => (cmd::DO, cmd::DONT),
        }
    }

    fn slot(&mut self, side: Side, option: u8) -> &mut Q {
        match side {
            Side::Local => &mut self.us[option as usize],
            Side::Remote => &mut self.them[option as usize],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::opt;

    /// Every assertion is against the literal bytes RFC 854 defines, so a
    /// symmetric mistake in this crate's own encoder cannot hide here.
    fn bytes(f: impl FnOnce(&mut Negotiator, &mut Vec<u8>)) -> Vec<u8> {
        let mut n = Negotiator::new();
        let mut out = Vec::new();
        f(&mut n, &mut out);
        out
    }

    #[test]
    fn an_unwanted_option_is_refused_not_ignored() {
        // The single most important behaviour here. A server that offers
        // to echo, or asks for LINEMODE, must get an answer.
        assert_eq!(
            bytes(|n, out| {
                let _ = n.receive(cmd::WILL, opt::ECHO, out);
            }),
            vec![0xFF, 0xFE, 0x01], // IAC DONT ECHO
        );
        assert_eq!(
            bytes(|n, out| {
                let _ = n.receive(cmd::DO, opt::LINEMODE, out);
            }),
            vec![0xFF, 0xFC, 0x22], // IAC WONT LINEMODE
        );
    }

    #[test]
    fn an_accepted_offer_is_agreed_and_recorded() {
        let mut n = Negotiator::new();
        n.accept_remote(opt::SUPPRESS_GO_AHEAD);
        let mut out = Vec::new();
        let change = n.receive(cmd::WILL, opt::SUPPRESS_GO_AHEAD, &mut out);
        assert_eq!(out, vec![0xFF, 0xFD, 0x03]); // IAC DO SGA
        assert_eq!(
            change,
            Some(Change {
                side: Side::Remote,
                option: opt::SUPPRESS_GO_AHEAD,
                enabled: true
            })
        );
        assert!(n.remote_enabled(opt::SUPPRESS_GO_AHEAD));
        // ...and the option this side performs is a different switch,
        // untouched by the peer enabling its own.
        assert!(!n.local_enabled(opt::SUPPRESS_GO_AHEAD));
    }

    #[test]
    fn a_do_for_an_offered_option_is_agreed() {
        let mut n = Negotiator::new();
        n.offer_local(opt::TERMINAL_TYPE);
        let mut out = Vec::new();
        let change = n.receive(cmd::DO, opt::TERMINAL_TYPE, &mut out);
        assert_eq!(out, vec![0xFF, 0xFB, 0x18]); // IAC WILL TERMINAL-TYPE
        assert_eq!(
            change,
            Some(Change {
                side: Side::Local,
                option: opt::TERMINAL_TYPE,
                enabled: true
            })
        );
        assert!(n.local_enabled(opt::TERMINAL_TYPE));
    }

    #[test]
    fn a_confirmation_is_never_answered() {
        // The loop this whole state machine exists to prevent: we ask,
        // the peer agrees, and we must say nothing.
        let mut n = Negotiator::new();
        let mut out = Vec::new();
        n.request_local(opt::NAWS, &mut out);
        assert_eq!(out, vec![0xFF, 0xFB, 0x1F]); // IAC WILL NAWS
        out.clear();
        let change = n.receive(cmd::DO, opt::NAWS, &mut out);
        assert!(out.is_empty(), "a confirmation must produce no reply");
        assert_eq!(
            change,
            Some(Change {
                side: Side::Local,
                option: opt::NAWS,
                enabled: true
            })
        );
    }

    #[test]
    fn a_duplicate_offer_of_an_enabled_option_is_not_answered() {
        // Some servers re-announce. Answering would restart negotiation
        // and, with a peer that does the same, never stop.
        let mut n = Negotiator::new();
        n.accept_remote(opt::ECHO);
        let mut out = Vec::new();
        assert!(n.receive(cmd::WILL, opt::ECHO, &mut out).is_some());
        out.clear();
        assert_eq!(n.receive(cmd::WILL, opt::ECHO, &mut out), None);
        assert!(out.is_empty());
    }

    #[test]
    fn a_refused_request_reports_no_change_and_says_nothing_further() {
        let mut n = Negotiator::new();
        let mut out = Vec::new();
        n.request_remote(opt::ECHO, &mut out);
        out.clear();
        assert_eq!(n.receive(cmd::WONT, opt::ECHO, &mut out), None);
        assert!(out.is_empty(), "a refusal of our request needs no reply");
        assert!(!n.remote_enabled(opt::ECHO));
    }

    #[test]
    fn a_peer_disabling_an_agreed_option_is_acknowledged() {
        let mut n = Negotiator::new();
        n.accept_remote(opt::ECHO);
        let mut out = Vec::new();
        assert!(n.receive(cmd::WILL, opt::ECHO, &mut out).is_some());
        out.clear();
        let change = n.receive(cmd::WONT, opt::ECHO, &mut out);
        assert_eq!(out, vec![0xFF, 0xFE, 0x01]); // IAC DONT ECHO
        assert_eq!(
            change,
            Some(Change {
                side: Side::Remote,
                option: opt::ECHO,
                enabled: false
            })
        );
        assert!(!n.remote_enabled(opt::ECHO));
    }

    #[test]
    fn a_wont_for_an_option_that_was_never_on_is_ignored() {
        assert_eq!(
            bytes(|n, out| {
                let _ = n.receive(cmd::WONT, opt::ECHO, out);
            }),
            Vec::<u8>::new()
        );
        assert_eq!(
            bytes(|n, out| {
                let _ = n.receive(cmd::DONT, opt::NAWS, out);
            }),
            Vec::<u8>::new()
        );
    }

    #[test]
    fn crossed_requests_settle_without_a_loop() {
        // Both sides ask at the same moment: we send WILL, and the peer's
        // own DO is already in flight. It must read as the confirmation
        // it is, not as a fresh request.
        let mut n = Negotiator::new();
        let mut out = Vec::new();
        n.request_local(opt::SUPPRESS_GO_AHEAD, &mut out);
        out.clear();
        let change = n.receive(cmd::DO, opt::SUPPRESS_GO_AHEAD, &mut out);
        assert!(out.is_empty());
        assert!(change.is_some());
        assert!(n.local_enabled(opt::SUPPRESS_GO_AHEAD));
    }

    #[test]
    fn repeating_a_request_that_is_already_outstanding_sends_nothing() {
        let mut n = Negotiator::new();
        let mut out = Vec::new();
        n.request_remote(opt::SUPPRESS_GO_AHEAD, &mut out);
        assert_eq!(out.len(), 3);
        out.clear();
        n.request_remote(opt::SUPPRESS_GO_AHEAD, &mut out);
        assert!(out.is_empty(), "the request is already in flight");
    }

    #[test]
    fn the_two_sides_of_one_option_are_independent_switches() {
        let mut n = Negotiator::new();
        n.offer_local(opt::BINARY).accept_remote(opt::BINARY);
        let mut out = Vec::new();
        assert!(n.receive(cmd::DO, opt::BINARY, &mut out).is_some());
        assert!(n.local_enabled(opt::BINARY));
        assert!(
            !n.remote_enabled(opt::BINARY),
            "agreeing to transmit binary says nothing about receiving it"
        );
    }

    #[test]
    fn withdrawing_an_enabled_option_sends_wont() {
        let mut n = Negotiator::new();
        n.offer_local(opt::NAWS);
        let mut out = Vec::new();
        assert!(n.receive(cmd::DO, opt::NAWS, &mut out).is_some());
        out.clear();
        n.disable_local(opt::NAWS, &mut out);
        assert_eq!(out, vec![0xFF, 0xFC, 0x1F]); // IAC WONT NAWS
        out.clear();
        // The peer acknowledges; nothing further is sent, and the option
        // is off.
        assert_eq!(n.receive(cmd::DONT, opt::NAWS, &mut out), None);
        assert!(out.is_empty());
        assert!(!n.local_enabled(opt::NAWS));
    }

    #[test]
    fn withdrawing_an_option_that_is_off_sends_nothing() {
        assert_eq!(
            bytes(|n, out| n.disable_local(opt::NAWS, out)),
            Vec::<u8>::new()
        );
        assert_eq!(
            bytes(|n, out| n.disable_remote(opt::ECHO, out)),
            Vec::<u8>::new()
        );
    }

    #[test]
    fn a_disable_queued_behind_an_unanswered_enable_waits_its_turn() {
        // The case the "opposite" states exist for. Sending WONT here,
        // before the WILL has been answered, would leave the peer's reply
        // ambiguous -- it cannot tell which request it belongs to.
        let mut n = Negotiator::new();
        let mut out = Vec::new();
        n.request_local(opt::NAWS, &mut out); // IAC WILL NAWS
        out.clear();
        n.disable_local(opt::NAWS, &mut out);
        assert!(out.is_empty(), "the enable is still unanswered");
        // The peer agrees to the enable. Only now does the queued disable
        // go out, and the option must NOT be reported as enabled.
        let change = n.receive(cmd::DO, opt::NAWS, &mut out);
        assert_eq!(out, vec![0xFF, 0xFC, 0x1F]); // IAC WONT NAWS
        assert_eq!(change, None);
        assert!(!n.local_enabled(opt::NAWS));
    }

    #[test]
    fn a_non_negotiation_command_is_not_answered() {
        assert_eq!(
            bytes(|n, out| {
                let _ = n.receive(cmd::NOP, opt::ECHO, out);
            }),
            Vec::<u8>::new()
        );
    }
}
