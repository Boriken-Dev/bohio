//! A real local serial port: `COM3`, `/dev/ttyUSB0`, `/dev/cu.usbserial-*`.
//!
//! The only transport in this crate where the settings reach hardware. The
//! operating system programs a UART, so a wrong baud rate here produces
//! actual garbage on an actual wire rather than a value nobody reads.
//!
//! ```no_run
//! use std::sync::Arc;
//! use coqui_serial::{ByteSink, PortSettings, device};
//!
//! # struct Print;
//! # impl ByteSink for Print {
//! #     fn on_bytes(&self, _: &[u8]) {}
//! #     fn on_closed(&self, _: &str) {}
//! # }
//! let session = device::open("COM3", &PortSettings::default(), Arc::new(Print))?;
//! session.write(b"\r")?;
//! session.close();
//! # Ok::<(), serialport::Error>(())
//! ```
//!
//! # No handshake, no "connected", and silence is not an error
//!
//! There is nothing here to authenticate and nothing that confirms another
//! party exists. [`open`] succeeding means the device node was claimed,
//! not that anything on the far end is talking — a port that opens and
//! then shows nothing is the ordinary case, not a fault. Callers that
//! report "connected" on a successful open are describing the local
//! handle, and should say so.
//!
//! # Two settings this crate can express and a local port cannot
//!
//! [`crate::Parity::Mark`]/[`Space`](crate::Parity::Space) and
//! [`crate::StopBits::OnePointFive`] are real RFC 2217 encodings with no
//! equivalent in the platform serial API this module uses; they degrade to
//! `None` and `One` respectively. That asymmetry is deliberate and
//! documented on the conversions themselves — a value that survives to a
//! remote port and not a local one is worth knowing about before it is
//! discovered on a wire.

use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serialport::SerialPort;

use crate::join::join_with_timeout;
use crate::{ByteSink, PortSettings};

/// An open local port, plus the reader thread draining it into the sink.
pub struct DeviceSession {
    writer: Mutex<Box<dyn SerialPort>>,
    stop: Arc<AtomicBool>,
    reader_thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

/// Written out rather than derived: `dyn SerialPort` is not `Debug`, and
/// the useful thing to show is the port's name, which the trait does
/// expose. Locking to read it would let a `{:?}` in a log deadlock against
/// a concurrent write, so a held lock prints as such.
impl std::fmt::Debug for DeviceSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = match self.writer.try_lock() {
            Ok(w) => w.name().unwrap_or_else(|| "<unnamed>".to_string()),
            Err(_) => "<in use>".to_string(),
        };
        f.debug_struct("DeviceSession")
            .field("device", &name)
            .field("stopping", &self.stop.load(Ordering::Relaxed))
            .finish()
    }
}

/// Opens `device` with `settings` and starts a background thread
/// forwarding every byte read to `sink`.
///
/// Two independently opened handles to the same port — one for the reader
/// thread, one kept for writes — because a `SerialPort` is `Read + Write`
/// on one object, and a blocking read on a dedicated thread must not stop
/// the caller writing. `try_clone()` is exactly what the platform crate
/// provides for that split.
///
/// The read timeout is short by design rather than absent: it is the only
/// thing that lets the reader loop notice [`DeviceSession::close`] in
/// bounded time, because a serial handle has no shutdown that would
/// unblock it.
pub fn open(
    device: &str,
    settings: &PortSettings,
    sink: Arc<dyn ByteSink>,
) -> Result<Arc<DeviceSession>, serialport::Error> {
    let port = serialport::new(device, settings.baud)
        .data_bits(settings.data_bits.into())
        .parity(settings.parity.into())
        .stop_bits(settings.stop_bits.into())
        .flow_control(settings.flow_control.into())
        .timeout(Duration::from_millis(200))
        .open()?;

    let mut reader = port.try_clone()?;
    let writer = port;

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
                    // Not EOF in the pipe sense -- a serial port has none
                    // -- but some backends (a pty standing in for
                    // hardware) do produce it. Treat it as "nothing
                    // available right now", not closure: silence is the
                    // normal case here, see the module doc.
                    //
                    // Sleep, do not spin. The 200ms timeout above only
                    // bounds the `TimedOut` branch; a backend that returns
                    // `Ok(0)` *immediately* -- some pty stand-ins, and some
                    // USB adapters at the moment they are unplugged --
                    // never reaches it, so a bare `continue` here pins this
                    // thread at 100% CPU for as long as the condition
                    // lasts. The sleep is short enough to stay invisible on
                    // a line that resumes and long enough to make the spin
                    // impossible.
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                }
                Ok(n) => reader_sink.on_bytes(&buf[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::TimedOut => {
                    // The whole reason for a short timeout rather than a
                    // blocking read: this is the only way the loop gets
                    // back to checking `stop` in bounded time.
                    continue;
                }
                Err(e) => {
                    reader_sink.on_closed(&e.to_string());
                    break;
                }
            }
        }
    });

    Ok(Arc::new(DeviceSession {
        writer: Mutex::new(writer),
        stop,
        reader_thread: Mutex::new(Some(reader_thread)),
    }))
}

impl DeviceSession {
    /// Sends `data` to the port verbatim.
    pub fn write(&self, data: &[u8]) -> std::io::Result<()> {
        let mut w = self.writer.lock().expect("serial writer mutex poisoned");
        w.write_all(data)?;
        w.flush()
    }

    /// Signals the reader loop to stop and waits, up to half a second, for
    /// its thread to exit.
    ///
    /// Bounded, not guaranteed — see the crate documentation's note on
    /// liveness. An earlier design elsewhere used an *unconditional* join
    /// here on the theory that "the reader thread has exited" was what
    /// made a sink safe to drop; that turned into an unconditional hang
    /// the first time the underlying handle did not unblock, which is why
    /// the guarantee belongs to the caller's own flag and this call is
    /// only a promptness measure.
    pub fn close(&self) {
        self.stop.store(true, Ordering::Relaxed);
        let handle = self
            .reader_thread
            .lock()
            .expect("serial reader-thread mutex poisoned")
            .take();
        if let Some(handle) = handle {
            join_with_timeout(handle, Duration::from_millis(500));
        }
    }
}
