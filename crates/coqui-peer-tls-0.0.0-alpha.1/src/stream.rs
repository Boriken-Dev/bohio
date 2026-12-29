use alloc::sync::Arc;
use core::fmt;
use core::net::SocketAddr;
use core::time::Duration;
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};

use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{ClientConfig, ClientConnection, ServerConfig, ServerConnection, StreamOwned};

use crate::error::{PeerError, Refusal};
use crate::identity::PeerIdentity;
use crate::linger::{Linger, alerted, linger};
use crate::source::scoped;
use coqui_peer::{PeerId, ReadTimeout, WriteTimeout};

/// The server name [`dial`] and [`TlsHandshake::client`](crate::TlsHandshake::client) send,
/// and the subjectAltName of generated identities. Pinned trust is by fingerprint, so the name
/// carries no meaning there; [`Roots`](crate::Roots) check the name, so dial a server they
/// verify with [`dial_named`].
pub const SERVER_NAME: &str = "coqui-peer.invalid";

/// [`SERVER_NAME`] as the name rustls takes, for a host that dials with a connector of its own
/// (rustls, tokio-rustls, quinn) and trusts by pins.
pub fn default_server_name() -> ServerName<'static> {
    ServerName::try_from(SERVER_NAME).expect("SERVER_NAME is a valid DNS name")
}

pub(crate) fn identity_of(
    certificates: Option<&[CertificateDer<'static>]>,
) -> Result<PeerIdentity, PeerError> {
    let certificate = certificates
        .and_then(<[_]>::first)
        .ok_or(PeerError::Certificate)?;
    Ok(PeerIdentity {
        fingerprint: PeerId::of(certificate.as_ref()),
        certificate: certificate.as_ref().to_vec(),
    })
}

/// Dials a peer over `io`, completing the handshake before returning.
///
/// Returns the encrypted stream and the verified peer. `io` is any blocking byte stream. The
/// server name sent is [`SERVER_NAME`]; [`dial_named`] sends another.
///
/// # Errors
///
/// [`PeerError::Io`] when the handshake fails, including a refused peer certificate;
/// [`PeerError::refusal`] says why this side refused one.
pub fn dial<S: Read + Write>(
    config: Arc<ClientConfig>,
    io: S,
) -> Result<(StreamOwned<ClientConnection, S>, PeerIdentity), PeerError> {
    dial_named(config, default_server_name(), io)
}

/// [`dial`] sending `name` as the server name: the host the client dialled, for a server
/// verified by [`Roots`](crate::Roots), which check that its certificate is for that name
/// (a DNS name, or an IP address the certificate names). Pinned trust ignores the name.
///
/// The returned peer's fingerprint is the server's leaf certificate's, however it was
/// verified.
///
/// # Errors
///
/// [`PeerError::Io`] when the handshake fails, including a refused server certificate;
/// [`PeerError::refusal`] says why this side refused one.
pub fn dial_named<S: Read + Write>(
    config: Arc<ClientConfig>,
    name: ServerName<'static>,
    mut io: S,
) -> Result<(StreamOwned<ClientConnection, S>, PeerIdentity), PeerError> {
    let mut connection = ClientConnection::new(config, name).map_err(|_| PeerError::Tls)?;
    while connection.is_handshaking() {
        connection.complete_io(&mut io).map_err(PeerError::Io)?;
    }
    let peer = identity_of(connection.peer_certificates())?;
    Ok((StreamOwned::new(connection, io), peer))
}

/// A stream that can name the remote address it is connected to.
///
/// [`accept`] uses it to record where a refused peer came from, and to end its own half of the
/// connection when it refuses one ([`half_close`](PeerAddr::half_close)). A stream without an
/// address, or one that is not TCP, is accepted wrapped in an [`Addressed`].
pub trait PeerAddr {
    /// The remote address, when known.
    fn peer_addr(&self) -> Option<SocketAddr>;

    /// The local address the connection arrived at, when known: a policy's access control
    /// list reads it for rules that name a destination or a port. `None` unless implemented.
    fn local_addr(&self) -> Option<SocketAddr> {
        None
    }

    /// Ends the sending half of the stream, so that the other side reads an end after what was
    /// sent, and has each read that follows wait at most `wait`.
    ///
    /// The blocking functions call it to [linger](Linger) on a connection they refused: before
    /// each read, with what is left of the time, so a later call must not fail because the half
    /// is already ended. Unless implemented it is `Unsupported`, for a stream that cannot do
    /// both: such a stream is dropped at once, never read without a bound. The asynchronous
    /// functions shut the stream down themselves and do not call it.
    ///
    /// # Errors
    ///
    /// When the stream cannot bound its reads; it is then not read.
    fn half_close(&self, wait: Duration) -> io::Result<()> {
        let _ = wait;
        Err(io::ErrorKind::Unsupported.into())
    }
}

impl PeerAddr for TcpStream {
    fn peer_addr(&self) -> Option<SocketAddr> {
        TcpStream::peer_addr(self).ok()
    }

    fn local_addr(&self) -> Option<SocketAddr> {
        TcpStream::local_addr(self).ok()
    }

    fn half_close(&self, wait: Duration) -> io::Result<()> {
        // Some systems fail to end an ended half; only the bound matters to a later call.
        let _ = self.shutdown(Shutdown::Write);
        self.set_read_timeout(Some(wait))
    }
}

/// A stream with the addresses of its connection given, for a stream that cannot name them
/// itself (a pipe, a tunnel, a test double): [`accept`] and the pairing functions read them
/// through [`PeerAddr`], so they accept it as they accept a TCP stream.
///
/// It reads, writes and times out as the stream does ([`Read`], [`Write`],
/// `ReadTimeout`, `WriteTimeout`, and with the `tokio` feature `AsyncRead` and `AsyncWrite`). It
/// half-closes as the stream does only when told to
/// ([`with_half_close`](Self::with_half_close)). The stream a function returns holds the wrapper:
/// [`into_inner`](Self::into_inner) takes the stream back.
#[derive(Debug)]
pub struct Addressed<S> {
    io: S,
    source: SocketAddr,
    local: Option<SocketAddr>,
    half_close: Option<fn(&S, Duration) -> io::Result<()>>,
}

impl<S> Addressed<S> {
    /// `io` as a connection from `source`, with no local address.
    pub fn new(io: S, source: SocketAddr) -> Self {
        Self {
            io,
            source,
            local: None,
            half_close: None,
        }
    }

    /// The local address the connection arrived at, which a policy's access control list reads
    /// for rules that name a destination or a port.
    pub fn local(mut self, local: SocketAddr) -> Self {
        self.local = Some(local);
        self
    }

    /// The wrapped stream.
    pub fn get_ref(&self) -> &S {
        &self.io
    }

    /// The wrapped stream, mutably.
    pub fn get_mut(&mut self) -> &mut S {
        &mut self.io
    }

    /// The wrapped stream.
    pub fn into_inner(self) -> S {
        self.io
    }
}

impl<S> PeerAddr for Addressed<S> {
    fn peer_addr(&self) -> Option<SocketAddr> {
        Some(self.source)
    }

    fn local_addr(&self) -> Option<SocketAddr> {
        self.local
    }

    fn half_close(&self, wait: Duration) -> io::Result<()> {
        match self.half_close {
            Some(half_close) => half_close(&self.io, wait),
            None => Err(io::ErrorKind::Unsupported.into()),
        }
    }
}

impl<S: PeerAddr> Addressed<S> {
    /// This stream half-closing as the wrapped one does ([`PeerAddr::half_close`]), for a
    /// stream that can, such as a TCP stream behind a proxy that names the source: a blocking
    /// function that refuses it can then [linger](Linger) on it.
    #[must_use]
    pub fn with_half_close(mut self) -> Self {
        self.half_close = Some(S::half_close);
        self
    }
}

impl<S: Read> Read for Addressed<S> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.io.read(buffer)
    }
}

impl<S: Write> Write for Addressed<S> {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.io.write(buffer)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.io.flush()
    }
}

impl<S: ReadTimeout> ReadTimeout for Addressed<S> {
    fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.io.set_read_timeout(timeout)
    }
}

impl<S: WriteTimeout> WriteTimeout for Addressed<S> {
    fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.io.set_write_timeout(timeout)
    }
}

/// The error of a handshake that failed: the refusal the address check recorded, as a
/// verifier's refusal is carried, or the transport's error.
pub(crate) fn handshake_error(error: io::Error, refused: Option<Refusal>) -> PeerError {
    match refused {
        Some(refusal) => PeerError::Io(io::Error::new(
            io::ErrorKind::PermissionDenied,
            refusal.into_rustls(),
        )),
        None => PeerError::Io(error),
    }
}

/// Accepts a peer over `io`, completing the handshake before returning.
///
/// A client whose certificate the configured [`Trust`](crate::Trust) refuses fails the
/// handshake; when the trust is a store-backed pin set and the client proved it holds the
/// certificate's key, it is recorded as waiting under the address of `io`.
///
/// It returns a verified client, so it needs one: with a server built with
/// [`ClientAuth::None`](crate::ClientAuth::None) it fails
/// with [`PeerError::Certificate`] after the handshake. Accept those with
/// [`TlsHandshake::finish_unauthenticated`](crate::TlsHandshake::finish_unauthenticated), or
/// with rustls's or tokio-rustls's own acceptor, which need nothing from this crate.
///
/// # A refused client
///
/// In TLS 1.3 a client has finished its handshake, and may have written, before the server
/// judges its certificate. So that it still reads the alert, a connection this side ends with
/// one is read on before it is dropped, as [`Refused::linger`] does under [`Linger::default`],
/// and this call returns only then. A client that behaves closes at once, so that is one round
/// trip; one that does not holds the call for up to a second. A server for many strangers runs
/// it on a thread for each connection, or takes the stream back with [`accept_or_return`] and
/// lingers elsewhere. A stream that cannot [half-close](PeerAddr::half_close) is dropped at once.
///
/// # Errors
///
/// [`PeerError::Io`] when the handshake fails; [`PeerError::refusal`] says why this side
/// refused the peer certificate, when it did.
pub fn accept<S: Read + Write + PeerAddr>(
    config: Arc<ServerConfig>,
    io: S,
) -> Result<(StreamOwned<ServerConnection, S>, PeerIdentity), PeerError> {
    accept_or_return(config, io).map_err(|refused| refused.linger(Linger::default()))
}

/// A connection [`accept_or_return`] did not accept: why, and the stream, which is then the
/// caller's.
#[non_exhaustive]
pub struct Refused<S> {
    /// Why, as [`accept`] reports it.
    pub error: PeerError,
    /// The stream given to be accepted, not closed: what the other side sent and the handshake
    /// did not take is still to be read from it. `None` when there is none to give.
    ///
    /// Dropping it with bytes unread can reset the connection before the other side has read
    /// why; [`linger`](Refused::linger) does not.
    pub stream: Option<S>,
}

impl<S> fmt::Debug for Refused<S> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Refused")
            .field("error", &self.error)
            .field("stream", &self.stream.is_some())
            .finish()
    }
}

impl<S: Read + PeerAddr> Refused<S> {
    /// Lets the other side read why it was refused, then drops the stream: ends the sending
    /// half ([`PeerAddr::half_close`]) and reads, and throws away, what arrives until the other
    /// side closes or `limits` are reached. It blocks meanwhile, and leaves the stream's read
    /// timeout changed. An error while lingering ends it and is not reported.
    ///
    /// The stream is only dropped, unread, when this side sent no alert (the transport failed,
    /// or the other side sent one), when `limits` are none, or when it cannot half-close.
    pub fn linger(self, limits: Linger) -> PeerError {
        if let Some(stream) = self.stream
            && alerted(&self.error)
        {
            linger(stream, limits);
        }
        self.error
    }
}

/// [`accept`] that gives the stream back when it does not accept, and does not linger: the
/// caller does, with [`Refused::linger`], on this thread or another, or uses the stream itself.
///
/// # Errors
///
/// [`Refused`], with the error [`accept`] would report.
pub fn accept_or_return<S: Read + Write + PeerAddr>(
    config: Arc<ServerConfig>,
    io: S,
) -> Result<(StreamOwned<ServerConnection, S>, PeerIdentity), Refused<S>> {
    let (source, local) = (io.peer_addr(), io.local_addr());
    accept_or_return_as(config, io, source, local)
}

pub(crate) fn accept_or_return_as<S: Read + Write>(
    config: Arc<ServerConfig>,
    mut io: S,
    source: Option<SocketAddr>,
    local: Option<SocketAddr>,
) -> Result<(StreamOwned<ServerConnection, S>, PeerIdentity), Refused<S>> {
    let refused = |error, io| Refused {
        error,
        stream: Some(io),
    };
    let Ok(mut connection) = ServerConnection::new(config) else {
        return Err(refused(PeerError::Tls, io));
    };
    let (handshake, at_hello) = scoped(source, local, || {
        while connection.is_handshaking() {
            connection.complete_io(&mut io)?;
        }
        Ok::<(), io::Error>(())
    });
    if let Err(error) = handshake {
        return Err(refused(handshake_error(error, at_hello), io));
    }
    match identity_of(connection.peer_certificates()) {
        Ok(peer) => Ok((StreamOwned::new(connection, io), peer)),
        Err(error) => Err(refused(error, io)),
    }
}
