//! The bounds of a link, the same for a host and a client.

use std::io;
use std::time::Duration;

use cabuya::auth::MAX_PROOF_MESSAGE;
use cabuya::mux::{Heartbeat, Limits};
use coqui_transport::frame::LengthPrefix;
use coqui_transport::{Split, StreamChannel, StreamChannelBuilder};

/// What a link holds and how long it waits, with a documented default for each.
///
/// What one stream can buffer is bounded by `window` (what the peer may send ahead of what is read) plus
/// `queue_bytes` in each direction of its relay; what one link can buffer besides is `read_ahead`
/// messages of `max_frame` bytes read from the socket and `queued_bytes` waiting to be written. Nothing
/// grows with the size of a file or an output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Settings {
    /// The most streams open at once, in both directions together. At least 1. Default 64.
    pub max_streams: usize,
    /// How long a peer has to prove itself. Default 10 seconds.
    pub proof_timeout: Duration,
    /// Bytes a peer may send on one stream ahead of what has been read from it: the stream's credit
    /// window. Default 1 MiB.
    pub window: u32,
    /// The most a stream's receive window may grow to: what [`Settings::bulk_window`] and `auto_window` can reach,
    /// and the memory one stream whose reader falls behind can cost. At least `window` and `bulk_window`. Default
    /// 1 MiB (`window`: nothing grows unless this is raised).
    pub max_window: u32,
    /// Grows a stream's receive window by itself while data arrives (a `ping` per round trip), up to `max_window`:
    /// the window follows the path's bandwidth-delay product instead of a setting. Never shrinks. Default off.
    pub auto_window: bool,
    /// The receive window a side grants a bulk stream it receives (a client's `bohio-read/1`, a host's
    /// `bohio-write/1`). One stream moves at most its window per round trip, so on a long path a larger value is what
    /// speeds a transfer up, at that much memory per bulk stream that falls behind. At most `max_window`. Default 1 MiB
    /// (`window`).
    pub bulk_window: u32,
    /// The most bytes of one message in one frame, so a long message cannot hold other streams up. Default
    /// 64 KiB; at least a `chunk_size` plus its tag.
    pub max_frame: usize,
    /// The most metadata one open may carry; an open with more is refused. Default 4096.
    pub max_metadata: usize,
    /// Streams the peer may have opened that nothing has accepted yet. Default 8.
    pub max_pending_opens: usize,
    /// Streams the peer may open in a minute, which caps a sync that opens one stream per small file. Default 600.
    pub max_opens_per_minute: u32,
    /// The TCP socket's send buffer in bytes, set before connecting and on accept; `None` leaves the system's automatic
    /// sizing, which is the right choice unless a path's bandwidth-delay product exceeds what it reaches. Default `None`.
    pub tcp_send_buffer: Option<usize>,
    /// The TCP socket's receive buffer in bytes: see `tcp_send_buffer`. Default `None`.
    pub tcp_receive_buffer: Option<usize>,
    /// The largest message on a stream. Default 1 MiB.
    pub max_message: usize,
    /// Bytes a stream's relay holds in each direction; a message larger than this passes alone. Default
    /// 256 KiB.
    pub queue_bytes: usize,
    /// Messages the socket's reader holds ahead of the link once the peer is proven (one before). Default 8.
    pub read_ahead: usize,
    /// Bytes the socket's writer may have queued. Default 1 MiB.
    pub queued_bytes: usize,
    /// How long a frame the socket takes nothing of ends the link, and how long a closed stream's
    /// queue is given to drain. Default 10 seconds.
    pub send_limit: Duration,
    /// How long a send waits for credit before it reports no progress, and is tried again. Default
    /// 250 ms.
    pub send_wait: Duration,
    /// How long an open waits for one of this side's streams to end when it holds as many as `max_streams` allows, before
    /// it is refused as `NoProgress`: a caller that opens short streams in a row can be ahead of its own closes. Zero
    /// refuses at once. Default 250 ms.
    pub open_wait: Duration,
    /// How often a stream's threads look at whether it was closed. Default 50 ms.
    pub poll_interval: Duration,
    /// How often the link asks the peer whether it is there, which also keeps a quiet link from being closed by a
    /// proxy's or a NAT's idle timeout. Zero: never. Default 25 seconds.
    pub heartbeat: Duration,
    /// Heartbeat intervals with nothing heard from the peer after which the link is lost. At least 1. Default 3.
    pub heartbeat_misses: u32,
    /// How long a listener waits for a connection before it looks at whether it was stopped: a stop is noticed within
    /// this. Not zero. Default 200 ms.
    pub accept_wait: Duration,
    /// How long a listener sleeps between two looks where the system does not wake it: for a connection over TCP, and for the end
    /// of a serial line's last link. The delay a connection can add, and what an idle one costs in wakeups. Not zero. Default 20 ms.
    pub accept_poll: Duration,
    /// How long a serial host waits after a link before it opens the port again, which discards what the last link's peer still
    /// sent; and the least time between two tries at a port that does not open. What a peer sends meanwhile is lost. Default 250 ms.
    pub serial_reopen: Duration,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            max_streams: 64,
            proof_timeout: Duration::from_secs(10),
            window: 1024 * 1024,
            max_window: 1024 * 1024,
            auto_window: false,
            bulk_window: 1024 * 1024,
            max_frame: 64 * 1024,
            max_metadata: 4096,
            max_pending_opens: 8,
            max_opens_per_minute: 600,
            tcp_send_buffer: None,
            tcp_receive_buffer: None,
            max_message: 1024 * 1024,
            queue_bytes: 256 * 1024,
            read_ahead: 8,
            queued_bytes: 1024 * 1024,
            send_limit: Duration::from_secs(10),
            send_wait: Duration::from_millis(250),
            open_wait: Duration::from_millis(250),
            poll_interval: Duration::from_millis(50),
            heartbeat: Duration::from_secs(25),
            heartbeat_misses: 3,
            accept_wait: Duration::from_millis(200),
            accept_poll: Duration::from_millis(20),
            serial_reopen: Duration::from_millis(250),
        }
    }
}

impl Settings {
    /// The mux limits these settings make.
    pub fn limits(&self) -> Limits {
        let max_streams = self.max_streams;
        let mut limits = Limits::default();
        limits.max_streams = max_streams.max(1);
        limits.max_per_protocol = max_streams.max(1);
        limits.window = self.window.max(1);
        limits.max_window = self.max_window.max(limits.window);
        limits.auto_window = self.auto_window;
        limits.max_frame = self.max_frame.max(1);
        limits.max_metadata = self.max_metadata;
        limits.max_pending_opens = self.max_pending_opens.max(1);
        limits.max_opens_per_minute = self.max_opens_per_minute.max(1);
        limits.max_message = self.max_message.max(1);
        limits.send_wait = self.send_wait;
        limits.open_wait = self.open_wait;
        limits.heartbeat = (!self.heartbeat.is_zero())
            .then(|| Heartbeat::new(self.heartbeat, self.heartbeat_misses.max(1)));
        limits
    }

    /// The largest message the socket carries once the peer is proven, for a proof by `method`.
    pub fn record_length(&self, method: cabuya::auth::Method) -> usize {
        method.record_length(self.max_frame.max(1).saturating_add(5))
    }
}

/// A length-prefixed channel over `stream`, a pipe, a socket or a child's standard streams, that holds an unproven peer to one
/// message of at most the proof's size, until [`Settings::read_ahead`] is raised after the proof. For an address see
/// [`open`](crate::dial::open).
///
/// The proof raises the channel's message bound to the proof's record length, which is
/// [`Settings::record_length`]: `max_frame + 5` bytes of a link frame plus the seal. A carrier whose
/// own message bound is lower than that cannot carry the link.
///
/// # Errors
///
/// The error of starting the channel's threads.
pub fn stream<S: Split>(stream: S, settings: &Settings) -> io::Result<StreamChannel> {
    StreamChannelBuilder::new()
        .codec(LengthPrefix::u32_be())
        .stream(stream)
        .max_message(MAX_PROOF_MESSAGE)
        .pending(1)
        .queued_bytes(settings.queued_bytes.max(1))
        .send_limit(settings.send_limit)
        .build()
        .map_err(|error| io::Error::other(error.to_string()))
}
