//! The transport itself: the upgrade, the handshake, the reader thread
//! and the optional keepalive timer.

use crate::ByteSink;
use std::io;
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tungstenite::error::Error as WsError;
use tungstenite::handshake::client::generate_key;
use tungstenite::protocol::{Message, WebSocket};
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Connector, client_tls_with_config};

use super::dialect::{Dialect, Handshake};
use super::encode::request_target;
use super::tls::{TrustMode, client_config};

/// How long to wait for the TCP connection itself. Without a bound, a
/// dead host stalls the calling thread for the OS default, which can be
/// over a minute.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// How long a reader-loop poll waits before going back to check `stop`.
/// This is what lets [`WsSession::close`] reclaim the reader thread in
/// bounded time, rather than depending on the transport unblocking a
/// read -- which cannot be relied on across platforms.
const POLL_TIMEOUT: Duration = Duration::from_millis(200);

/// How long [`Dialect::handshake`] may take in total.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// The granularity at which the keepalive timer and the handshake reader
/// wake to recheck their stop flag. Short so `close()` reclaims a thread
/// promptly instead of waiting out a full keepalive interval.
const TICK: Duration = Duration::from_millis(200);

/// Everything [`connect`] needs that is not the host and port.
#[derive(Debug, Clone)]
pub struct WsParams {
    /// Request path, already percent-DECODED. Re-escaped on the way out.
    pub path: String,
    /// Sent verbatim as the `Authorization` header on the upgrade. For
    /// Proxmox this is `PVEAPIToken=user@realm!name=secret`; without it
    /// the upgrade is refused with `401 No ticket`. Empty omits the
    /// header.
    pub authorization: String,
    /// Extra query parameters, already percent-DECODED, each encoded
    /// independently on the way out. Passing them as pairs rather than as
    /// one query string is what stops a value containing `?` or `&` from
    /// corrupting the query structure.
    pub query: Vec<(String, String)>,
    /// How to verify the server's certificate.
    pub trust: TrustMode,
    /// Names the calling crate in the [`TrustMode::Insecure`] warning, so
    /// the line a user sees says which component disabled verification.
    pub who: String,
}

impl Default for WsParams {
    fn default() -> Self {
        Self {
            path: "/".to_string(),
            authorization: String::new(),
            query: Vec::new(),
            trust: TrustMode::System,
            who: "batey-serial-ws".to_string(),
        }
    }
}

/// A live serial-over-WebSocket session.
pub struct WsSession {
    socket: Arc<Mutex<WebSocket<MaybeTlsStream<TcpStream>>>>,
    dialect: Arc<dyn Dialect>,
    stop: Arc<AtomicBool>,
    reader_thread: Mutex<Option<std::thread::JoinHandle<()>>>,
    keepalive_thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl std::fmt::Debug for WsSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WsSession")
            .field("stopped", &self.stop.load(Ordering::Relaxed))
            .finish_non_exhaustive()
    }
}

fn connect_timeout(host: &str, port: u16) -> io::Result<TcpStream> {
    let mut last = None;
    // Every resolved address, not just the first: a host with both an
    // unreachable AAAA and a working A record must still connect.
    for addr in (host, port).to_socket_addrs()? {
        match TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT) {
            Ok(stream) => return Ok(stream),
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap_or_else(|| io::Error::other(format!("{host}:{port} resolved to no addresses"))))
}

/// Sets the read timeout on the `TcpStream` underneath a
/// `MaybeTlsStream`, whichever variant it is. The socket itself is
/// unencrypted regardless of what travels over it, so `set_read_timeout`
/// means the same thing either way.
fn set_stream_read_timeout(
    stream: &MaybeTlsStream<TcpStream>,
    timeout: Duration,
) -> io::Result<()> {
    match stream {
        MaybeTlsStream::Plain(s) => s.set_read_timeout(Some(timeout)),
        MaybeTlsStream::Rustls(s) => s.sock.set_read_timeout(Some(timeout)),
        _ => Ok(()),
    }
}

/// A second handle on the same underlying socket, for waiting on
/// readability **without holding the session mutex**.
///
/// `try_clone` duplicates the file descriptor rather than the stream, so
/// this handle and the one inside the `WebSocket` refer to the same
/// kernel socket: a `peek` here observes exactly the bytes a `read`
/// there would consume. Only the *waiting* is done through it; every
/// byte is still read through the `WebSocket` under the lock, because
/// tungstenite owns the framing state and (under TLS) rustls owns the
/// record buffer.
fn clone_stream_handle(stream: &MaybeTlsStream<TcpStream>) -> io::Result<TcpStream> {
    match stream {
        MaybeTlsStream::Plain(s) => s.try_clone(),
        MaybeTlsStream::Rustls(s) => s.sock.try_clone(),
        _ => Err(io::Error::other("unsupported stream variant")),
    }
}

/// "Nothing to read right now", however the platform spells it. A socket
/// with a read timeout reports `WSAETIMEDOUT` on Windows and `EAGAIN` on
/// Unix for the same situation; treating either as an error would turn an
/// idle moment into a dropped connection.
fn would_block(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted
    )
}

/// [`Handshake`] over the raw socket, before the reader thread exists.
///
/// Borrows the socket exclusively, which is what makes the handshake
/// unable to race the reader: the reader is not started until this is
/// dropped.
struct SocketHandshake<'a> {
    socket: &'a mut WebSocket<MaybeTlsStream<TcpStream>>,
}

impl Handshake for SocketHandshake<'_> {
    fn send(&mut self, payload: &[u8]) -> io::Result<()> {
        self.socket
            .send(Message::Binary(payload.to_vec().into()))
            .map_err(|e| io::Error::other(format!("handshake write failed: {e}")))
    }

    fn recv(&mut self, timeout: Duration) -> io::Result<Vec<u8>> {
        let deadline = Instant::now() + timeout;
        loop {
            if Instant::now() >= deadline {
                // Empty rather than an error: "nothing yet" is an ordinary
                // outcome while waiting for a reply, and a dialect
                // accumulating a short answer must be able to tell it from
                // a broken connection.
                return Ok(Vec::new());
            }
            match self.socket.read() {
                Ok(Message::Binary(d)) => return Ok(d.to_vec()),
                Ok(Message::Text(t)) => return Ok(t.as_bytes().to_vec()),
                // Control frames are consumed here and never surface to a
                // dialect; tungstenite answers pings itself.
                Ok(_) => continue,
                Err(WsError::Io(e)) if would_block(&e) => continue,
                Err(e) => {
                    return Err(io::Error::other(format!(
                        "handshake: reading the reply failed: {e}"
                    )));
                }
            }
        }
    }
}

/// Opens the WebSocket, runs the dialect's handshake, and starts the
/// reader thread (plus a keepalive timer if the dialect asks for one).
pub fn connect(
    host: &str,
    port: u16,
    params: &WsParams,
    dialect: Arc<dyn Dialect>,
    sink: Arc<dyn ByteSink>,
) -> io::Result<Arc<WsSession>> {
    let stream = connect_timeout(host, port)?;
    stream.set_nodelay(true)?;
    // Blocking for the upgrade: tungstenite drives the client handshake
    // to completion synchronously. A read timeout goes on afterwards.
    stream.set_nonblocking(false)?;

    let uri = format!(
        "wss://{host}:{port}{}",
        request_target(&params.path, &params.query)
    );

    let mut builder = tungstenite::handshake::client::Request::builder()
        .method("GET")
        .uri(&uri)
        .header("Host", format!("{host}:{port}"))
        .header("Connection", "Upgrade")
        .header("Upgrade", "websocket")
        .header("Sec-WebSocket-Version", "13")
        .header("Sec-WebSocket-Key", generate_key())
        // Says the payload is raw bytes rather than base64 text. Asking
        // explicitly stops a server defaulting to base64.
        .header("Sec-WebSocket-Protocol", "binary");
    if !params.authorization.is_empty() {
        builder = builder.header("Authorization", params.authorization.as_str());
    }
    let request = builder
        .body(())
        .map_err(|e| io::Error::other(format!("could not build the request: {e}")))?;

    let connector = Connector::Rustls(client_config(&params.trust, &params.who)?);
    let (mut socket, _response) = client_tls_with_config(request, stream, None, Some(connector))
        .map_err(|e| {
            io::Error::other(format!(
                "WebSocket upgrade to wss://{host}:{port} failed: {e}"
            ))
        })?;

    // The dialect's own post-upgrade authentication, if it has one. Run
    // before the reader thread starts, so nothing competes for the socket
    // and a failure here is reported to the caller rather than to a sink.
    set_stream_read_timeout(socket.get_ref(), HANDSHAKE_TIMEOUT)?;
    dialect.handshake(&mut SocketHandshake {
        socket: &mut socket,
    })?;

    set_stream_read_timeout(socket.get_ref(), POLL_TIMEOUT)?;

    // A duplicate handle the reader waits on while the mutex is free. Its
    // own read timeout bounds `peek`, so the reader still rechecks `stop`
    // every POLL_TIMEOUT and `close()` reclaims the thread as promptly as
    // it always did.
    //
    // Best-effort: if the descriptor cannot be duplicated the reader falls
    // back to the original lock-then-read shape, which is correct and
    // merely has the latency this avoids. A transport that cannot be
    // duplicated is not a reason to refuse the connection.
    let reader_waiter = clone_stream_handle(socket.get_ref())
        .and_then(|s| {
            s.set_read_timeout(Some(POLL_TIMEOUT))?;
            Ok(s)
        })
        .ok();

    let socket = Arc::new(Mutex::new(socket));
    let stop = Arc::new(AtomicBool::new(false));

    let reader_socket = socket.clone();
    let reader_stop = stop.clone();
    let reader_sink = sink.clone();
    let reader_dialect = dialect.clone();
    // Whether the last locked read came up empty. Only then is it worth
    // waiting on the socket: tungstenite buffers whole frames, so several
    // messages can arrive in one TCP segment and the second one is already
    // in hand with nothing new to make the socket readable. Peeking in
    // that state would stall a burst of console output by a full
    // POLL_TIMEOUT per message -- the opposite of this change's purpose.
    let mut idle = false;
    let reader_thread = std::thread::spawn(move || {
        loop {
            if reader_stop.load(Ordering::Relaxed) {
                break;
            }
            // Wait for the socket to become readable BEFORE taking the lock.
            //
            // The obvious loop -- lock, then `read()` with a POLL_TIMEOUT --
            // holds the mutex for the entire idle wait, because an idle
            // connection is precisely the case where the read blocks the full
            // timeout. `write()`, `resize()` and the keepalive all contend on
            // that same mutex, so a keystroke typed into an idle session
            // waited ~100ms on average and 200ms worst case just to be framed.
            // That is felt directly on the Proxmox console path.
            //
            // `peek` on a duplicate handle does the waiting outside the lock:
            // it blocks (bounded by the same POLL_TIMEOUT, so the `stop` flag
            // is still checked just as often) and returns without consuming
            // anything. While it waits, the mutex is free and a writer takes
            // it immediately.
            //
            // The peek result is a HINT, never a decision. Under TLS,
            // readable bytes may be a partial record that yields no plaintext,
            // and a peeked byte may belong to a frame tungstenite has already
            // buffered -- so the code below still handles a would-block from
            // `read()` exactly as before. It is an optimisation of *when* the
            // lock is taken, not a change to what counts as data.
            if idle && let Some(waiter) = reader_waiter.as_ref() {
                let mut probe = [0u8; 1];
                match waiter.peek(&mut probe) {
                    // Readable, or the peer closed (peek returns 0 at
                    // EOF): either way there is something for `read()` to
                    // act on.
                    Ok(_) => {}
                    Err(ref e) if would_block(e) => continue,
                    // A real error is left for `read()` below to surface,
                    // so the reporting stays in one place.
                    Err(_) => {}
                }
            }
            // Now the lock, held only for as long as the read itself takes.
            let outcome = {
                let Ok(mut sock) = reader_socket.lock() else {
                    break;
                };
                sock.read()
            };
            // A read that produced nothing means the buffer is drained, so the
            // next iteration should wait on the socket rather than spin.
            idle = matches!(&outcome, Err(WsError::Io(e)) if would_block(e));
            match outcome {
                Ok(Message::Binary(data)) => {
                    reader_sink.on_bytes(&reader_dialect.decode_data(&data));
                }
                Ok(Message::Text(text)) => {
                    reader_sink.on_bytes(&reader_dialect.decode_data(text.as_bytes()));
                }
                Ok(Message::Close(_)) => {
                    reader_sink.on_closed("the server closed the WebSocket");
                    break;
                }
                // tungstenite answers pings itself.
                Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_)) => continue,
                Err(WsError::Io(e)) if would_block(&e) => {
                    // What lets the loop get back to checking `stop` in
                    // bounded time.
                    continue;
                }
                Err(WsError::ConnectionClosed | WsError::AlreadyClosed) => {
                    reader_sink.on_closed("the server closed the WebSocket");
                    break;
                }
                Err(e) => {
                    reader_sink.on_closed(&e.to_string());
                    break;
                }
            }
        }
    });

    // Only if the dialect asks for one. A dialect returning None starts no
    // thread at all, rather than a thread that wakes up to do nothing.
    let keepalive_thread = dialect.keepalive().map(|(frame, interval)| {
        let ka_socket = socket.clone();
        let ka_stop = stop.clone();
        std::thread::spawn(move || {
            let mut waited = Duration::ZERO;
            loop {
                // Slept in short slices rather than one long sleep, so
                // close() reclaims this thread promptly instead of waiting
                // out a full interval.
                std::thread::sleep(TICK);
                if ka_stop.load(Ordering::Relaxed) {
                    break;
                }
                waited += TICK;
                if waited < interval {
                    continue;
                }
                waited = Duration::ZERO;
                let Ok(mut sock) = ka_socket.lock() else {
                    break;
                };
                if sock.send(Message::Binary(frame.clone().into())).is_err() {
                    // The reader thread reports the real reason; this one
                    // just stops.
                    break;
                }
            }
        })
    });

    Ok(Arc::new(WsSession {
        socket,
        dialect,
        stop,
        reader_thread: Mutex::new(Some(reader_thread)),
        keepalive_thread: Mutex::new(keepalive_thread),
    }))
}

impl WsSession {
    /// Sends terminal input, framed by the dialect.
    pub fn write(&self, data: &[u8]) -> io::Result<()> {
        if data.is_empty() {
            return Ok(());
        }
        self.send_frame(self.dialect.encode_data(data))
    }

    /// Tells the far side the terminal's size, if the dialect can express
    /// one.
    ///
    /// Returns `Ok(())` having sent nothing when the dialect has no
    /// resize -- the raw case. A caller that must distinguish "sent" from
    /// "this dialect has no resize" should ask
    /// [`Dialect::encode_resize`] directly; the common case is a vtable
    /// entry that is simply left unwired for dialects without one.
    pub fn resize(&self, cols: u16, rows: u16) -> io::Result<()> {
        match self.dialect.encode_resize(cols, rows) {
            Some(frame) => self.send_frame(frame),
            None => Ok(()),
        }
    }

    fn send_frame(&self, payload: Vec<u8>) -> io::Result<()> {
        let mut sock = self
            .socket
            .lock()
            .map_err(|_| io::Error::other("websocket mutex poisoned"))?;
        sock.send(Message::Binary(payload.into()))
            .map_err(|e| io::Error::other(e.to_string()))?;
        match sock.flush() {
            Ok(()) => Ok(()),
            Err(WsError::Io(e)) if would_block(&e) => Ok(()),
            Err(e) => Err(io::Error::other(e.to_string())),
        }
    }

    /// Best-effort, bounded reclamation of the session's threads.
    ///
    /// **Not a safety mechanism, and must not be treated as one.** This
    /// cannot promise a thread has exited by the time it returns. A
    /// consumer whose sink borrows something it is about to free needs
    /// its own liveness flag, cleared before calling this, so a thread
    /// that outlives the timeout cannot call back into freed memory.
    pub fn close(&self) {
        self.stop.store(true, Ordering::Relaxed);
        // A close frame, best-effort: it lets the peer tear down cleanly
        // rather than waiting for a timeout. Failure is fine -- `stop`
        // plus the reader's own bounded timeout is what actually ends the
        // thread.
        if let Ok(mut sock) = self.socket.lock() {
            let _ = sock.close(None);
            let _ = sock.flush();
        }
        for slot in [&self.reader_thread, &self.keepalive_thread] {
            let handle = slot.lock().ok().and_then(|mut h| h.take());
            if let Some(handle) = handle {
                join_with_timeout(handle, Duration::from_millis(500));
            }
        }
    }
}

fn join_with_timeout(handle: std::thread::JoinHandle<()>, timeout: Duration) {
    let start = Instant::now();
    let mut handle = Some(handle);
    while let Some(h) = &handle {
        if h.is_finished() {
            let _ = handle.take().unwrap().join();
            return;
        }
        if start.elapsed() >= timeout {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ws::dialect::Raw;

    /// The raw dialect's resize is a no-op that succeeds, rather than an
    /// error: a caller wiring a generic vtable should not have to special
    /// case it, and a raw byte pipe genuinely has nothing to send.
    #[test]
    fn raw_resize_encodes_to_nothing() {
        assert!(Raw.encode_resize(80, 24).is_none());
    }

    #[test]
    fn default_params_are_the_raw_case() {
        let p = WsParams::default();
        assert_eq!(p.path, "/");
        assert!(p.authorization.is_empty());
        assert!(p.query.is_empty());
        assert!(matches!(p.trust, TrustMode::System));
    }
}
