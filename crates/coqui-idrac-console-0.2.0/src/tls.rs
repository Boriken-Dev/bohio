//! The controller's certificate, and connections to whoever holds it.
//!
//! Most controllers have a certificate of their own making. A program looks at it with [`certificate`], decides, and goes on
//! with [`Trust::Certificate`]: every later connection is then to that certificate or to none.

use std::io::ErrorKind;
use std::sync::Arc;
use std::time::Duration;

use coqui_syshttp::stream::Dialer;
pub use coqui_syshttp::stream::TlsStream;
use coqui_syshttp::tls::{ClientCertificates, Tls};
pub use coqui_syshttp::tls::{Shown, Trust};
use coqui_syshttp::{ProxyConnector, proxy};

use crate::error::{Error, Result};

/// How long a controller may take to accept a connection and to encrypt it, each.
const LIMIT: Duration = Duration::from_secs(20);

/// Connects to look at the controller's certificate, and sends nothing.
///
/// # Errors
///
/// Why there was no encrypted connection.
pub async fn certificate(host: &str, port: u16, trust: &Trust) -> Result<Shown> {
    Ok(dialer().look(host, port, &*config(trust)?).await?)
}

/// The way to a controller: the one the system says, through its proxy where it has one.
pub(crate) fn dialer() -> Dialer {
    Dialer::new()
        .with_connector(ProxyConnector::builder().timeout(LIMIT).build())
        .with_handshake_timeout(LIMIT)
}

pub(crate) fn config(trust: &Trust) -> Result<Arc<Tls>> {
    let tls = Tls::builder()
        .trust(trust.clone())
        .client_certificates(ClientCertificates::None);
    let tls = tls.build().map_err(coqui_syshttp::Error::from)?;
    Ok(Arc::new(tls))
}

impl From<coqui_syshttp::Error> for Error {
    fn from(why: coqui_syshttp::Error) -> Self {
        match why {
            // What the handshake itself failed by.
            coqui_syshttp::Error::Proxy(proxy::Error::Io(why))
                if why.kind() == ErrorKind::InvalidData =>
            {
                Self::Tls(why.to_string())
            }
            coqui_syshttp::Error::Proxy(proxy::Error::Io(why)) => Self::Io(why),
            coqui_syshttp::Error::Proxy(why) => Self::Io(std::io::Error::other(why)),
            other => Self::Tls(other.to_string()),
        }
    }
}
