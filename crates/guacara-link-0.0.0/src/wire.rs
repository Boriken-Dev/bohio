//! What a link runs over: messages under a length prefix, on TCP, at a door of this computer or in memory.

use core::net::SocketAddr;
use core::time::Duration;
use std::io;
use std::net::{TcpStream, ToSocketAddrs};

use cabuya::mux::{Heartbeat, Limits};
use coqui_transport::frame::LengthPrefix;
use coqui_transport::tcp::Connector;
use coqui_transport::{Channel, StreamChannelBuilder};

use crate::{Error, MAX_ANSWER, MAX_STREAMS};

/// One end of a connection, not proven yet.
pub type Wire = Box<dyn Channel>;

/// The longest message of a proof or a pairing, and the longest record of the link after a proof.
pub(crate) const PROOF_MESSAGE: usize = 1 << 16;
/// How long a proof or a pairing may take where it was asked for, and a request to come in once its stream is open.
pub(crate) const PROOF_WITHIN: Duration = Duration::from_secs(15);
/// How long whoever connects may take to prove a key.
pub(crate) const PROVEN_WITHIN: Duration = Duration::from_secs(5);
/// How long whoever connects may take to pair, once the PIN is typed over there.
pub(crate) const PAIRED_WITHIN: Duration = Duration::from_secs(10);
/// How long a connection may take to open.
const CONNECT_WITHIN: Duration = Duration::from_secs(10);
/// The longest record: the longest message and what sealing it adds.
const RECORD: usize = MAX_ANSWER + (64 << 10);
/// The most of a message in one record: with its header and what sealing adds it stays under [`PROOF_MESSAGE`].
const PART: usize = 32 << 10;

pub(crate) fn unreachable(why: impl Into<String>) -> Error {
    Error::Unreachable { why: why.into() }
}

fn unusable(_: impl core::fmt::Debug) -> Error {
    unreachable("the connection could not be used")
}

pub(crate) fn over(stream: TcpStream) -> Result<Wire, Error> {
    let _ = stream.set_nodelay(true);
    let channel = StreamChannelBuilder::new()
        .codec(LengthPrefix::u32_le())
        .max_message(RECORD)
        .stream(stream)
        .build()
        .map_err(unusable)?;
    Ok(Box::new(channel))
}

/// The same over a connection at a [`door`](crate::door).
pub(crate) fn within(stream: crate::door::Stream) -> Result<Wire, Error> {
    let channel = StreamChannelBuilder::new()
        .codec(LengthPrefix::u32_le())
        .max_message(RECORD)
        .stream(stream)
        .build()
        .map_err(unusable)?;
    Ok(Box::new(channel))
}

pub(crate) fn connect(address: &str) -> Result<Wire, Error> {
    let addresses: Vec<SocketAddr> = address
        .to_socket_addrs()
        .map_err(|error| {
            let why = if error.kind() == io::ErrorKind::InvalidInput {
                "not a HOST:PORT"
            } else {
                "its name was not found"
            };
            unreachable(format!("{address}: {why}"))
        })?
        .collect();
    let stream = Connector::new(addresses)
        .connect(CONNECT_WITHIN)
        .map_err(|error| unreachable(format!("{address}: {error}")))?;
    over(stream)
}

/// Both ends of a connection in memory, for a test of what runs over one.
///
/// # Errors
///
/// [`Error::Unreachable`] when the ends cannot be made.
pub fn pipe() -> Result<(Wire, Wire), Error> {
    let end = |stream| -> Result<Wire, Error> {
        let channel = StreamChannelBuilder::new()
            .codec(LengthPrefix::u32_le())
            .max_message(RECORD)
            .stream(stream)
            .build()
            .map_err(unusable)?;
        Ok(Box::new(channel))
    };
    let (here, there) = coqui_transport::memory::pipe(1 << 20);
    Ok((end(here)?, end(there)?))
}

/// What both ends hold a link to.
pub(crate) fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_streams = MAX_STREAMS;
    limits.max_per_protocol = MAX_STREAMS;
    limits.max_ended = MAX_STREAMS;
    limits.max_message = MAX_ANSWER;
    limits.max_frame = PART;
    limits.max_metadata = 0;
    // A request past the most streams waits for one to end.
    limits.open_wait = Duration::from_secs(5);
    limits.heartbeat = Some(Heartbeat::new(Duration::from_secs(20), 3));
    limits
}
