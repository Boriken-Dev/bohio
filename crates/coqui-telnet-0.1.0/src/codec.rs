//! The framing layer: `IAC` escaping on the way out, and an incremental
//! de-framer on the way in.

use crate::cmd;

/// What [`Decoder::feed`] found in the byte stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Ordinary payload, already un-escaped (`IAC IAC` collapsed to a
    /// single 0xFF). This is what a terminal renders.
    Data(Vec<u8>),
    /// `IAC WILL|WONT|DO|DONT <option>`. Feed it to
    /// [`crate::Negotiator::receive`].
    Negotiation { command: u8, option: u8 },
    /// `IAC SB <option> <body> IAC SE`, with `body` un-escaped and the
    /// option code **removed** — it is the `option` field, not the first
    /// byte of `body`.
    Subnegotiation { option: u8, body: Vec<u8> },
    /// Any other `IAC <command>`: `NOP`, `AYT`, `IP`, a stray `GA`. Named
    /// rather than swallowed, so a caller that cares can answer one and a
    /// caller that does not can ignore it deliberately.
    Command(u8),
}

/// Incremental de-framer.
///
/// Carries partial state across calls — mid-`IAC`, mid-subnegotiation —
/// because a TCP read boundary lands wherever the network puts it,
/// including between the `IAC` and the `SE` that ends a subnegotiation.
/// A decoder that assumed each read held whole commands would work on
/// every test and fail against a slow link, which is the worst possible
/// distribution of failures.
#[derive(Debug)]
pub struct Decoder {
    state: State,
    data: Vec<u8>,
    subneg: Vec<u8>,
}

#[derive(Debug)]
enum State {
    /// Ordinary data.
    Data,
    /// Seen `IAC`, waiting for the command byte.
    Iac,
    /// Seen `IAC WILL|WONT|DO|DONT`, waiting for the option byte.
    Negotiating(u8),
    /// Inside `IAC SB ... `, accumulating.
    Subneg,
    /// Inside a subnegotiation, seen `IAC`.
    SubnegIac,
}

impl Default for Decoder {
    fn default() -> Self {
        Decoder::new()
    }
}

impl Decoder {
    pub fn new() -> Decoder {
        Decoder {
            state: State::Data,
            data: Vec::new(),
            subneg: Vec::new(),
        }
    }

    /// Feeds raw bytes in and returns every event they completed, in
    /// order.
    ///
    /// Data bytes are coalesced into as few [`Event::Data`]s as possible
    /// rather than one per byte, but the seams are **not** meaningful: a
    /// literal 0xFF in the payload splits a run in two, because on seeing
    /// the first `IAC` the decoder cannot yet know whether a second one
    /// or a command byte follows. A consumer must treat `Data` as "more
    /// bytes arrived", exactly as it must for any chunking a TCP read
    /// boundary produces.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Event> {
        let mut events = Vec::new();
        for &b in bytes {
            match self.state {
                State::Data => {
                    if b == cmd::IAC {
                        self.flush(&mut events);
                        self.state = State::Iac;
                    } else {
                        self.data.push(b);
                    }
                }
                State::Iac => self.after_iac(b, &mut events),
                State::Negotiating(command) => {
                    events.push(Event::Negotiation { command, option: b });
                    self.state = State::Data;
                }
                State::Subneg => {
                    if b == cmd::IAC {
                        self.state = State::SubnegIac;
                    } else {
                        self.subneg.push(b);
                    }
                }
                State::SubnegIac => match b {
                    cmd::IAC => {
                        self.subneg.push(cmd::IAC);
                        self.state = State::Subneg;
                    }
                    cmd::SE => {
                        let body = std::mem::take(&mut self.subneg);
                        // An empty subnegotiation (`IAC SB IAC SE`) names
                        // no option and carries nothing; there is no
                        // event to report, and inventing one would make
                        // every consumer handle a case no peer sends.
                        if let Some((&option, rest)) = body.split_first() {
                            events.push(Event::Subnegotiation {
                                option,
                                body: rest.to_vec(),
                            });
                        }
                        self.state = State::Data;
                    }
                    _ => {
                        // `IAC <anything else>` inside a subnegotiation is
                        // malformed. The partial body is discarded and the
                        // command is processed as an ordinary one, rather
                        // than resynchronising blindly to data: a peer
                        // that got this wrong is likelier to have sent a
                        // real command than a truncated payload, and
                        // wedging the parser is the one outcome with no
                        // way back.
                        self.subneg.clear();
                        self.after_iac(b, &mut events);
                    }
                },
            }
        }
        self.flush(&mut events);
        events
    }

    /// Handles the byte immediately after an `IAC`. Shared by the
    /// ordinary path and by the malformed-subnegotiation recovery above,
    /// so both agree on what each command byte means.
    fn after_iac(&mut self, b: u8, events: &mut Vec<Event>) {
        match b {
            cmd::IAC => {
                // `IAC IAC` in the data stream is a literal 0xFF.
                self.data.push(cmd::IAC);
                self.state = State::Data;
            }
            cmd::WILL | cmd::WONT | cmd::DO | cmd::DONT => {
                self.state = State::Negotiating(b);
            }
            cmd::SB => {
                self.subneg.clear();
                self.state = State::Subneg;
            }
            other => {
                events.push(Event::Command(other));
                self.state = State::Data;
            }
        }
    }

    fn flush(&mut self, events: &mut Vec<Event>) {
        if !self.data.is_empty() {
            events.push(Event::Data(std::mem::take(&mut self.data)));
        }
    }
}

/// Escapes outbound payload: a literal 0xFF becomes `IAC IAC`, and
/// nothing else changes.
///
/// This is the right function once `BINARY` (RFC 856) is negotiated in
/// the transmit direction. Without it, use [`escape_nvt`].
pub fn escape(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    escape_into(&mut out, data);
    out
}

/// [`escape`], appending to a buffer the caller already has.
pub fn escape_into(out: &mut Vec<u8>, data: &[u8]) {
    for &b in data {
        out.push(b);
        if b == cmd::IAC {
            out.push(cmd::IAC);
        }
    }
}

/// Escapes outbound payload for an **NVT** stream — the default, before
/// `BINARY` is negotiated.
///
/// Two rules, not one. RFC 854 requires the `IAC` doubling of [`escape`],
/// and it also requires that a `CR` be followed by either `LF` (a new
/// line) or `NUL` (a carriage return with no line feed): "the CR
/// character must be avoided in other contexts". A bare `CR` — which is
/// exactly what a terminal frontend sends when the user presses Enter —
/// is therefore sent as `CR NUL`.
///
/// This matters more than its size suggests: a server whose line
/// discipline is waiting for a properly terminated CR sees a bare one as
/// an incomplete line, so the symptom of getting it wrong is that Enter
/// does nothing and the session looks hung.
///
/// **Chunk boundaries**: a buffer ending in `CR` is treated as a bare
/// `CR`, since this function is stateless. The worst case is a `CR NUL`
/// followed by the `LF` that begins the next buffer, which a server reads
/// as a carriage return and then a line feed — the same place the cursor
/// would have ended up.
pub fn escape_nvt(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut i = 0;
    while i < data.len() {
        let b = data[i];
        out.push(b);
        if b == cmd::IAC {
            out.push(cmd::IAC);
        } else if b == b'\r' {
            match data.get(i + 1) {
                Some(b'\n') | Some(0) => {
                    // Already a legal pair; pass the second byte through
                    // untouched rather than re-examining it.
                    out.push(data[i + 1]);
                    i += 1;
                }
                _ => out.push(0),
            }
        }
        i += 1;
    }
    out
}

/// `IAC <command> <option>` — one negotiation, three bytes.
pub fn negotiation(command: u8, option: u8) -> [u8; 3] {
    [cmd::IAC, command, option]
}

/// `IAC SB <option> <escaped body> IAC SE`.
///
/// The body is escaped ([`escape`]'s rule) because an `IAC` inside it
/// would otherwise be read as the end of the subnegotiation. The
/// **option code itself is not escaped**, matching what every Telnet
/// implementation on the wire does; option 255 is assigned (RFC 861's
/// EXOPL) but is not used by anything, and escaping it here would break
/// interoperability with peers that do not expect it.
pub fn subnegotiation(option: u8, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(body.len() + 6);
    out.push(cmd::IAC);
    out.push(cmd::SB);
    out.push(option);
    escape_into(&mut out, body);
    out.push(cmd::IAC);
    out.push(cmd::SE);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::opt;

    // Every expectation below is written as the literal byte sequence the
    // RFC specifies, not as a call to this crate's own encoder. A test
    // that round-trips an encoder through its own decoder passes happily
    // with both halves wrong in the same direction, which is exactly the
    // bug that survives to meet a real server.

    #[test]
    fn negotiation_is_iac_command_option() {
        // RFC 854: "IAC WILL <option code>".
        assert_eq!(negotiation(cmd::WILL, opt::NAWS), [0xFF, 0xFB, 0x1F]);
        assert_eq!(negotiation(cmd::WONT, opt::ECHO), [0xFF, 0xFC, 0x01]);
        assert_eq!(negotiation(cmd::DO, opt::SUPPRESS_GO_AHEAD), [0xFF, 0xFD, 0x03]);
        assert_eq!(negotiation(cmd::DONT, opt::LINEMODE), [0xFF, 0xFE, 0x22]);
    }

    #[test]
    fn naws_subnegotiation_matches_rfc_1073s_own_example() {
        // RFC 1073 section "The Window Size Option": the client sends
        //   IAC SB NAWS <16-bit value> <16-bit value> IAC SE
        // width first, height second, each network byte order. The RFC's
        // worked example is a 24-line, 80-column terminal:
        //   IAC SB NAWS 0 80 0 24 IAC SE
        let wire = subnegotiation(opt::NAWS, &[0, 80, 0, 24]);
        assert_eq!(
            wire,
            vec![0xFF, 0xFA, 0x1F, 0x00, 0x50, 0x00, 0x18, 0xFF, 0xF0]
        );
    }

    #[test]
    fn naws_escapes_a_dimension_of_255() {
        // RFC 1073 is explicit: "As a reminder, the 255 (IAC) character
        // must be doubled if it appears in the subnegotiation." A
        // 255-column terminal is the case that catches an implementation
        // that forgot.
        let wire = subnegotiation(opt::NAWS, &[0, 255, 0, 24]);
        assert_eq!(
            wire,
            vec![0xFF, 0xFA, 0x1F, 0x00, 0xFF, 0xFF, 0x00, 0x18, 0xFF, 0xF0]
        );
    }

    #[test]
    fn terminal_type_is_reply_matches_rfc_1091s_own_example() {
        // RFC 1091: the client answers SEND with
        //   IAC SB TERMINAL-TYPE IS <terminal type string> IAC SE
        // and the RFC's example uses "IBM-3278-2". The string is NOT
        // NUL-terminated and IS is the literal 0.
        let mut body = vec![opt::IS];
        body.extend_from_slice(b"IBM-3278-2");
        let wire = subnegotiation(opt::TERMINAL_TYPE, &body);
        let mut expected = vec![0xFF, 0xFA, 0x18, 0x00];
        expected.extend_from_slice(b"IBM-3278-2");
        expected.extend_from_slice(&[0xFF, 0xF0]);
        assert_eq!(wire, expected);
    }

    #[test]
    fn escape_doubles_only_iac() {
        assert_eq!(escape(b"ab"), b"ab".to_vec());
        assert_eq!(escape(&[0xFF]), vec![0xFF, 0xFF]);
        assert_eq!(escape(&[1, 0xFF, 2]), vec![1, 0xFF, 0xFF, 2]);
        // 0xFE and 0xF0 are command bytes only *after* an IAC; on their
        // own they are ordinary data and must not be touched.
        assert_eq!(escape(&[0xFE, 0xF0]), vec![0xFE, 0xF0]);
    }

    #[test]
    fn escape_nvt_sends_a_bare_cr_as_cr_nul() {
        // RFC 854: "the CR character must be avoided in other contexts"
        // than CR LF and CR NUL. A lone CR is what a terminal sends for
        // Enter.
        assert_eq!(escape_nvt(b"\r"), vec![b'\r', 0]);
        assert_eq!(escape_nvt(b"ls\r"), vec![b'l', b's', b'\r', 0]);
    }

    #[test]
    fn escape_nvt_leaves_legal_cr_pairs_alone() {
        assert_eq!(escape_nvt(b"\r\n"), b"\r\n".to_vec());
        assert_eq!(escape_nvt(&[b'\r', 0]), vec![b'\r', 0]);
        // And the LF of a CR LF must not itself be re-examined: the
        // sequence CR LF CR must come out CR LF CR NUL, not something
        // that double-counts the LF.
        assert_eq!(
            escape_nvt(b"\r\n\r"),
            vec![b'\r', b'\n', b'\r', 0]
        );
    }

    #[test]
    fn escape_nvt_still_doubles_iac() {
        assert_eq!(escape_nvt(&[0xFF, b'\r']), vec![0xFF, 0xFF, b'\r', 0]);
    }

    #[test]
    fn decoder_reports_negotiation_and_the_data_around_it() {
        let mut d = Decoder::new();
        let mut wire = b"hi".to_vec();
        wire.extend_from_slice(&[cmd::IAC, cmd::DO, opt::TERMINAL_TYPE]);
        wire.extend_from_slice(b"bye");
        assert_eq!(
            d.feed(&wire),
            vec![
                Event::Data(b"hi".to_vec()),
                Event::Negotiation {
                    command: cmd::DO,
                    option: opt::TERMINAL_TYPE
                },
                Event::Data(b"bye".to_vec()),
            ]
        );
    }

    #[test]
    fn decoder_unstuffs_iac_iac_into_a_literal_ff() {
        let mut d = Decoder::new();
        // Two Data events, not one: see feed()'s doc for why the seam is
        // real and why it does not matter.
        assert_eq!(
            d.feed(&[b'a', 0xFF, 0xFF, b'b']),
            vec![Event::Data(vec![b'a']), Event::Data(vec![0xFF, b'b'])]
        );
    }

    #[test]
    fn decoder_reads_a_terminal_type_send_subnegotiation() {
        // What a server actually sends to ask for the terminal type:
        // IAC SB TERMINAL-TYPE SEND IAC SE.
        let mut d = Decoder::new();
        assert_eq!(
            d.feed(&[0xFF, 0xFA, 0x18, 0x01, 0xFF, 0xF0]),
            vec![Event::Subnegotiation {
                option: opt::TERMINAL_TYPE,
                body: vec![opt::SEND],
            }]
        );
    }

    #[test]
    fn decoder_unstuffs_inside_a_subnegotiation() {
        let mut d = Decoder::new();
        // A NAWS report of 255 columns, as the peer would send it.
        assert_eq!(
            d.feed(&[0xFF, 0xFA, 0x1F, 0x00, 0xFF, 0xFF, 0x00, 0x18, 0xFF, 0xF0]),
            vec![Event::Subnegotiation {
                option: opt::NAWS,
                body: vec![0, 255, 0, 24],
            }]
        );
    }

    #[test]
    fn decoder_survives_every_split_point_of_one_message() {
        // The failure a TCP read boundary produces, checked at every
        // possible boundary rather than at one hand-picked one -- the
        // hand-picked version of this test passes while the split between
        // IAC and SE still wedges the parser.
        let wire = {
            let mut w = b"pre".to_vec();
            w.extend_from_slice(&[0xFF, 0xFB, 0x03]);
            w.extend_from_slice(&subnegotiation(opt::TERMINAL_TYPE, &[opt::SEND]));
            w.extend_from_slice(b"post");
            w
        };
        let expected = vec![
            Event::Data(b"pre".to_vec()),
            Event::Negotiation {
                command: cmd::WILL,
                option: opt::SUPPRESS_GO_AHEAD,
            },
            Event::Subnegotiation {
                option: opt::TERMINAL_TYPE,
                body: vec![opt::SEND],
            },
            Event::Data(b"post".to_vec()),
        ];
        for split in 0..=wire.len() {
            let mut d = Decoder::new();
            let mut got = d.feed(&wire[..split]);
            got.extend(d.feed(&wire[split..]));
            // Data events may be split differently depending on where the
            // boundary fell; coalesce before comparing, since the seam is
            // explicitly not meaningful.
            assert_eq!(coalesce(got), expected, "split at {split}");
        }
    }

    /// Merges adjacent `Data` events, so a comparison tests the decoded
    /// stream rather than the chunking.
    fn coalesce(events: Vec<Event>) -> Vec<Event> {
        let mut out: Vec<Event> = Vec::new();
        for e in events {
            match (out.last_mut(), e) {
                (Some(Event::Data(prev)), Event::Data(next)) => prev.extend_from_slice(&next),
                (_, e) => out.push(e),
            }
        }
        out
    }

    #[test]
    fn decoder_reports_other_commands_rather_than_swallowing_them() {
        let mut d = Decoder::new();
        assert_eq!(
            d.feed(&[cmd::IAC, cmd::AYT, b'x']),
            vec![Event::Command(cmd::AYT), Event::Data(vec![b'x'])]
        );
    }

    #[test]
    fn decoder_recovers_from_a_malformed_subnegotiation() {
        // IAC SB <opt> <junk> IAC NOP -- a peer that ended a
        // subnegotiation with the wrong command. The partial body is
        // dropped, the command is reported, and the parser is back in
        // data state rather than eating the rest of the session.
        let mut d = Decoder::new();
        assert_eq!(
            d.feed(&[cmd::IAC, cmd::SB, opt::NAWS, 1, 2, cmd::IAC, cmd::NOP, b'k']),
            vec![Event::Command(cmd::NOP), Event::Data(vec![b'k'])]
        );
    }

    #[test]
    fn decoder_ignores_an_empty_subnegotiation() {
        let mut d = Decoder::new();
        assert_eq!(d.feed(&[cmd::IAC, cmd::SB, cmd::IAC, cmd::SE]), vec![]);
    }
}
