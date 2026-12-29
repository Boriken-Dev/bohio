//! Transport-level TLS for `wss://`: the three trust modes and the
//! rustls wiring behind them.
//!
//! This is ordinary transport TLS, exactly as a browser's `wss://` does
//! it. A serial byte stream has no security negotiation of its own, so
//! unlike an RFB connection there is no second, protocol-level TLS layer
//! to confuse this with.
//!
//! # rustls with the `ring` provider, and why the provider is named
//!
//! `tungstenite`'s own rustls dependency ships **no** crypto provider, so
//! one must be selected explicitly or every TLS connection panics at the
//! first handshake with "no process-level CryptoProvider available". That
//! is a runtime panic, not a build error, which is why it is worth
//! stating here rather than leaving to the manifest.
//!
//! `ring` rather than `aws-lc-rs`: on `aarch64-pc-windows-msvc` both of
//! rustls's built-in providers need clang/clang-cl, and `aws-lc-rs`
//! additionally wants NASM. This crate names `ring` directly rather than
//! exposing the choice as a feature, because it is a transport detail of
//! a WebSocket client rather than a decision its consumers can act on.

use std::io;
use std::sync::Arc;

use rustls::client::WebPkiServerVerifier;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, RootCertStore, SignatureScheme};

/// How a `wss://` connection decides whether to trust the certificate it
/// is shown.
///
/// The default is [`TrustMode::System`], and nothing here ever changes
/// that on its own: a connection that fails verification under `System`
/// is an error the caller sees, never a silent retry under a weaker mode.
#[derive(Clone, Debug)]
pub enum TrustMode {
    /// Verify against webpki-roots' bundled public trust store. The right
    /// choice for an endpoint behind a real CA.
    System,
    /// Verify normally, but against a caller-supplied CA bundle. This is
    /// the right answer for an appliance with a stable self-signed
    /// certificate -- Proxmox chief among them: a user who has fetched
    /// that certificate once can pin it properly instead of disabling
    /// verification outright.
    CustomCa(Vec<u8>),
    /// Accept any certificate. Must be chosen explicitly; never a
    /// fallback from a failed verification. Announced on stderr whenever
    /// it is actually used, on the principle that a control which can be
    /// silently switched off gets silently forgotten.
    Insecure,
}

/// Parses the conventional `tls-verify`/`tls-ca` option pair into a
/// [`TrustMode`].
///
/// `custom-ca` reads the PEM file immediately, at parse time, so a
/// typo'd or unreadable path fails with a clear reason up front instead
/// of surfacing as an obscure verifier-construction error mid-connect.
///
/// A missing path under `custom-ca` is an **error, never a silent fall
/// back to `System`**: falling back would quietly re-enable verification
/// against the very store the user was trying to replace.
pub fn parse_trust_mode(verify: Option<&str>, ca: Option<&str>) -> Result<TrustMode, String> {
    match verify.map(str::to_ascii_lowercase).as_deref() {
        None | Some("") | Some("system") => Ok(TrustMode::System),
        Some("insecure") => Ok(TrustMode::Insecure),
        Some("custom-ca") => {
            let path = ca.filter(|p| !p.is_empty()).ok_or_else(|| {
                "tls-verify=custom-ca requires tls-ca to name a CA certificate file".to_string()
            })?;
            let pem =
                std::fs::read(path).map_err(|e| format!("tls-ca: could not read {path}: {e}"))?;
            Ok(TrustMode::CustomCa(pem))
        }
        Some(other) => Err(format!(
            "tls-verify: unknown value {other:?} (expected system, custom-ca or insecure)"
        )),
    }
}

/// [`TrustMode::Insecure`]'s verifier: accepts every chain without
/// checking it against any root store.
#[derive(Debug)]
struct InsecureVerifier {
    supported: rustls::crypto::WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for InsecureVerifier {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.supported)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.supported)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.supported.supported_schemes()
    }
}

/// Builds the rustls client configuration for one trust mode.
///
/// `who` names the calling crate in the [`TrustMode::Insecure`] warning,
/// so the line a user sees says which component disabled verification
/// rather than naming this library, which they may not know they have.
pub(crate) fn client_config(mode: &TrustMode, who: &str) -> io::Result<Arc<rustls::ClientConfig>> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());

    let verifier: Arc<dyn ServerCertVerifier> = match mode {
        TrustMode::System | TrustMode::CustomCa(_) => {
            let mut roots = RootCertStore::empty();
            match mode {
                TrustMode::CustomCa(pem) => {
                    let (added, ignored) = roots.add_parsable_certificates(
                        rustls_pemfile::certs(&mut &pem[..]).filter_map(Result::ok),
                    );
                    if added == 0 {
                        return Err(io::Error::other(format!(
                            "tls-ca: no usable certificate found ({ignored} entries ignored)"
                        )));
                    }
                }
                _ => roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned()),
            }
            WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider.clone())
                .build()
                .map_err(|e| io::Error::other(format!("could not build the TLS verifier: {e}")))?
        }
        TrustMode::Insecure => {
            // Announced where the mode takes effect, not merely where the
            // option was parsed, so it appears exactly once per connection
            // attempt on the stderr a frontend already captures.
            eprintln!(
                "{who}: TLS certificate verification is DISABLED for this \
                 connection (tls-verify=insecure). Any server, including an \
                 impersonator, will be accepted."
            );
            Arc::new(InsecureVerifier {
                supported: provider.signature_verification_algorithms,
            })
        }
    };

    let mut config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| io::Error::other(format!("could not select TLS protocol versions: {e}")))?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    // No ALPN offered: the upgrade is plain HTTP/1.1, and offering h2
    // buys nothing a WebSocket upgrade could use.
    config.alpn_protocols.clear();
    Ok(Arc::new(config))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trust_mode_parses_the_three_documented_values() {
        assert!(matches!(
            parse_trust_mode(None, None),
            Ok(TrustMode::System)
        ));
        assert!(matches!(
            parse_trust_mode(Some(""), None),
            Ok(TrustMode::System)
        ));
        assert!(matches!(
            parse_trust_mode(Some("SYSTEM"), None),
            Ok(TrustMode::System)
        ));
        assert!(matches!(
            parse_trust_mode(Some("insecure"), None),
            Ok(TrustMode::Insecure)
        ));
        // custom-ca without a path is an error, not a silent fall back to
        // System -- falling back would quietly re-enable verification
        // against a store the user was trying to replace.
        assert!(parse_trust_mode(Some("custom-ca"), None).is_err());
        assert!(parse_trust_mode(Some("nonsense"), None).is_err());
    }

    #[test]
    fn custom_ca_reads_the_pem_at_parse_time() {
        let dir = std::env::temp_dir().join("batey-serial-ws-tls-test");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("ca.pem");
        std::fs::write(&path, b"pretend certificate bytes").unwrap();
        match parse_trust_mode(Some("custom-ca"), Some(path.to_str().unwrap())) {
            Ok(TrustMode::CustomCa(bytes)) => assert_eq!(&bytes, b"pretend certificate bytes"),
            other => panic!("expected CustomCa with the file's bytes, got {other:?}"),
        }
        // An unreadable path fails here, at parse time, rather than later
        // inside verifier construction.
        assert!(parse_trust_mode(Some("custom-ca"), Some("no/such/file.pem")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
