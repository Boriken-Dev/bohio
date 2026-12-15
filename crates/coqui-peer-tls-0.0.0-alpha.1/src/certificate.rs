use core::net::SocketAddr;

use coqui_peer::{KeyMaterial, PeerId, TrustStore};

use crate::error::PeerError;
use crate::policy::CertificateType;

/// The method name under which certificates and raw public keys are kept in a [`TrustStore`].
pub const METHOD: &str = "tls";

/// The PEM label of a certificate in the store.
const CERTIFICATE_LABEL: &str = "CERTIFICATE";

/// The PEM label of a raw public key in the store.
const PUBLIC_KEY_LABEL: &str = "PUBLIC KEY";

/// A DER-encoded certificate as the trust store's key material: method `tls`, PEM label
/// `CERTIFICATE`.
///
/// # Errors
///
/// [`PeerError::Certificate`] when `der` is empty or larger than the store holds.
pub fn certificate_key(der: &[u8]) -> Result<KeyMaterial, PeerError> {
    KeyMaterial::new(METHOD, CERTIFICATE_LABEL, der).map_err(|_| PeerError::Certificate)
}

/// A DER-encoded `SubjectPublicKeyInfo` (a raw public key, RFC 7250) as the trust store's key
/// material: method `tls`, PEM label `PUBLIC KEY`. Its id is the SHA-256 of the `SubjectPublicKeyInfo`.
///
/// # Errors
///
/// [`PeerError::Certificate`] when `spki` is empty or larger than the store holds.
pub fn public_key_key(spki: &[u8]) -> Result<KeyMaterial, PeerError> {
    KeyMaterial::new(METHOD, PUBLIC_KEY_LABEL, spki).map_err(|_| PeerError::Certificate)
}

/// The key material of what a peer presented, as the policy's certificate type says.
pub(crate) fn key_for(kind: CertificateType, der: &[u8]) -> Result<KeyMaterial, PeerError> {
    match kind {
        CertificateType::RawPublicKey => public_key_key(der),
        CertificateType::X509 => certificate_key(der),
    }
}

/// The key material of what a connection's peer presented, told by its shape: a handshake
/// that finished knows no more than the bytes.
pub(crate) fn key_of_presented(der: &[u8]) -> Result<KeyMaterial, PeerError> {
    if crate::x509::is_public_key_info(der) {
        public_key_key(der)
    } else {
        certificate_key(der)
    }
}

/// The PEM label a stored key of `kind` has.
pub(crate) fn label_of(kind: CertificateType) -> &'static str {
    match kind {
        CertificateType::RawPublicKey => PUBLIC_KEY_LABEL,
        CertificateType::X509 => CERTIFICATE_LABEL,
    }
}

/// Certificate-shaped access to a [`TrustStore`].
pub trait TrustStoreExt {
    /// Accepts a certificate directly, without it having waited.
    ///
    /// # Errors
    ///
    /// [`PeerError::Certificate`] when `der` is too large, [`PeerError::AlreadyAccepted`],
    /// [`PeerError::Io`] on write failure.
    fn accept_certificate(&self, der: &[u8]) -> Result<PeerId, PeerError>;

    /// Records a turned-away peer's certificate as waiting. Call it only after the peer
    /// proved it holds the certificate's key, as the verifiers of this crate do.
    fn record_waiting_certificate(&self, der: &[u8], source: Option<SocketAddr>);

    /// Accepts a raw public key (a DER `SubjectPublicKeyInfo`) directly, without it having
    /// waited.
    ///
    /// # Errors
    ///
    /// As [`accept_certificate`](Self::accept_certificate).
    fn accept_public_key(&self, spki: &[u8]) -> Result<PeerId, PeerError>;

    /// Records a turned-away peer's raw public key as waiting. Call it only after the peer
    /// proved it holds the key, as the verifiers of this crate do.
    fn record_waiting_public_key(&self, spki: &[u8], source: Option<SocketAddr>);
}

impl TrustStoreExt for TrustStore {
    fn accept_certificate(&self, der: &[u8]) -> Result<PeerId, PeerError> {
        Ok(self.accept_key(&certificate_key(der)?)?)
    }

    fn record_waiting_certificate(&self, der: &[u8], source: Option<SocketAddr>) {
        if let Ok(key) = certificate_key(der) {
            self.record_waiting(&key, source);
        }
    }

    fn accept_public_key(&self, spki: &[u8]) -> Result<PeerId, PeerError> {
        Ok(self.accept_key(&public_key_key(spki)?)?)
    }

    fn record_waiting_public_key(&self, spki: &[u8], source: Option<SocketAddr>) {
        if let Ok(key) = public_key_key(spki) {
            self.record_waiting(&key, source);
        }
    }
}
