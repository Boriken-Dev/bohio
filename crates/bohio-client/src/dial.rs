//! Where a link goes: the address of a machine, and how a channel to it is opened.
//!
//! The addresses and the carriers are [`cabuya::address`]'s, named here again so that a program needs no other crate to dial. What is
//! this crate's own is [`Settings::opening`], which opens an address with the bounds of a link, and [`suits`].
//!
//! | Address | Carrier |
//! | --- | --- |
//! | `tcp://host:port` | a TCP socket |
//! | `pipe://NAME`, `pipe:///path/to.sock` | a Windows named pipe or a Unix domain socket |
//! | `ws://host[:port][/path]`, `wss://host[:port][/path]` | a WebSocket (TLS for `wss`), binary messages |
//! | `webtransport://host:port[/path]` | WebTransport over QUIC (UDP), always TLS; a WebSocket address can follow when the path is blocked |
//! | `serial://PORT?baud=115200` | a serial port, COBS frames with a check |
//! | `stdio://PROGRAM ARG...` | a program started with its standard streams as the channel |

use std::path::PathBuf;

pub use cabuya::address::{
    Address, AddressError, Carrier, Carriers, ChannelLimits, CommandError, OpenError, Opening,
    PinError, Place, Reached, SerialError, SerialOptions, ServerTrust, Tried, open, own_streams,
    reach, split_command,
};
pub use coqui_transport_web::webtransport::{MIN_MTU, Mtu};

use crate::link::Settings;

/// Why the ways to open an address do not go with it. It never quotes the address, which can hold a credential.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Unsuited {
    /// A fallback is a `ws://` or `wss://` address that follows a `webtransport://` one.
    #[error("a fallback is a `ws://` or `wss://` address that follows a `webtransport://` one")]
    Fallback,
    /// The MTU settings are for a `webtransport://` address.
    #[error("the MTU settings are for a `webtransport://` address")]
    Mtu,
    /// An MTU value is below what QUIC needs; the text names the value.
    #[error("{0}")]
    MtuTooSmall(String),
}

/// Whether what `opening` says of WebTransport goes with `address`. Opening an address on another carrier leaves its fallback and its
/// packet sizes out, which is not what a person who set them expects.
///
/// # Errors
///
/// [`Unsuited`].
pub fn suits(address: &Address, opening: &Opening) -> Result<(), Unsuited> {
    let web_transport = address.carrier() == Carrier::WebTransport;
    if let Some(fallback) = &opening.fallback
        && !(web_transport && fallback.carrier() == Carrier::WebSocket)
    {
        return Err(Unsuited::Fallback);
    }
    if opening.mtu != Mtu::default() && !web_transport {
        return Err(Unsuited::Mtu);
    }
    opening
        .mtu
        .check()
        .map_err(|error| Unsuited::MtuTooSmall(error.to_string()))
}

/// The folder in which a `pipe://NAME` is this user's: `XDG_RUNTIME_DIR` or `TMPDIR`, and for a service that has neither (systemd sets
/// only `RUNTIME_DIRECTORY` for `RuntimeDirectory=`) the first one that names. `None` on Windows, where pipes have no folder, and
/// where none of them is an absolute path.
#[must_use]
pub fn sockets() -> Option<PathBuf> {
    if cfg!(windows) {
        return None;
    }
    sockets_of(|name| std::env::var_os(name))
}

fn sockets_of(variable: impl Fn(&str) -> Option<std::ffi::OsString>) -> Option<PathBuf> {
    let absolute = |path: PathBuf| Some(path).filter(|path| path.is_absolute());
    ["XDG_RUNTIME_DIR", "TMPDIR"]
        .into_iter()
        .filter_map(&variable)
        .find_map(|folder| absolute(folder.into()))
        .or_else(|| {
            let listed = variable("RUNTIME_DIRECTORY")?;
            absolute(std::env::split_paths(&listed).next()?)
        })
}

impl Settings {
    /// What a channel of a link holds before its other end proved anything.
    #[must_use]
    pub fn channel_limits(&self) -> ChannelLimits {
        let mut limits = ChannelLimits::default();
        limits.queued_bytes = self.queued_bytes.max(1);
        limits.send = self.send_limit;
        limits.tcp_send_buffer = self.tcp_send_buffer;
        limits.tcp_receive_buffer = self.tcp_receive_buffer;
        limits
    }

    /// How an address is opened for a link with these settings, within [`Settings::proof_timeout`].
    ///
    /// It takes every carrier but `serial`, which opens a device, and `stdio`, which starts a program: an address that came from
    /// somebody else must reach neither. For one the user of this machine wrote there is [`Settings::opening_all`].
    #[must_use]
    pub fn opening(&self) -> Opening {
        let mut opening = Opening::default();
        opening.within = self.proof_timeout;
        opening.limits = self.channel_limits();
        opening.sockets = sockets();
        opening
    }

    /// As [`Settings::opening`], over every carrier: for an address the user of this machine gave, never one from somebody else.
    #[must_use]
    pub fn opening_all(&self) -> Opening {
        let mut opening = self.opening();
        opening.carriers = Carriers::of(Carrier::ALL);
        opening
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::sockets_of;
    use std::ffi::OsString;
    use std::path::Path;

    fn with(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<OsString> {
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| OsString::from(value))
        }
    }

    #[test]
    fn a_service_with_only_a_runtime_directory_gets_its_socket_there() {
        let service = with(&[("RUNTIME_DIRECTORY", "/run/bohio:/run/other")]);
        assert_eq!(
            sockets_of(service).as_deref(),
            Some(Path::new("/run/bohio"))
        );
        let user = with(&[
            ("XDG_RUNTIME_DIR", "/run/user/1"),
            ("RUNTIME_DIRECTORY", "/run/bohio"),
        ]);
        assert_eq!(sockets_of(user).as_deref(), Some(Path::new("/run/user/1")));
        assert_eq!(sockets_of(with(&[])), None);
        assert_eq!(sockets_of(with(&[("RUNTIME_DIRECTORY", "relative")])), None);
    }
}
