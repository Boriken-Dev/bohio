//! A look at a server's certificate: what is wrong with it, for a person to decide.

use alloc::string::ToString;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;
use std::sync::{Mutex, PoisonError};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{WebPkiSupportedAlgorithms, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{CertificateError, DigitallySignedStruct, SignatureScheme};

use crate::error::Reason;

/// Why a certificate is not trusted. Its `Display` finishes a sentence about the certificate.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Problem {
    /// Nobody who is trusted vouches for it: a self-signed one, or one of an unknown authority.
    UnknownIssuer,
    /// It has expired.
    Expired,
    /// It is not valid yet.
    NotValidYet,
    /// It was issued to another name.
    WrongName,
    /// Its authority took it back.
    Revoked,
    /// Anything else, as the verifier says it.
    Other(Reason),
}

impl fmt::Display for Problem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::UnknownIssuer => "no known authority vouches for it",
            Self::Expired => "it has expired",
            Self::NotValidYet => "it is not valid yet",
            Self::WrongName => "it was issued to another name",
            Self::Revoked => "it was revoked",
            Self::Other(reason) => return reason.fmt(formatter),
        })
    }
}

impl From<&rustls::Error> for Problem {
    fn from(error: &rustls::Error) -> Self {
        let rustls::Error::InvalidCertificate(error) = error else {
            return Self::Other(Reason::new(error.to_string()));
        };
        match error {
            CertificateError::UnknownIssuer => Self::UnknownIssuer,
            CertificateError::Expired | CertificateError::ExpiredContext { .. } => Self::Expired,
            CertificateError::NotValidYet | CertificateError::NotValidYetContext { .. } => {
                Self::NotValidYet
            }
            CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. } => {
                Self::WrongName
            }
            CertificateError::Revoked => Self::Revoked,
            other => Self::Other(Reason::new(other.to_string())),
        }
    }
}

/// The certificate a server showed, and proved to hold the key of.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Shown {
    /// The server's own certificate, in DER. [`Trust::Certificate`](crate::Trust::Certificate)
    /// takes it for the connections that follow.
    pub certificate: CertificateDer<'static>,
    /// Why it is not trusted; `None` when it is.
    pub problem: Option<Problem>,
}

/// What one connection of [`Tls::look`](crate::Tls::look) found.
#[derive(Clone, Default)]
pub struct Look(Arc<Mutex<Option<Shown>>>);

impl Look {
    /// The server's certificate; `None` until the handshake has ended.
    pub fn shown(&self) -> Option<Shown> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl fmt::Debug for Look {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Look")
            .field("shown", &self.shown().map(|shown| shown.problem))
            .finish()
    }
}

/// Lets every certificate through and notes what `inner` has against it. That the server holds the
/// certificate's key is checked, whatever `inner` does.
#[derive(Debug)]
pub(crate) struct LookingVerifier {
    pub(crate) inner: Arc<dyn ServerCertVerifier>,
    pub(crate) look: Look,
    pub(crate) algorithms: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for LookingVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let verified = self.inner.verify_server_cert(
            end_entity,
            intermediates,
            server_name,
            ocsp_response,
            now,
        );
        *self.look.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(Shown {
            certificate: end_entity.clone().into_owned(),
            problem: verified.err().map(|error| Problem::from(&error)),
        });
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, cert, dss, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, dss, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

/// Accepts one certificate, whatever its name and dates say: the verifier of
/// [`Trust::Certificate`](crate::Trust::Certificate).
#[derive(Debug)]
pub(crate) struct ExactVerifier {
    pub(crate) certificate: CertificateDer<'static>,
    pub(crate) algorithms: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for ExactVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if self.certificate == *end_entity {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General(
                "the server showed another certificate than the trusted one".to_string(),
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, cert, dss, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, dss, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}
