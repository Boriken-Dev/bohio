//! The [`Dialect`] trait: what a vendor's serial-over-WebSocket protocol
//! adds on top of the transport, and nothing else.
//!
//! # The shape, and where it came from
//!
//! This trait was written *after* two dialects were studied and one was
//! proven live, deliberately rather than incidentally. A trait derived
//! from a single implementation tends to be that implementation's private
//! structure with `pub` in front of it; the test applied here instead was
//! that **the raw case must implement it trivially**. [`Raw`] overrides
//! nothing at all -- every method's default is already correct for a byte
//! pipe. If a future change to this trait forces `Raw` to grow a method
//! body, that change is over-fitted to whoever motivated it.
//!
//! | | Proxmox `termproxy` | raw |
//! |---|---|---|
//! | handshake | `{user}:{ticket}\n` then wait for `OK` | none |
//! | outbound data | `0:{len}:{data}` | verbatim |
//! | inbound data | raw | raw |
//! | resize | `1:{cols}:{rows}:` | unsupported |
//! | keepalive | `2`, every 30s | none |
//!
//! # Why encode/decode return owned bytes rather than borrow
//!
//! `encode_data` genuinely *prepends* a header whose length depends on
//! the payload, so there is no borrowed form for the Proxmox case to
//! return. The raw case pays one allocation per keystroke for that, which
//! is not a rate anything here needs to optimise -- terminal input is
//! human-paced. Inbound is the volume direction, and [`decode_data`] is
//! shaped to avoid the same cost: it returns a `Cow`, so a dialect that
//! does not reframe inbound -- which is *both* dialects studied -- passes
//! the buffer through borrowed.
//!
//! [`decode_data`]: Dialect::decode_data

use std::borrow::Cow;
use std::io;
use std::time::Duration;

/// The two directions a handshake can go, expressed as one small
/// interface so [`Dialect::handshake`] can drive a multi-step exchange
/// without this crate deciding how many steps there are.
///
/// Handed to the dialect for the duration of the handshake only. After
/// [`Dialect::handshake`] returns, the transport takes the socket back
/// and the dialect never touches it again -- which is what keeps a
/// dialect from having to know about the reader thread, the poll timeout
/// or the mutex that appear the moment the session is running.
pub trait Handshake {
    /// Sends one binary WebSocket frame.
    fn send(&mut self, payload: &[u8]) -> io::Result<()>;

    /// Reads whatever arrives next, waiting at most `timeout`.
    ///
    /// Returns an empty `Vec` when the timeout expires with nothing read,
    /// rather than an error: "nothing yet" is an ordinary outcome while
    /// waiting for a reply, and a caller accumulating a short answer needs
    /// to distinguish it from a broken connection. Control frames are
    /// consumed internally and never surface here.
    fn recv(&mut self, timeout: Duration) -> io::Result<Vec<u8>>;
}

/// What one vendor's serial-over-WebSocket protocol adds on top of the
/// transport.
///
/// Every method has a default that is correct for a raw byte pipe, so a
/// dialect implements only what it actually changes.
pub trait Dialect: Send + Sync {
    /// Runs any post-upgrade authentication, before the reader thread
    /// starts.
    ///
    /// **This is where a silent-failure mode gets caught, and that is its
    /// main reason for existing.** Proxmox's `termproxy` answers a
    /// stream-level login with `OK`; skip the exchange and the socket
    /// stays open and completely silent, which is indistinguishable from
    /// a guest with no getty attached. A dialect that expects a reply
    /// should *wait for it* here and return an error if it does not come
    /// -- this is the last moment at which a bad credential and a quiet
    /// line are still telling apart.
    ///
    /// The default does nothing: for a raw pipe, the upgrade succeeding
    /// is the whole opening sequence.
    fn handshake(&self, _io: &mut dyn Handshake) -> io::Result<()> {
        Ok(())
    }

    /// Frames outbound terminal input.
    ///
    /// The default is verbatim passthrough.
    fn encode_data(&self, data: &[u8]) -> Vec<u8> {
        data.to_vec()
    }

    /// Un-frames one inbound WebSocket payload.
    ///
    /// The default borrows the buffer unchanged. Both dialects studied
    /// send inbound raw even when outbound is framed -- Proxmox's
    /// asymmetry is documented, not an oversight -- so this default is
    /// the common case rather than merely the simple one.
    fn decode_data<'a>(&self, data: &'a [u8]) -> Cow<'a, [u8]> {
        Cow::Borrowed(data)
    }

    /// Frames a terminal resize, or returns `None` if the dialect has no
    /// way to express one.
    ///
    /// `None` is the default and is the honest answer for a raw byte
    /// pipe: a serial line has no notion of rows and columns, so a caller
    /// should leave its `set_terminal_size` unimplemented rather than
    /// wire it to something that discards the request.
    fn encode_resize(&self, _cols: u16, _rows: u16) -> Option<Vec<u8>> {
        None
    }

    /// The keepalive frame and how often to send it, or `None` for a
    /// dialect that needs none.
    ///
    /// Not an optimisation where it applies: `termproxy` enforces a
    /// 5-minute idle timeout and closes *cleanly* when it expires, so a
    /// missing keepalive presents as a random disconnect rather than as a
    /// timeout. Returning `Some` starts a timer thread; returning `None`
    /// starts no thread at all.
    fn keepalive(&self) -> Option<(Vec<u8>, Duration)> {
        None
    }
}

/// The raw byte pipe: bytes in, bytes out, no dialect at all.
///
/// **Implements [`Dialect`] with an empty body.** That is the property
/// this trait is shaped around -- see the module doc.
#[derive(Debug, Clone, Copy, Default)]
pub struct Raw;

impl Dialect for Raw {}

#[cfg(test)]
mod tests {
    use super::*;

    /// The defining property of this trait's shape. If `Raw` ever needs a
    /// method body, the trait has drifted toward one vendor.
    #[test]
    fn raw_passes_everything_through_untouched() {
        let raw = Raw;
        assert_eq!(raw.encode_data(b"hello"), b"hello");
        assert_eq!(&*raw.decode_data(b"hello"), b"hello");
        // Borrowed, not copied: inbound is the volume direction.
        assert!(matches!(raw.decode_data(b"hello"), Cow::Borrowed(_)));
        // A raw pipe has no rows and columns, and says so rather than
        // silently discarding a resize.
        assert!(raw.encode_resize(80, 24).is_none());
        assert!(raw.keepalive().is_none());
    }
}
