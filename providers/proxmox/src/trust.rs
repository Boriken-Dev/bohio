//! The certificate a node shows, and the way to it: the one the system says, through its proxy where it has one.

use std::io::Read as _;
use std::sync::Arc;
use std::time::Duration;

use bohio_api::guatiao::library::ProviderError;
use bohio_api::unavailable;
use coqui_syshttp::ProxyConnector;
use coqui_syshttp::stream::{Dialer, TlsStream};
use coqui_syshttp::tls::{ClientCertificates, Shown, Tls, Trust};

use crate::{Reach, refuse};

/// The most a file of authorities holds.
const PEM_LIMIT: u64 = 1024 * 1024;

/// Trust in the authorities of a PEM file.
pub(crate) fn of_file(file: &str) -> Result<Trust, ProviderError> {
    let mut pem = Vec::new();
    std::fs::File::open(file)
        .and_then(|open| open.take(PEM_LIMIT).read_to_end(&mut pem))
        .map_err(|why| refuse(&format!("{file}: {why}")))?;
    Trust::roots_from_pem(&pem).map_err(|why| refuse(&format!("{file}: {why}")))
}

pub(crate) fn dialer(limit: Duration) -> Dialer {
    Dialer::new()
        .with_connector(ProxyConnector::builder().timeout(limit).build())
        .with_handshake_timeout(limit)
}

/// Connections to a node that `trust` vouches for.
pub(crate) fn tls(trust: Trust) -> Result<Arc<Tls>, ProviderError> {
    Tls::builder()
        .trust(trust)
        .client_certificates(ClientCertificates::None)
        .build()
        .map(Arc::new)
        .map_err(|why| unavailable(&why.to_string()))
}

/// What `work` answers about the node at `reach`, within the time a request has.
async fn in_time<T>(
    reach: &Reach,
    work: impl Future<Output = Result<T, coqui_syshttp::Error>>,
) -> Result<T, ProviderError> {
    let gone = |why: &str| unavailable(&format!("{}: {why}", reach.machine()));
    tokio::time::timeout(reach.limit, work)
        .await
        .map_err(|_| gone("it did not answer in time"))?
        .map_err(|why| gone(&why.to_string()))
}

/// An encrypted connection to the node at `reach`.
pub(crate) async fn connect(reach: &Reach, tls: &Arc<Tls>) -> Result<TlsStream, ProviderError> {
    in_time(reach, reach.dialer.connect(&reach.host, reach.port, tls)).await
}

/// Connects to look at the node's certificate, and sends nothing.
pub(crate) async fn look(reach: &Reach) -> Result<Shown, ProviderError> {
    let tls = tls(reach.trust.clone())?;
    in_time(reach, reach.dialer.look(&reach.host, reach.port, &tls)).await
}
