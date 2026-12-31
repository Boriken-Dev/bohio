//! Where a machine is, and where this one listens, as text: every carrier this build has says the same things over it.

use core::fmt;
use core::net::SocketAddr;
use core::time::Duration;
use std::io;
use std::net::TcpListener;
use std::path::PathBuf;

use cabuya::address::{self, Address, Arrival, Carrier, Carriers, ListenEvent, Opening, Told};
#[cfg(feature = "web")]
use coqui_peer::storage::Folder;
use coqui_transport_pipe::PipeName;

use crate::wire::{Wire, unreachable};
use crate::{Error, MAX_LINKS, MAX_LINKS_OF_A_PEER};

/// How long a connection may take to open.
const CONNECT_WITHIN: Duration = Duration::from_secs(10);

/// `text` as an address: `HOST:PORT` is one over TCP, as `tcp://HOST:PORT` is.
fn read(text: &str) -> Result<Address, Error> {
    let text = text.trim();
    let whole = if text.contains("://") {
        text.to_owned()
    } else if let Some(name) = text.strip_prefix("pipe:") {
        format!("pipe://{name}")
    } else if let Some(path) = text.strip_prefix("unix:") {
        format!("unix://{path}")
    } else {
        format!("tcp://{text}")
    };
    Address::parse(&whole).map_err(|error| Error::Address {
        why: error.to_string(),
    })
}

/// An address as a person writes it: one over TCP is `HOST:PORT`.
fn shown(address: &Address) -> String {
    let text = address.to_string();
    text.strip_prefix("tcp://")
        .map_or_else(|| text.clone(), str::to_owned)
}

/// The folder this user's sockets are in, for a pipe by name. Windows has none.
fn sockets() -> Option<PathBuf> {
    let any = PipeName::named("guacara").ok()?;
    cfg!(unix).then(|| any.path().parent().map(PathBuf::from))?
}

/// Where a machine is and what its certificate has to be, for the carriers that have one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Route {
    address: String,
    certificate: Option<String>,
}

impl Route {
    /// To `address`: `HOST:PORT`, or `CARRIER://...` as the README lists them. It is read when it is used.
    pub fn new(address: impl Into<String>) -> Self {
        Self {
            address: address.into(),
            certificate: None,
        }
    }

    /// The hash of the certificate that `wss` or `webtransport` has to find there, as the listener shows it. Without one, the
    /// system's authorities say. The machine proves its own key besides, whatever carries the link.
    #[must_use]
    pub fn certificate(mut self, hash: Option<String>) -> Self {
        self.certificate = hash.filter(|hash| !hash.trim().is_empty());
        self
    }

    /// The address as it was given.
    #[must_use]
    pub fn address(&self) -> &str {
        &self.address
    }

    /// Whether it can be used by this build, without opening anything.
    ///
    /// # Errors
    ///
    /// [`Error::Address`].
    pub fn check(&self) -> Result<(), Error> {
        self.opening().map(drop)
    }

    pub(crate) fn opening(&self) -> Result<(Address, Opening), Error> {
        let address = read(&self.address)?;
        let mut opening = Opening::default();
        // The address is the person's own, from their settings or the command line.
        opening.carriers = Carriers::of(Carrier::ALL);
        opening.within = CONNECT_WITHIN;
        opening.sockets = sockets();
        opening.same_user = true;
        #[cfg(feature = "web")]
        if let Some(hash) = &self.certificate {
            opening
                .trust
                .pin(hash.trim())
                .map_err(|error| Error::Address {
                    why: format!("the certificate: {error}"),
                })?;
        }
        Ok((address, opening))
    }

    pub(crate) fn open(&self) -> Result<Wire, Error> {
        let (address, opening) = self.opening()?;
        address::open(&address, &opening).map_err(|error| unreachable(error.to_string()))
    }
}

impl<T: Into<String>> From<T> for Route {
    fn from(address: T) -> Self {
        Self::new(address)
    }
}

/// Whether another program has the port of `address`, which the refusal says only in the system's words.
fn is_taken(address: &Address) -> bool {
    let text = address.to_string();
    let Some(("tcp", at)) = text.split_once("://") else {
        return false;
    };
    TcpListener::bind(at).is_err_and(|error| error.kind() == io::ErrorKind::AddrInUse)
}

/// What a listener needs beside its address.
#[derive(Debug, Clone)]
pub struct Listening {
    /// PEM files with the certificate chain and its key: needed for `wss`, and used by `webtransport` where they are given, which makes
    /// one for itself without them.
    pub certificate: Option<(PathBuf, PathBuf)>,
    /// The file that one is kept in, with its key, so that its hash is the same after a restart; absent, it is another at every start.
    /// It is replaced when half its time is over, some days.
    pub made: Option<PathBuf>,
    /// The web pages and browser extensions that may connect over `ws`, `wss` and `webtransport`, each `scheme://host[:port]`, or `*`
    /// for any: none. Each proves a key as any other peer does; this keeps pages a person visits from trying at all.
    pub origins: Vec<String>,
    /// The most links of proven peers at once: [`MAX_LINKS`].
    pub links: usize,
    /// The most of those of one peer: [`MAX_LINKS_OF_A_PEER`].
    pub links_of_a_peer: usize,
}

impl Default for Listening {
    fn default() -> Self {
        Self {
            certificate: None,
            made: None,
            origins: Vec::new(),
            links: MAX_LINKS,
            links_of_a_peer: MAX_LINKS_OF_A_PEER,
        }
    }
}

/// An address this machine listens on until this is dropped.
#[derive(Debug)]
pub struct Listener {
    on: address::Listener,
    links: (usize, usize),
}

/// One other end that may be answered. It has proven nothing.
pub(crate) struct Arrived {
    arrival: Arrival,
    line: bool,
}

impl Arrived {
    pub(crate) fn source(&self) -> Option<SocketAddr> {
        self.arrival.source()
    }

    /// The process of this computer it is, where the system says.
    pub(crate) fn process(&self) -> Option<u32> {
        self.arrival.program()?.process
    }

    /// Whether it is a serial line, where silence is no failure: it only means that nobody asks.
    pub(crate) const fn is_line(&self) -> bool {
        self.line
    }

    /// Ends it from another thread, without waiting.
    pub(crate) fn ender(&self) -> Box<dyn FnOnce() + Send> {
        let ender = self.arrival.ender();
        Box::new(move || ender.end())
    }

    /// Its channel. A line is free for the next one once this is dropped.
    pub(crate) fn open(self) -> Result<Wire, Error> {
        self.arrival
            .open()
            .map_err(|error| unreachable(error.to_string()))
    }
}

impl Listener {
    /// Listens on `address`, read as a [`Route`]'s. A port of 0 is one the system picks. A serial
    /// line has one other end, which is answered for as long as this stands.
    ///
    /// # Errors
    ///
    /// [`Error::Address`] for what is no address, or none this build listens on; [`Error::Listen`] when it cannot be taken.
    pub fn bind(address: &str, listening: &Listening) -> Result<Self, Error> {
        let at = read(address)?;
        let mut how = address::Listening::default();
        how.sockets = sockets();
        how.carriers = Carriers::default().and(Carrier::Serial);
        how.certificate.clone_from(&listening.certificate);
        #[cfg(feature = "web")]
        if let Some(file) = &listening.made {
            let (folder, name) = Folder::of_file(file).map_err(|error| Error::Listen {
                why: format!("{}: {error}", file.display()),
            })?;
            how.made.keep = Some((alloc::sync::Arc::new(folder), name));
        }
        how.origins = match &listening.origins {
            origins if origins.iter().any(|origin| origin == "*") => address::Origins::Any,
            origins => address::Origins::These(origins.clone()),
        };
        how.told = Told::new(|event| match event {
            ListenEvent::CertificateRenewed(hash) => {
                tracing::warn!(
                    "the certificate was renewed, and who pins it needs the new hash: {hash}"
                );
            }
            ListenEvent::LineLost(why) => tracing::warn!("the serial line is not there now: {why}"),
            ListenEvent::NotTaken(why) => tracing::debug!("a connection was let go: {why}"),
            event => tracing::warn!(?event, "the listener"),
        });
        let bound = address::Listener::bind(&at, &how).map_err(|error| match error {
            address::ListenError::Bind(why) => Error::Listen {
                why: match is_taken(&at) {
                    true => format!("{}: another program already listens there", address.trim()),
                    false => format!("{}: {why}", address.trim()),
                },
            },
            error => Error::Address {
                why: error.to_string(),
            },
        })?;
        Ok(Self {
            on: bound,
            links: (listening.links, listening.links_of_a_peer),
        })
    }

    /// Where it listens, with the port it got, as a person gives it to the other machine.
    #[must_use]
    pub fn at(&self) -> String {
        shown(self.on.address())
    }

    /// The address and port, when it listens on TCP: what the local network can be told.
    #[must_use]
    pub fn socket(&self) -> Option<SocketAddr> {
        self.at().parse().ok()
    }

    /// The hash of the certificate a `webtransport` listener presents, for the other machine to be given.
    #[must_use]
    pub fn certificate(&self) -> Option<String> {
        self.on.certificate_hash()
    }

    /// The most links at once, and of one peer.
    pub(crate) const fn links(&self) -> (usize, usize) {
        self.links
    }

    pub(crate) fn accept(&self, wait: Duration) -> io::Result<Option<Arrived>> {
        let line = self.on.address().carrier() == Carrier::Serial;
        let arrival = self.on.accept(wait)?;
        Ok(arrival.map(|arrival| Arrived { arrival, line }))
    }
}

impl fmt::Display for Listener {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.at())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_without_a_carrier_is_over_tcp_and_shown_as_it_is_written() {
        for (text, wanted) in [
            ("127.0.0.1:7722", Some("127.0.0.1:7722")),
            (" tcp://box:7722 ", Some("box:7722")),
            ("[::1]:7722", Some("[::1]:7722")),
            ("pipe:guacara-x", Some("pipe://guacara-x")),
            ("box", None),
            ("", None),
            ("ftp://box:1", None),
        ] {
            let read = read(text);
            assert_eq!(
                read.as_ref().ok().map(shown).as_deref(),
                wanted,
                "{text}: {read:?}"
            );
        }
        assert!(matches!(
            Route::new("box").check(),
            Err(Error::Address { .. })
        ));
    }

    #[test]
    fn a_port_the_system_picks_is_told() {
        let listener = Listener::bind("127.0.0.1:0", &Listening::default()).unwrap();
        assert_ne!(listener.socket().unwrap().port(), 0);
        let taken = Listener::bind(&listener.at(), &Listening::default());
        assert!(matches!(taken, Err(Error::Listen { why }) if why.contains(&listener.at())));
    }
}
