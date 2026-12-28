//! The operating system's own judgement of a server's certificate.

use alloc::format;
use alloc::sync::Arc;
use alloc::vec::Vec;
use std::sync::{Mutex, PoisonError};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use rustls_platform_verifier::Verifier;

/// The platform's verifier, started when the first certificate is to be judged: a system without a
/// certificate store can still make a client, for connections that need none.
#[derive(Debug)]
pub(crate) struct SystemVerifier {
    provider: Arc<CryptoProvider>,
    started: Mutex<Option<Arc<Verifier>>>,
}

impl SystemVerifier {
    pub(crate) fn new(provider: Arc<CryptoProvider>) -> Self {
        Self {
            provider,
            started: Mutex::new(None),
        }
    }

    /// One that did not start is tried again for the next certificate.
    fn started(&self) -> Result<Arc<Verifier>, rustls::Error> {
        let mut started = self.started.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(started) = &*started {
            return Ok(Arc::clone(started));
        }
        let verifier = Verifier::new(Arc::clone(&self.provider)).map_err(|error| {
            rustls::Error::General(format!(
                "the system's certificate store cannot be used: {error}"
            ))
        })?;
        Ok(Arc::clone(started.insert(Arc::new(verifier))))
    }
}

impl ServerCertVerifier for SystemVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        self.started()?.verify_server_cert(
            end_entity,
            intermediates,
            server_name,
            ocsp_response,
            now,
        )
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let algorithms = &self.provider.signature_verification_algorithms;
        verify_tls12_signature(message, cert, dss, algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let algorithms = &self.provider.signature_verification_algorithms;
        verify_tls13_signature(message, cert, dss, algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

#[cfg(all(test, unix, not(target_vendor = "apple"), not(target_os = "android")))]
mod tests {
    use alloc::string::{String, ToString};
    use std::process::Command;

    use super::*;

    const CHILD: &str = "COQUI_SSLCONTEXT_TEST_WITHOUT_A_STORE";

    /// In a process of its own, since the store's place is read from the environment.
    #[test]
    fn without_a_certificate_store_a_client_is_made_and_no_server_is_trusted() {
        if std::env::var_os(CHILD).is_none() {
            let name = "system::tests::without_a_certificate_store_a_client_is_made_and_no_server_is_trusted";
            let child = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", name])
                .env(CHILD, "1")
                .env("SSL_CERT_FILE", "/nonexistent/roots.pem")
                .env("SSL_CERT_DIR", "/nonexistent")
                .output()
                .unwrap();
            let said = String::from_utf8_lossy(&child.stdout);
            assert!(child.status.success(), "{said}");
            assert!(said.contains("1 passed"), "{said}");
            return;
        }
        crate::Tls::builder().build().unwrap();
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let refused = SystemVerifier::new(provider)
            .verify_server_cert(
                &CertificateDer::from_slice(&[0x30, 0]),
                &[],
                &ServerName::try_from("desk.example").unwrap(),
                &[],
                UnixTime::now(),
            )
            .unwrap_err();
        assert!(
            refused
                .to_string()
                .contains("the system's certificate store cannot be used"),
            "{refused}"
        );
    }
}
