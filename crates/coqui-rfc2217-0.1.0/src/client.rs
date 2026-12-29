//! The COM-PORT-OPTION client itself: the command table, the four SET-*
//! encoders, the NOTIFY-* decoder, the negotiation state machine and the
//! session it hands back.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use coqui_serial::join_with_timeout;
use coqui_serial::{ByteSink, DataBits, Parity, PortSettings, StopBits};
use coqui_telnet::{cmd, opt, Decoder, Event};

use crate::wire::{
    data_bits_from_wire, data_bits_to_wire, parity_from_wire, parity_to_wire, stop_bits_from_wire,
    stop_bits_to_wire,
};

/// The port RFC 2217 access servers conventionally listen on.
///
/// Not in the RFC — it has no assigned port — but `ser2net`'s own
/// documentation and example configurations use it, and the convention is
/// strong enough that a URL with no port should mean this one.
pub const DEFAULT_PORT: u16 = 2217;

/// RFC 2217 section 3: "the COM-PORT-OPTION uses Telnet option value 44".
/// Named by the Telnet crate, since an option code belongs to the Telnet
/// registry rather than to this one.
const COM_PORT_OPTION: u8 = opt::COM_PORT_OPTION;

// --- COM-PORT-OPTION subnegotiation command codes ---------------------------
//
// Client-to-server commands are 1..=12 (plus SIGNATURE=0); the
// access server's reply to each uses the same code plus 100. Only the four
// below are implemented as *sent* commands; the corresponding NOTIFY-*
// codes are recognised on receive so a caller can tell whether the peer
// acknowledged them. Table read from the RFC text directly.

const SET_BAUDRATE: u8 = 1;
const SET_DATASIZE: u8 = 2;
const SET_PARITY: u8 = 3;
const SET_STOPSIZE: u8 = 4;

const NOTIFY_OFFSET: u8 = 100;

/// What the peer said it applied, decoded from its NOTIFY-* replies.
///
/// Fields are the **raw wire values**, deliberately: a peer is allowed to
/// answer with a code this crate cannot name, and reporting the byte it
/// actually sent is more useful than discarding it. Use [`Self::data_bits`],
/// [`Self::parity`] and [`Self::stop_bits`] for the interpreted form.
///
/// `None` in any field means that setting's NOTIFY-* reply had not arrived
/// by the time [`connect`] stopped waiting — distinct from "arrived and
/// said something", which is a `Some` whatever the value.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct NegotiatedSettings {
    pub baud: Option<u32>,
    pub data_bits: Option<u8>,
    pub parity: Option<u8>,
    pub stop_bits: Option<u8>,
}

impl NegotiatedSettings {
    /// The acknowledged data bits, or `None` if the peer did not answer or
    /// answered with a value outside RFC 2217's table.
    pub fn data_bits(&self) -> Option<DataBits> {
        self.data_bits.and_then(data_bits_from_wire)
    }

    /// The acknowledged parity, same two reasons for `None`.
    pub fn parity(&self) -> Option<Parity> {
        self.parity.and_then(parity_from_wire)
    }

    /// The acknowledged stop bits, same two reasons for `None`.
    pub fn stop_bits(&self) -> Option<StopBits> {
        self.stop_bits.and_then(stop_bits_from_wire)
    }
}

/// What the client asks the peer to set.
///
/// No flow-control field: sending one would need the SET-CONTROL
/// subnegotiation, which this crate does not implement, and a field that
/// is silently never transmitted is worse than an absent one. Convert from
/// a [`PortSettings`] with `.into()` — that conversion is where the
/// dropped flow control becomes visible.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RequestedSettings {
    pub baud: u32,
    pub data_bits: DataBits,
    pub parity: Parity,
    pub stop_bits: StopBits,
}

impl From<PortSettings> for RequestedSettings {
    /// Drops `PortSettings::flow_control`, which RFC 2217 would carry in
    /// SET-CONTROL — see the crate documentation's "not implemented" list.
    /// Everything else transfers unchanged.
    fn from(value: PortSettings) -> Self {
        Self {
            baud: value.baud,
            data_bits: value.data_bits,
            parity: value.parity,
            stop_bits: value.stop_bits,
        }
    }
}

/// Encodes a COM-PORT-OPTION subnegotiation: the command byte followed by
/// its payload, wrapped in `IAC SB COM-PORT-OPTION ... IAC SE`.
///
/// The IAC-stuffing RFC 2217 requires — "If an IAC character appears in
/// the text it must be translated to IAC-IAC to avoid conflict with the
/// IAC which terminates the command" — is inherited from ordinary Telnet
/// subnegotiation framing rather than being RFC 2217's own rule, which is
/// why `coqui_telnet::subnegotiation` is what does it here.
fn encode_subneg(command: u8, payload: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(payload.len() + 1);
    body.push(command);
    body.extend_from_slice(payload);
    coqui_telnet::subnegotiation(COM_PORT_OPTION, &body)
}

fn set_baudrate_cmd(baud: u32) -> Vec<u8> {
    encode_subneg(SET_BAUDRATE, &baud.to_be_bytes())
}

fn set_datasize_cmd(bits: DataBits) -> Vec<u8> {
    encode_subneg(SET_DATASIZE, &[data_bits_to_wire(bits)])
}

fn set_parity_cmd(parity: Parity) -> Vec<u8> {
    encode_subneg(SET_PARITY, &[parity_to_wire(parity)])
}

fn set_stopsize_cmd(stop: StopBits) -> Vec<u8> {
    encode_subneg(SET_STOPSIZE, &[stop_bits_to_wire(stop)])
}

/// What negotiation established, handed back alongside the session so the
/// caller can report or act on a peer that ignored part of the request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NegotiationOutcome {
    pub option_accepted: bool,
    pub settings: NegotiatedSettings,
}

/// A live RFC 2217 session: the negotiated socket, plus the reader thread
/// draining it into the sink.
#[derive(Debug)]
pub struct Rfc2217Session {
    writer: Mutex<TcpStream>,
    stop: Arc<AtomicBool>,
    reader_thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

/// Connects, performs the `IAC WILL COM-PORT-OPTION` / `IAC DO
/// COM-PORT-OPTION` handshake, sends the four core SET-* subnegotiations,
/// waits (bounded by `negotiation_timeout`) for their NOTIFY-*
/// acknowledgements, then hands the socket to a reader thread.
///
/// Negotiation happens **synchronously, before this returns**, so the
/// caller knows whether the peer really is an RFC 2217 access server
/// before it reports a session open. Returning a working byte pipe from a
/// peer that never answered would be a silent downgrade to an
/// unnegotiated socket wearing this crate's name.
///
/// # Errors
///
/// The connection failing, the peer closing mid-negotiation, and the peer
/// refusing or ignoring COM-PORT-OPTION are all errors. A peer that
/// accepts the option but does not acknowledge every setting is **not**:
/// the session opens and the unanswered fields of
/// [`NegotiationOutcome::settings`] are `None`, which is a distinction the
/// caller is better placed to judge than this function.
pub fn connect(
    host: &str,
    port: u16,
    requested: &RequestedSettings,
    negotiation_timeout: Duration,
    sink: Arc<dyn ByteSink>,
) -> std::io::Result<(Arc<Rfc2217Session>, NegotiationOutcome)> {
    let mut stream = TcpStream::connect((host, port))?;
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(Duration::from_millis(200)))?;

    // IAC WILL COM-PORT-OPTION -- the client offering to use the option,
    // per RFC 2217 section 3's own worked example ("Typically a client
    // will use WILL and WONT").
    stream.write_all(&coqui_telnet::negotiation(cmd::WILL, COM_PORT_OPTION))?;
    stream.flush()?;

    let mut defrag = Decoder::new();
    let mut option_accepted = false;
    let mut option_decided = false;
    let mut settings = NegotiatedSettings::default();
    let mut sent_requests = false;
    let deadline = Instant::now() + negotiation_timeout;
    let mut buf = [0u8; 4096];
    let mut leftover_data: Vec<u8> = Vec::new();

    // Negotiation loop: read until the peer has answered WILL/DO for
    // option 44 AND (if it accepted) this client has sent its SET-*
    // requests and heard back all four NOTIFY-* replies, or the timeout
    // elapses. Any plain `Data` bytes seen during this phase (a chatty
    // peer sending banner text before finishing negotiation, which real
    // Telnet daemons do) are buffered in `leftover_data` and handed to the
    // sink once the reader thread takes over, rather than dropped.
    while Instant::now() < deadline {
        let n = match stream.read(&mut buf) {
            Ok(0) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "peer closed the connection during RFC 2217 negotiation",
                ));
            }
            Ok(n) => n,
            Err(e)
                if e.kind() == std::io::ErrorKind::TimedOut
                    || e.kind() == std::io::ErrorKind::WouldBlock =>
            {
                continue;
            }
            Err(e) => return Err(e),
        };

        for event in defrag.feed(&buf[..n]) {
            match event {
                Event::Data(d) => leftover_data.extend_from_slice(&d),
                Event::Negotiation { command, option } if option == COM_PORT_OPTION => {
                    match command {
                        cmd::DO => {
                            option_accepted = true;
                            option_decided = true;
                        }
                        cmd::DONT => {
                            option_accepted = false;
                            option_decided = true;
                        }
                        _ => {}
                    }
                }
                Event::Negotiation { .. } => {
                    // Any other Telnet option the peer proposes (ECHO,
                    // SGA, BINARY, ...) is neither accepted nor refused:
                    // this client implements no general Telnet option
                    // negotiation beyond COM-PORT-OPTION. Ignoring an
                    // unsolicited WILL/DO is ordinary RFC 854 behaviour
                    // for an option a peer does not implement, but it is
                    // weaker than answering, and some peers wait for an
                    // answer before saying anything. `coqui_telnet`'s
                    // `Negotiator` is what would refuse them properly;
                    // adopting it here changes a live-verified exchange
                    // and so is its own change, not a tidy-up.
                }
                Event::Subnegotiation { option, body } if option == COM_PORT_OPTION => {
                    apply_notify(&mut settings, &body);
                }
                Event::Subnegotiation { .. } => {}
                // Not negotiation, and not this client's business.
                Event::Command(_) => {}
            }
        }

        if option_decided && !option_accepted {
            break;
        }
        if option_decided && option_accepted && !sent_requests {
            let mut out = Vec::new();
            out.extend(set_baudrate_cmd(requested.baud));
            out.extend(set_datasize_cmd(requested.data_bits));
            out.extend(set_parity_cmd(requested.parity));
            out.extend(set_stopsize_cmd(requested.stop_bits));
            stream.write_all(&out)?;
            stream.flush()?;
            sent_requests = true;
        }
        if sent_requests
            && settings.baud.is_some()
            && settings.data_bits.is_some()
            && settings.parity.is_some()
            && settings.stop_bits.is_some()
        {
            break;
        }
    }

    let outcome = NegotiationOutcome {
        option_accepted,
        settings,
    };

    if !option_accepted {
        return Err(std::io::Error::other(
            "peer refused (or never answered) IAC DO COM-PORT-OPTION -- \
             this does not look like an RFC 2217 access server",
        ));
    }

    // Any plain data bytes already seen (peer banner text, etc.) are
    // delivered to the sink now, before the reader thread starts, so
    // nothing is lost and nothing is delivered twice.
    if !leftover_data.is_empty() {
        sink.on_bytes(&leftover_data);
    }

    let mut reader_stream = stream.try_clone()?;
    let writer_stream = stream;

    let stop = Arc::new(AtomicBool::new(false));
    let reader_stop = stop.clone();
    let reader_sink = sink.clone();
    // The negotiation decoder **moves into** the reader thread rather than
    // being replaced by a fresh one. The loop above breaks the instant its
    // exit condition is met, which can be in the middle of a frame: if the
    // read that completed the fourth NOTIFY-* also carried the head of the
    // peer's next `IAC SB`, that head is already consumed and lives in
    // this decoder's mid-frame state. A new `Decoder` starts in
    // `State::Data`, so the tail bytes -- the payload and the closing `IAC
    // SE` -- would be parsed as ordinary data and handed to the sink as
    // garbage on a live console.
    //
    // Nothing bounds where a TCP read boundary lands, so this is not a
    // rare case to be tolerated; it is the same reason `Decoder` carries
    // partial state across `feed` calls at all. Pinned by
    // `a_subnegotiation_split_across_the_reader_handoff_is_not_delivered_as_data`.
    let reader_thread = std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        loop {
            if reader_stop.load(Ordering::Relaxed) {
                break;
            }
            match reader_stream.read(&mut buf) {
                Ok(0) => {
                    reader_sink.on_closed("the connection was closed by the peer");
                    break;
                }
                Ok(n) => {
                    for event in defrag.feed(&buf[..n]) {
                        match event {
                            Event::Data(d) => reader_sink.on_bytes(&d),
                            // Negotiation/subnegotiation traffic after the
                            // initial handshake (e.g. a peer re-announcing
                            // NOTIFY-* on its own initiative, which RFC
                            // 2217 explicitly allows) is parsed so it does
                            // not corrupt the data stream, but not acted
                            // on: `NegotiationOutcome` is a snapshot of
                            // the handshake, not a live view. Recorded
                            // here as a named gap rather than silently
                            // absent.
                            Event::Negotiation { .. } => {}
                            Event::Subnegotiation { .. } => {}
                            Event::Command(_) => {}
                        }
                    }
                }
                Err(e)
                    if e.kind() == std::io::ErrorKind::TimedOut
                        || e.kind() == std::io::ErrorKind::WouldBlock =>
                {
                    continue;
                }
                Err(e) => {
                    reader_sink.on_closed(&e.to_string());
                    break;
                }
            }
        }
    });

    Ok((
        Arc::new(Rfc2217Session {
            writer: Mutex::new(writer_stream),
            stop,
            reader_thread: Mutex::new(Some(reader_thread)),
        }),
        outcome,
    ))
}

/// Decodes a COM-PORT-OPTION subnegotiation body whose leading command
/// byte is one of the NOTIFY-* codes (101/102/103/104) into
/// [`NegotiatedSettings`], ignoring anything else — SIGNATURE replies,
/// NOTIFY-LINESTATE/MODEMSTATE, or any command this crate does not send
/// and therefore expects no reply for.
fn apply_notify(settings: &mut NegotiatedSettings, body: &[u8]) {
    let Some((&command, rest)) = body.split_first() else {
        return;
    };
    match command {
        c if c == SET_BAUDRATE + NOTIFY_OFFSET && rest.len() >= 4 => {
            let bytes: [u8; 4] = [rest[0], rest[1], rest[2], rest[3]];
            settings.baud = Some(u32::from_be_bytes(bytes));
        }
        c if c == SET_DATASIZE + NOTIFY_OFFSET && !rest.is_empty() => {
            settings.data_bits = Some(rest[0]);
        }
        c if c == SET_PARITY + NOTIFY_OFFSET && !rest.is_empty() => {
            settings.parity = Some(rest[0]);
        }
        c if c == SET_STOPSIZE + NOTIFY_OFFSET && !rest.is_empty() => {
            settings.stop_bits = Some(rest[0]);
        }
        _ => {}
    }
}

impl Rfc2217Session {
    /// Sends `data` to the far end, IAC-stuffing it on the way — a literal
    /// 0xFF in the payload must become `IAC IAC` or the peer reads it as
    /// the start of a command.
    ///
    /// Deliberately `coqui_telnet::escape` and **not** `escape_nvt`: a
    /// serial line carries an arbitrary byte stream, and the NVT rule that
    /// turns a bare `CR` into `CR NUL` would inject a NUL into a line that
    /// never asked for one. That is the opposite of the choice an
    /// interactive Telnet client makes, and getting it backwards is
    /// invisible until something on the far end parses the NUL.
    pub fn write(&self, data: &[u8]) -> std::io::Result<()> {
        let stuffed = coqui_telnet::escape(data);
        let mut w = self.writer.lock().expect("rfc2217 writer mutex poisoned");
        w.write_all(&stuffed)?;
        w.flush()
    }

    /// Stops the reader thread and shuts down the socket's read half.
    ///
    /// Bounded, not guaranteed: see the crate documentation's note on
    /// liveness for why this cannot promise the sink is finished with, and
    /// what the caller owes instead.
    pub fn close(&self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Ok(stream) = self.writer.lock().map(|w| w.try_clone())
            && let Ok(stream) = stream
        {
            let _ = stream.shutdown(std::net::Shutdown::Read);
        }
        let handle = self
            .reader_thread
            .lock()
            .expect("rfc2217 reader-thread mutex poisoned")
            .take();
        if let Some(handle) = handle {
            join_with_timeout(handle, Duration::from_millis(500));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Every expectation below is a literal byte sequence from RFC 2217,
    // never a call to the encoder under test. A test that round-trips an
    // encoder through its own decoder passes with both halves wrong in the
    // same direction, which is the bug that survives to meet a real access
    // server.

    const IAC: u8 = cmd::IAC;
    const SB: u8 = cmd::SB;
    const SE: u8 = cmd::SE;

    #[test]
    fn set_baudrate_encodes_big_endian_with_iac_sb_se_framing() {
        let wire = set_baudrate_cmd(115_200);
        // IAC SB 44 1 <4 bytes BE> IAC SE
        assert_eq!(
            wire,
            vec![IAC, SB, COM_PORT_OPTION, SET_BAUDRATE, 0x00, 0x01, 0xC2, 0x00, IAC, SE]
        );
    }

    #[test]
    fn set_datasize_parity_stopsize_encode_single_byte_values() {
        assert_eq!(
            set_datasize_cmd(DataBits::Eight),
            vec![IAC, SB, COM_PORT_OPTION, SET_DATASIZE, 8, IAC, SE]
        );
        assert_eq!(
            set_parity_cmd(Parity::Odd),
            vec![IAC, SB, COM_PORT_OPTION, SET_PARITY, 2, IAC, SE]
        );
        assert_eq!(
            set_stopsize_cmd(StopBits::One),
            vec![IAC, SB, COM_PORT_OPTION, SET_STOPSIZE, 1, IAC, SE]
        );
    }

    #[test]
    fn iac_byte_in_a_baud_value_is_stuffed() {
        // A baud value whose big-endian encoding happens to contain 0xFF
        // must come out IAC-doubled in the wire form -- 0x01FF0000 is
        // chosen purely because its second byte is 0xFF.
        let wire = set_baudrate_cmd(0x01FF_0000);
        assert_eq!(
            wire,
            vec![
                IAC, SB, COM_PORT_OPTION, SET_BAUDRATE, 0x01, 0xFF, IAC, // stuffed
                0x00, 0x00, IAC, SE
            ]
        );
    }

    #[test]
    fn the_decoder_reports_a_com_port_option_negotiation() {
        let mut d = Decoder::new();
        assert_eq!(
            d.feed(&[IAC, cmd::DO, COM_PORT_OPTION]),
            vec![Event::Negotiation {
                command: cmd::DO,
                option: COM_PORT_OPTION
            }]
        );
    }

    #[test]
    fn a_notify_baudrate_subnegotiation_decodes_to_the_value_the_peer_set() {
        let mut d = Decoder::new();
        let wire = [
            IAC,
            SB,
            COM_PORT_OPTION,
            SET_BAUDRATE + NOTIFY_OFFSET,
            0x00,
            0x01,
            0xC2,
            0x00,
            IAC,
            SE,
        ];
        let events = d.feed(&wire);
        assert_eq!(events.len(), 1);
        match &events[0] {
            Event::Subnegotiation { option, body } => {
                assert_eq!(*option, COM_PORT_OPTION);
                let mut settings = NegotiatedSettings::default();
                apply_notify(&mut settings, body);
                assert_eq!(settings.baud, Some(115_200));
            }
            other => panic!("expected a Subnegotiation event, got {other:?}"),
        }
    }

    #[test]
    fn a_notify_split_across_two_reads_still_arrives_whole() {
        // The exact failure mode a TCP read boundary can produce: IAC SB
        // arrives in one read, the rest (including IAC SE) in the next.
        let mut d = Decoder::new();
        let first = d.feed(&[IAC, SB, COM_PORT_OPTION, SET_DATASIZE + NOTIFY_OFFSET]);
        assert!(first.is_empty(), "no event should complete mid-subnegotiation");
        assert_eq!(
            d.feed(&[8, IAC, SE]),
            // The body is the subnegotiation payload with the OPTION byte
            // removed but the COMMAND byte kept -- apply_notify() is what
            // splits the command (102) from the value (8).
            vec![Event::Subnegotiation {
                option: COM_PORT_OPTION,
                body: vec![SET_DATASIZE + NOTIFY_OFFSET, 8],
            }]
        );
    }

    #[test]
    fn a_truncated_notify_is_ignored_rather_than_misread() {
        // A NOTIFY-BAUDRATE needs four value bytes. Three is a peer bug or
        // a corrupt stream, and reading it as some other number would be
        // worse than reporting nothing -- the caller's `None` means "the
        // peer did not tell us", which is the truth here.
        let mut settings = NegotiatedSettings::default();
        apply_notify(&mut settings, &[SET_BAUDRATE + NOTIFY_OFFSET, 0x00, 0x01, 0xC2]);
        assert_eq!(settings.baud, None);
        // And a command this client never sends is ignored rather than
        // matched against the wrong field.
        apply_notify(&mut settings, &[6 + NOTIFY_OFFSET, 0x01]);
        assert_eq!(settings, NegotiatedSettings::default());
    }

    /// The interpreted view of what the peer answered. `parity=3` is not
    /// "3 parity"; it is EVEN, and a caller reading the raw byte as a
    /// count is the mistake these accessors exist to prevent.
    #[test]
    fn notified_wire_values_read_back_as_the_settings_they_encode() {
        let mut settings = NegotiatedSettings::default();
        apply_notify(&mut settings, &[SET_DATASIZE + NOTIFY_OFFSET, 7]);
        apply_notify(&mut settings, &[SET_PARITY + NOTIFY_OFFSET, 3]);
        apply_notify(&mut settings, &[SET_STOPSIZE + NOTIFY_OFFSET, 2]);
        assert_eq!(settings.data_bits(), Some(DataBits::Seven));
        assert_eq!(settings.parity(), Some(Parity::Even));
        assert_eq!(settings.stop_bits(), Some(StopBits::Two));

        // A code outside the table stays visible as a raw byte and reads
        // back as "unknown" rather than as some nearby legal value.
        apply_notify(&mut settings, &[SET_PARITY + NOTIFY_OFFSET, 9]);
        assert_eq!(settings.parity, Some(9));
        assert_eq!(settings.parity(), None);
    }

    /// A subnegotiation split across the negotiation/reader handoff must
    /// not reach the sink as data.
    ///
    /// This is the one test here that opens a socket, and it has to: the
    /// bug it pins lives in the *seam* between `connect`'s decoder and the
    /// reader thread's, and no amount of feeding a standalone `Decoder`
    /// can reach a seam that only exists because there were two of them.
    ///
    /// The split is constructed, not hoped for. The scripted peer sends
    /// the fourth NOTIFY-* — the one that satisfies the loop's exit
    /// condition at the bottom of `connect` — immediately followed, **in
    /// the same write**, by the first four bytes of a fifth
    /// subnegotiation:
    ///
    /// ```text
    ///   ... IAC SB 44 104 1 IAC SE | IAC SB 44 106
    ///                              ^ loop breaks here, decoder mid-frame
    /// ```
    ///
    /// `connect` reads all of that in one `read()`, so the trailing `IAC
    /// SB 44 106` leaves its decoder in `State::Subneg` with `[44, 106]`
    /// accumulated. With a fresh `Decoder` in the reader thread, the
    /// second half (`0 IAC SE`) is parsed from `State::Data`: the `0`
    /// becomes an `Event::Data` byte and lands in the sink as garbage.
    /// Inheriting the decoder completes the subnegotiation instead, and
    /// NOTIFY-LINESTATE (106) is a command this crate ignores — correctly
    /// nothing reaches the sink.
    ///
    /// 106 is chosen deliberately: it is a real RFC 2217 code this crate
    /// parses-and-ignores, so a peer sending it is plausible rather than
    /// contrived, and it cannot be confused with the four SET-* replies.
    #[test]
    fn a_subnegotiation_split_across_the_reader_handoff_is_not_delivered_as_data() {
        use std::net::TcpListener;
        use std::sync::mpsc;

        /// Records every byte the session delivers, so the assertion can
        /// be "nothing arrived" rather than "no error was returned".
        #[derive(Debug)]
        struct Recorder(Mutex<Vec<u8>>);
        impl ByteSink for Recorder {
            fn on_bytes(&self, b: &[u8]) {
                self.0.lock().expect("recorder mutex").extend_from_slice(b);
            }
            fn on_closed(&self, _: &str) {}
        }

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        let (ready_tx, ready_rx) = mpsc::channel::<()>();

        let peer = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().expect("accept");
            sock.set_nodelay(true).expect("nodelay");

            // Read the client's IAC WILL 44 before answering, so the
            // exchange is ordered rather than racing.
            let mut scratch = [0u8; 64];
            let _ = sock.read(&mut scratch).expect("read WILL");

            // Accept the option; the client then sends its four SET-*.
            sock.write_all(&coqui_telnet::negotiation(cmd::DO, COM_PORT_OPTION))
                .expect("write DO");
            sock.flush().expect("flush DO");
            let _ = sock.read(&mut scratch).expect("read SET-*");

            // The first three NOTIFY-* replies. These leave the loop
            // running: its exit condition needs all four.
            let mut out = Vec::new();
            out.extend(encode_subneg(SET_BAUDRATE + NOTIFY_OFFSET, &9600u32.to_be_bytes()));
            out.extend(encode_subneg(SET_DATASIZE + NOTIFY_OFFSET, &[8]));
            out.extend(encode_subneg(SET_PARITY + NOTIFY_OFFSET, &[1]));

            // The fourth NOTIFY-* and the head of a fifth subnegotiation,
            // written together so they land in one read. This is the
            // handoff boundary the test exists to cross.
            out.extend(encode_subneg(SET_STOPSIZE + NOTIFY_OFFSET, &[1]));
            out.extend_from_slice(&[cmd::IAC, cmd::SB, COM_PORT_OPTION, 106]);
            sock.write_all(&out).expect("write NOTIFYs + partial");
            sock.flush().expect("flush NOTIFYs");

            // Let `connect` return and the reader thread take over before
            // the tail arrives, so the split is across the handoff and not
            // merely across two reads inside one decoder.
            ready_rx.recv_timeout(Duration::from_secs(5)).expect("client ready");
            sock.write_all(&[0, cmd::IAC, cmd::SE]).expect("write tail");
            sock.flush().expect("flush tail");

            // Hold the socket open briefly so the reader thread processes
            // the tail rather than seeing EOF first.
            std::thread::sleep(Duration::from_millis(300));
        });

        let sink = Arc::new(Recorder(Mutex::new(Vec::new())));
        let requested = RequestedSettings {
            baud: 9600,
            data_bits: DataBits::Eight,
            parity: Parity::None,
            stop_bits: StopBits::One,
        };
        let (session, outcome) = connect(
            "127.0.0.1",
            addr.port(),
            &requested,
            Duration::from_secs(5),
            sink.clone(),
        )
        .expect("negotiation should succeed");

        assert!(outcome.option_accepted, "the peer sent IAC DO 44");

        // Only now does the peer send the tail, guaranteeing it is the
        // reader thread and not `connect` that parses it.
        ready_tx.send(()).expect("signal peer");
        std::thread::sleep(Duration::from_millis(300));

        let got = sink.0.lock().expect("recorder mutex").clone();
        session.close();
        peer.join().expect("peer thread");

        assert!(
            got.is_empty(),
            "the tail of a subnegotiation split across the handoff reached \
             the sink as data: {got:02x?} -- the reader thread built a fresh \
             Decoder and lost the negotiation decoder's mid-frame state",
        );
    }

    /// SET-CONTROL is not implemented, so the flow-control setting cannot
    /// be sent — and the type system says so rather than a comment. This
    /// pins that the conversion drops it silently *by design*, which is
    /// the one place a reader could reasonably expect otherwise.
    #[test]
    fn converting_port_settings_drops_the_flow_control_this_module_cannot_send() {
        let wanted = PortSettings {
            baud: 57_600,
            data_bits: DataBits::Seven,
            parity: Parity::Even,
            stop_bits: StopBits::Two,
            flow_control: coqui_serial::FlowControl::Hardware,
        };
        let requested: RequestedSettings = wanted.into();
        assert_eq!(
            requested,
            RequestedSettings {
                baud: 57_600,
                data_bits: DataBits::Seven,
                parity: Parity::Even,
                stop_bits: StopBits::Two,
            }
        );
    }
}
