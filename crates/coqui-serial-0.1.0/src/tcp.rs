//! A serial console as a raw TCP socket: bytes in, bytes out, nothing
//! negotiated.
//!
//! This is what a console server does in its simplest mode — `ser2net`
//! with a plain `tcp` accepter, a Lantronix or Digi terminal server, QEMU's
//! `-serial tcp:` — and it is also pySerial's `socket://`. The far end has
//! a real UART on it; this end has a socket, and between them there is no
//! protocol at all.
//!
//! ```no_run
//! use std::sync::Arc;
//! use coqui_serial::{ByteSink, tcp};
//!
//! # struct Print;
//! # impl ByteSink for Print {
//! #     fn on_bytes(&self, _: &[u8]) {}
//! #     fn on_closed(&self, _: &str) {}
//! # }
//! let session = tcp::connect("console.example.net", 7003, Arc::new(Print))?;
//! session.write(b"\r")?;
//! session.close();
//! # Ok::<(), std::io::Error>(())
//! ```
//!
//! # Why [`connect`] takes no [`crate::PortSettings`]
//!
//! Because it could not honour them. A TCP socket has no line discipline:
//! there is no wire-level concept a baud rate, a parity bit or a stop bit
//! could act on, and whatever the far end's UART is configured for was
//! decided by whoever configured the console server.
//!
//! Accepting settings here and dropping them would be the easy signature
//! and the dishonest one — a caller would reasonably read
//! `connect(host, port, &settings, sink)` as "these settings are applied".
//! A caller that wants its user's `baud=` to mean something over a network
//! wants an RFC 2217 client — a separate crate, built on this one — which
//! negotiates it and reports what the peer answered.
//!
//! # What a round trip through here does prove
//!
//! The byte path end to end, session lifecycle, reader-thread shutdown and
//! close behaviour — genuinely, and without needing any hardware, which is
//! what makes this the transport to test the other two against. What it
//! cannot prove is anything about framing: a clean run here is not
//! evidence that a real serial line's baud rate or parity works, because
//! nothing here touched either.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::ByteSink;
use crate::join::join_with_timeout;

/// A live socket, plus the reader thread draining it into the sink.
#[derive(Debug)]
pub struct TcpSession {
    writer: Mutex<TcpStream>,
    stop: Arc<AtomicBool>,
    reader_thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

/// Connects to `host:port` and starts a background thread forwarding every
/// byte read to `sink`.
///
/// The reader uses a short read timeout rather than a blocking read, so
/// [`TcpSession::close`] can be noticed in bounded time — a close that
/// cannot bound how long its reader takes to exit is a close that cannot
/// bound anything at all.
pub fn connect(host: &str, port: u16, sink: Arc<dyn ByteSink>) -> std::io::Result<Arc<TcpSession>> {
    let stream = TcpStream::connect((host, port))?;
    stream.set_nodelay(true)?;
    let mut reader = stream.try_clone()?;
    reader.set_read_timeout(Some(Duration::from_millis(200)))?;
    let writer = stream;

    let stop = Arc::new(AtomicBool::new(false));
    let reader_stop = stop.clone();
    let reader_sink = sink.clone();
    let reader_thread = std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        loop {
            if reader_stop.load(Ordering::Relaxed) {
                break;
            }
            match reader.read(&mut buf) {
                Ok(0) => {
                    // A TCP peer closing IS end-of-stream, unlike a local
                    // serial port's read(): see `device`'s identical
                    // branch for why that one treats 0 as "nothing right
                    // now" rather than closure. Here the far end is gone.
                    reader_sink.on_closed("the connection was closed by the peer");
                    break;
                }
                Ok(n) => reader_sink.on_bytes(&buf[..n]),
                Err(e)
                    if e.kind() == std::io::ErrorKind::TimedOut
                        || e.kind() == std::io::ErrorKind::WouldBlock =>
                {
                    // What lets the loop get back to checking `stop` in
                    // bounded time.
                    continue;
                }
                Err(e) => {
                    reader_sink.on_closed(&e.to_string());
                    break;
                }
            }
        }
    });

    Ok(Arc::new(TcpSession {
        writer: Mutex::new(writer),
        stop,
        reader_thread: Mutex::new(Some(reader_thread)),
    }))
}

impl TcpSession {
    /// Sends `data` to the far end verbatim. No escaping: this transport
    /// has no in-band commands to collide with, unlike anything built on
    /// Telnet — RFC 2217, say — where a literal 0xFF has to be doubled.
    pub fn write(&self, data: &[u8]) -> std::io::Result<()> {
        let mut w = self.writer.lock().expect("tcp writer mutex poisoned");
        w.write_all(data)?;
        w.flush()
    }

    /// Stops the reader thread and shuts down the socket's read half.
    ///
    /// Shutting down the read half wakes a reader that is between timeout
    /// polls, which is why this returns faster than a local device's
    /// close: a serial handle has no equivalent, so that one waits out its
    /// own timeout.
    ///
    /// Bounded, not guaranteed — see the crate documentation's note on
    /// liveness.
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
            .expect("tcp reader-thread mutex poisoned")
            .take();
        if let Some(handle) = handle {
            join_with_timeout(handle, Duration::from_millis(500));
        }
    }
}
