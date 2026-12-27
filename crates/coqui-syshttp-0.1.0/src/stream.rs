//! An encrypted connection to a server, through the proxy the system says, for a protocol that is
//! not an HTTP client's: a WebSocket, or one of its own. And a look at a server's certificate on
//! the same way there.
//!
//! ```no_run
//! # async fn example() -> Result<(), coqui_syshttp::Error> {
//! use coqui_syshttp::stream::Dialer;
//! use coqui_syshttp::tls::{ClientCertificates, Tls, Trust};
//!
//! let dialer = Dialer::new();
//! let system = Tls::builder().client_certificates(ClientCertificates::None).build()?;
//! let shown = dialer.look("host.example", 443, &system).await?;
//! let trust = match shown.problem {
//!     None => Trust::System,
//!     // Ask a person first: this one certificate is trusted from here on.
//!     Some(_) => Trust::Certificate(shown.certificate),
//! };
//! let tls = Tls::builder().trust(trust).build()?;
//! let connection = dialer.connect("host.example", 443, &tls.into()).await?;
//! # Ok(())
//! # }
//! ```

use alloc::format;
use alloc::string::ToString;
use alloc::sync::Arc;
use core::time::Duration;

use coqui_proxy::asynch::Connection;
use coqui_proxy::{ProxyConnector, Resolver};
use coqui_sslcontext::{Shown, Tls};
use rustls::ClientConfig;
use rustls::pki_types::ServerName;

use crate::{Error, Reason};

/// TLS to the server, over a direct connection or a proxy's tunnel.
pub type TlsStream = tokio_rustls::client::TlsStream<Connection>;

/// Makes encrypted connections. A clone shares the memory of failed proxies.
///
/// It needs a Tokio runtime.
#[derive(Debug, Clone)]
pub struct Dialer {
    resolver: Resolver,
    connector: ProxyConnector,
    handshake: Duration,
}

impl Default for Dialer {
    fn default() -> Self {
        Self::new()
    }
}

impl Dialer {
    /// The default limit of a TLS handshake.
    pub const DEFAULT_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(20);

    /// A dialer that asks [`Resolver::system`] for the way and connects with a default
    /// [`ProxyConnector`].
    #[must_use]
    pub fn new() -> Self {
        Self {
            resolver: Resolver::system(),
            connector: ProxyConnector::default(),
            handshake: Self::DEFAULT_HANDSHAKE_TIMEOUT,
        }
    }

    /// Who decides the proxy.
    #[must_use]
    pub fn with_resolver(mut self, resolver: Resolver) -> Self {
        self.resolver = resolver;
        self
    }

    /// How connections and proxy logins are made, their time limit included.
    #[must_use]
    pub fn with_connector(mut self, connector: ProxyConnector) -> Self {
        self.connector = connector;
        self
    }

    /// How long a TLS handshake may take (default 20 s).
    #[must_use]
    pub fn with_handshake_timeout(mut self, limit: Duration) -> Self {
        self.handshake = limit;
        self
    }

    /// Who decides the proxy, for an HTTP client that goes the same way.
    #[must_use]
    pub fn resolver(&self) -> &Resolver {
        &self.resolver
    }

    /// How connections are made, for an HTTP client that goes the same way.
    #[must_use]
    pub fn connector(&self) -> &ProxyConnector {
        &self.connector
    }

    /// Connects to `host:port`, a server that `tls` trusts.
    ///
    /// # Errors
    ///
    /// [`Error::Proxy`] when the server or a proxy could not be reached or the handshake failed (an
    /// untrusted certificate among it), [`Error::Tls`] when the configuration cannot be built and
    /// [`Error::Http`] for a host no certificate can name.
    pub async fn connect(&self, host: &str, port: u16, tls: &Arc<Tls>) -> Result<TlsStream, Error> {
        let name = server_name(host)?;
        let tunnel = self.tunnel(host, port).await?;
        self.limited(handshake(name, tls, tunnel)).await
    }

    /// Connects to `host:port` only to see its certificate, sends nothing and says what the trust
    /// of `tls` has against it (see [`Tls::look`]).
    ///
    /// # Errors
    ///
    /// As [`Dialer::connect`], but not for an untrusted certificate.
    pub async fn look(&self, host: &str, port: u16, tls: &Tls) -> Result<Shown, Error> {
        let name = server_name(host)?;
        let (config, look) = tls.look()?;
        let tunnel = self.tunnel(host, port).await?;
        self.limited(secure(name, config, tunnel)).await?;
        look.shown()
            .ok_or_else(|| Error::Http(Reason::new("the server showed no certificate")))
    }

    async fn tunnel(&self, host: &str, port: u16) -> Result<Connection, Error> {
        let host = bare(host);
        let url = if host.contains(':') {
            format!("https://[{host}]:{port}/")
        } else {
            format!("https://{host}:{port}/")
        };
        let connector = self.connector.asynch();
        Ok(connector.connect_url(&self.resolver, &url).await?)
    }

    async fn limited<T>(
        &self,
        handshake: impl Future<Output = Result<T, Error>>,
    ) -> Result<T, Error> {
        tokio::time::timeout(self.handshake, handshake)
            .await
            .map_err(|_| {
                std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "the TLS handshake took too long",
                )
            })?
    }
}

fn bare(host: &str) -> &str {
    host.trim_start_matches('[').trim_end_matches(']')
}

fn server_name(host: &str) -> Result<ServerName<'static>, Error> {
    ServerName::try_from(bare(host).to_string())
        .map_err(|_| Error::Http(Reason::new("the host is not a valid server name")))
}

/// TLS over `tunnel` to the server `host`, with the configuration `tls` has for it.
#[cfg(feature = "hyper")]
pub(crate) async fn over(
    host: &str,
    tls: &Arc<Tls>,
    tunnel: Connection,
) -> Result<TlsStream, Error> {
    handshake(server_name(host)?, tls, tunnel).await
}

async fn handshake(
    name: ServerName<'static>,
    tls: &Arc<Tls>,
    tunnel: Connection,
) -> Result<TlsStream, Error> {
    let host = name.to_str().into_owned();
    let tls = Arc::clone(tls);
    // The keystore may ask for a PIN: keep that off the runtime's workers.
    let config = tokio::task::spawn_blocking(move || tls.client_config(&host))
        .await
        .map_err(std::io::Error::other)??;
    secure(name, config, tunnel).await
}

async fn secure(
    name: ServerName<'static>,
    config: Arc<ClientConfig>,
    tunnel: Connection,
) -> Result<TlsStream, Error> {
    let connector = tokio_rustls::TlsConnector::from(config);
    Ok(connector.connect(name, tunnel).await?)
}
