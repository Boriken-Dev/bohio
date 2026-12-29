//! Whether a server's certificate can be trusted.
//!
//! A certificate that does not hold is not refused inside the handshake: the handshake ends, and before anything else is
//! sent the program is asked. The server has proved by then that it holds the certificate's key.

use alloc::sync::Arc;

use coqui_sslcontext::{ClientCertificates, Look, Tls, Trust};
use rustls::ClientConfig;

use crate::Error;

/// For one connection, and what it finds out about the certificate.
pub(crate) fn config(trust: &Trust) -> Result<(Arc<ClientConfig>, Look), Error> {
    Tls::builder()
        .trust(trust.clone())
        .client_certificates(ClientCertificates::None)
        .build()
        .and_then(|tls| tls.look())
        .map_err(|error| Error::Tls(error.to_string()))
}
