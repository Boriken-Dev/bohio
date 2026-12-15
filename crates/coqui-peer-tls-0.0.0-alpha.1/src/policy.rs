use alloc::sync::Arc;
use core::fmt;
use core::str::FromStr;

use rustls::crypto::CryptoProvider;

use crate::error::PeerError;
use crate::profiles::{CipherProfile, Crypto};
use coqui_builder::Describe;
use coqui_builder::NonDefault;
use coqui_peer::{Digest, PeerId, WaitingLimits};

/// A TLS protocol version. rustls offers 1.2 and 1.3 only: SSL 3, TLS 1.0 and 1.1 cannot be
/// offered by this crate, and asking for them is an error, never ignored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum TlsVersion {
    /// TLS 1.2, text `"1.2"`.
    V1_2,
    /// TLS 1.3, text `"1.3"`.
    V1_3,
}

impl TlsVersion {
    /// The text form: `1.2` or `1.3`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::V1_2 => "1.2",
            Self::V1_3 => "1.3",
        }
    }
}

impl fmt::Display for TlsVersion {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for TlsVersion {
    type Err = PeerError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim() {
            "1.2" => Ok(Self::V1_2),
            "1.3" => Ok(Self::V1_3),
            "1.0" | "1.1" | "ssl3" | "SSL3" => Err(PeerError::Policy(
                "TLS before 1.2 is not supported: rustls offers only TLS 1.2 and 1.3".to_owned(),
            )),
            _ => Err(PeerError::Policy(
                "unknown TLS version; supported: \"1.2\", \"1.3\"".to_owned(),
            )),
        }
    }
}

/// What a peer authenticates with: an X.509 certificate, or a raw public key (RFC 7250).
///
/// Text form: `x509`, `raw_public_key`. The choice is the whole connection's: both directions
/// use it (the server's own, and the client's when it presents an identity), negotiated with
/// the `server_certificate_type` and `client_certificate_type` extensions. A peer that holds
/// one type and meets a peer that holds the other is refused, by the side that finds out as
/// [`Refusal::CertificateType`](crate::Refusal::CertificateType); rustls offers no list of both
/// types.
///
/// With a raw public key the peer sends its `SubjectPublicKeyInfo` and nothing else: it has no
/// dates, names, issuer or chain, so [`check_validity`](Policy::check_validity) and
/// [`allow_chain_when_pinned`](Policy::allow_chain_when_pinned) have nothing to decide, trust
/// that needs a certificate ([`Trust::Roots`](crate::Trust::Roots), the CA trusts) is a
/// [`PeerError::Policy`], and a peer is pinned by the SHA-256 id of its `SubjectPublicKeyInfo`.
/// rustls verifies a raw key in TLS 1.3 only, so only TLS 1.3 is offered whatever
/// [`tls_versions`](Policy::tls_versions) lists, and a policy without it is a
/// [`PeerError::Policy`]. The cipher profiles apply as to a certificate: the key must sign with a
/// scheme the profile verifies (`cnsa-1.0` takes ECDSA P-384, `cnsa-2.0` ML-DSA-87).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum CertificateType {
    /// `x509`: a certificate, as before. The default.
    #[default]
    X509,
    /// `raw_public_key`: the key alone, RFC 7250.
    RawPublicKey,
}

impl CertificateType {
    /// The text form: `x509` or `raw_public_key`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::X509 => "x509",
            Self::RawPublicKey => "raw_public_key",
        }
    }
}

impl fmt::Display for CertificateType {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for CertificateType {
    type Err = PeerError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim() {
            "x509" => Ok(Self::X509),
            "raw_public_key" => Ok(Self::RawPublicKey),
            _ => Err(PeerError::Policy(
                "unknown certificate type; known: x509, raw_public_key".to_owned(),
            )),
        }
    }
}

/// Whether a client's `ClientHello` offers raw public keys (RFC 7250) in either direction: the
/// server certificate type it will accept, or the client certificate type it will send.
///
/// A server that serves peers of both types on one port chooses between a raw-public-key
/// configuration and an X.509 one by this, in the function it gives to
/// `asynch::accept_with` (feature `tokio`) or a rustls `Acceptor`: rustls offers one
/// certificate type per configuration, not a choice.
pub fn offers_raw_public_key(hello: &rustls::server::ClientHello<'_>) -> bool {
    use rustls::server::CertificateType as Offered;
    let raw = |types: Option<&[Offered]>| {
        types.is_some_and(|types| types.contains(&Offered::RawPublicKey))
    };
    raw(hello.server_cert_types()) || raw(hello.client_cert_types())
}

/// What a TLS configuration and a trust decision are allowed to do.
///
/// Start from [`Policy::modern`], [`Policy::intermediate`], [`Policy::legacy`] or a policy of
/// your own, then change any field. [`Default`] is intermediate (TLS 1.2 and 1.3). Nothing is
/// silently non-default: [`non_defaults`](Policy::non_defaults) lists every setting that differs from
/// the default, and the configuration builders return that list.
///
/// A policy is [`Describe`]: its keys' defaults are the intermediate preset's, so a document
/// names only what differs, and an unknown key is refused. A `coqui_builder::Partial<Policy>` is
/// filled from text and built; with the `serde` feature the policy itself is also read through any
/// serde format (it is not written).
///
/// The struct is `#[non_exhaustive]`: start from a preset and assign the fields to change.
#[derive(Debug, Clone, PartialEq, Eq, Describe)]
#[map(deny_unknown_fields)]
#[non_exhaustive]
pub struct Policy {
    /// TLS versions offered and accepted. Non-empty.
    #[map(default = base().tls_versions, as_text)]
    pub tls_versions: Vec<TlsVersion>,
    /// An allow-list of cipher suites by IANA name, for example `TLS13_AES_256_GCM_SHA384`.
    /// `None` allows every suite the cipher profiles give for [`tls_versions`](Self::tls_versions).
    /// An unknown name is an error that lists the supported ones.
    pub cipher_suites: Option<Vec<String>>,
    /// An allow-list of key-exchange groups by name, for example `X25519`; `None` allows all
    /// the cipher profiles give.
    pub kx_groups: Option<Vec<String>>,
    /// The algorithm profiles allowed; what is offered is their union, in the order of the
    /// first listed, narrowed by the versions, the provider, [`cipher_suites`](Self::cipher_suites)
    /// and [`kx_groups`](Self::kx_groups). Every preset allows `[CipherProfile::Mozilla]`. Text
    /// key `cipher_profiles`.
    #[map(default = base().cipher_profiles, as_text)]
    pub cipher_profiles: Vec<CipherProfile>,
    /// The crypto provider; `Crypto::Ring` in every preset. Text key `crypto`.
    #[map(default = base().crypto, as_text)]
    pub crypto: Crypto,
    /// What peers authenticate with: [`CertificateType::X509`] (the default in every preset) or
    /// [`CertificateType::RawPublicKey`]. Text key `certificate`.
    #[map(default = base().certificate, as_text)]
    pub certificate: CertificateType,
    /// Digests a pin may use. Pins are compared in constant time whatever their digest.
    #[map(default = base().pin_digests)]
    pub pin_digests: Vec<Digest>,
    /// Whether a pinned certificate must be inside its validity dates.
    #[map(default = base().check_validity)]
    pub check_validity: bool,
    /// Whether a pinned peer may present a chain; strict refuses one.
    #[map(default = base().allow_chain_when_pinned)]
    pub allow_chain_when_pinned: bool,
    /// Whether TLS sessions may be resumed. A resumed handshake skips the certificate
    /// verifiers, so a peer removed from the trust store or no longer pinned can reconnect
    /// on a session it already holds, and the access control list's fingerprint rules are not
    /// checked again (its address rules are). Every preset leaves it off; `non_defaults` reports it.
    #[map(default = base().allow_resumption)]
    pub allow_resumption: bool,
    /// Whether a TLS 1.2 connection must use the extended master secret (RFC 7627). Without it
    /// a TLS 1.2 session's keys and exporter are not bound to its handshake, which an attacker
    /// can use to synchronise two sessions (the triple handshake). `modern` and `intermediate`
    /// set it; `legacy` does not, for TLS 1.2 stacks older than RFC 7627. TLS 1.3 needs nothing
    /// like it.
    #[map(default = base().require_ems)]
    pub require_ems: bool,
    /// The bounds of a store-backed pin set's waiting queue: entries per source, entries in
    /// all, and how long before the same certificate from the same source is recorded again.
    /// In the text form a table: `per_source`, `total` and `rerecord` (a duration, a number of
    /// seconds in a hand-written document).
    #[map(default = base().waiting)]
    pub waiting: WaitingLimits,
    /// An ordered access control list for connecting clients, applied by every server
    /// configuration built under this policy: by address when the `ClientHello` arrives
    /// ([`Refusal::AddressDenied`](crate::Refusal::AddressDenied)) and by the client
    /// certificate's fingerprint before the trust store is consulted
    /// ([`Refusal::PeerDenied`](crate::Refusal::PeerDenied)). Its fingerprints may be written
    /// in any spelling a [`PeerId`] parses, and are made canonical where a configuration is
    /// built or a policy is read through serde; a
    /// rule naming something else, or a digest other than SHA-256, is an error there and in
    /// [`check`](Policy::check). `None` for none.
    #[cfg(feature = "acl")]
    pub acl: Option<coqui_net_acl::Acl>,
}

impl Default for Policy {
    fn default() -> Self {
        Self::intermediate()
    }
}

impl Policy {
    /// The intermediate preset, the default: TLS 1.2 and 1.3 (TLS 1.2 with ECDHE, AEAD suites
    /// and the extended master secret); pins SHA-256, SHA-384 or SHA-512; validity dates
    /// checked; no chain on a pinned path; no session resumption; waiting queues capped.
    ///
    /// Two peers that both allow TLS 1.3 negotiate it, and the TLS 1.3 downgrade protection
    /// keeps an attacker from forcing 1.2 between them; allowing 1.2 only admits peers that
    /// cannot speak 1.3.
    pub fn intermediate() -> Self {
        Self {
            tls_versions: vec![TlsVersion::V1_2, TlsVersion::V1_3],
            cipher_suites: None,
            kx_groups: None,
            cipher_profiles: vec![CipherProfile::Mozilla],
            crypto: Crypto::Ring,
            certificate: CertificateType::X509,
            pin_digests: vec![Digest::Sha256, Digest::Sha384, Digest::Sha512],
            check_validity: true,
            allow_chain_when_pinned: false,
            allow_resumption: false,
            require_ems: true,
            waiting: WaitingLimits::default(),
            #[cfg(feature = "acl")]
            acl: None,
        }
    }

    /// The modern preset: intermediate with TLS 1.3 only. A choice, never required: it
    /// refuses peers that speak only TLS 1.2, and keeps client certificates from passive
    /// observers when such peers would otherwise be served (TLS 1.2 sends the client's
    /// certificate unencrypted).
    pub fn modern() -> Self {
        Self {
            tls_versions: vec![TlsVersion::V1_3],
            ..Self::intermediate()
        }
    }

    /// The legacy preset: intermediate, and SHA-1 pins and TLS 1.2 without the extended master
    /// secret accepted, for interoperability with old peers only. A peer that cannot take a
    /// TLS 1.3 `ClientHello` at all is served by setting `tls_versions` to TLS 1.2 alone.
    pub fn legacy() -> Self {
        let mut policy = Self::intermediate();
        policy.pin_digests.push(Digest::Sha1);
        policy.require_ems = false;
        policy
    }

    /// The built-in preset called `name`: `modern`, `intermediate` or `legacy`.
    ///
    /// # Errors
    ///
    /// [`PeerError::Policy`] for any other name.
    pub fn preset(name: &str) -> Result<Self, PeerError> {
        match name.trim() {
            "modern" => Ok(Self::modern()),
            "intermediate" => Ok(Self::intermediate()),
            "legacy" => Ok(Self::legacy()),
            _ => Err(PeerError::Policy(
                "unknown profile; built in: modern, intermediate, legacy".to_owned(),
            )),
        }
    }
}

fn list<T: fmt::Display>(items: &[T]) -> String {
    items
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(",")
}

impl Policy {
    /// Every setting that differs from the default (intermediate) preset, as plain data named by
    /// its key (`waiting.per_source`, `tls_versions`). Empty for `intermediate`; `modern` reports
    /// `tls_versions` and `legacy` reports `pin_digests` and `require_ems`. A value prints as its
    /// type and text (`bool(true)`, `[TlsVersion(1.3)]`). With the `acl` feature, a list present is
    /// one entry, `acl`; `coqui_builder::non_defaults` over the list reports its own settings.
    pub fn non_defaults(&self) -> Vec<NonDefault> {
        coqui_builder::non_defaults(self)
    }

    /// As [`non_defaults`](Self::non_defaults), against `baseline` instead of the defaults, for a
    /// consumer whose own baseline differs from them (`non_defaults_against(&Policy::modern())`
    /// reports TLS 1.2).
    pub fn non_defaults_against(&self, baseline: &Self) -> Vec<NonDefault> {
        coqui_builder::differences(&Policy::description(), self, Some(baseline))
            .findings()
            .iter()
            .map(NonDefault::from)
            .collect()
    }

    /// Whether the access control list admits, by address, a client from `source` to `local`
    /// that will present a certificate: a rule naming a fingerprint defers to the handshake.
    /// Without a list, every address is admitted. For a host that refuses a connection before
    /// its handshake, such as a quinn `Incoming`.
    ///
    /// # Errors
    ///
    /// [`Refusal::AddressDenied`](crate::Refusal::AddressDenied) with the deciding rule.
    #[cfg(feature = "acl")]
    pub fn admits_address(
        &self,
        source: core::net::SocketAddr,
        local: core::net::SocketAddr,
    ) -> Result<(), crate::Refusal> {
        match &self.acl {
            Some(acl) => crate::gate::decide_address(acl, source, local, true),
            None => Ok(()),
        }
    }

    /// [`admits_address`](Policy::admits_address) for a client that proves no identity at the
    /// TLS layer: rules naming a fingerprint cannot match it.
    ///
    /// # Errors
    ///
    /// [`Refusal::AddressDenied`](crate::Refusal::AddressDenied) with the deciding rule.
    #[cfg(feature = "acl")]
    pub fn admits_anonymous(
        &self,
        source: core::net::SocketAddr,
        local: core::net::SocketAddr,
    ) -> Result<(), crate::Refusal> {
        match &self.acl {
            Some(acl) => crate::gate::decide_address(acl, source, local, false),
            None => Ok(()),
        }
    }

    /// Reads a pin's text with [`pin_digests`](Self::pin_digests) as the digests it may be made
    /// with, so a policy that lists `md5` reads an MD5 fingerprint and one that does not refuses it.
    ///
    /// # Errors
    ///
    /// [`PeerError::InvalidId`] for text that is no peer id, [`PeerError::DigestNotAllowed`] for
    /// a digest outside the list.
    pub fn parse_pin(&self, text: &str) -> Result<PeerId, PeerError> {
        Ok(PeerId::parse_allowing(text, &self.pin_digests)?)
    }

    /// Whether this policy lets a pin use the digest of `fingerprint`.
    ///
    /// # Errors
    ///
    /// [`PeerError::Policy`] naming the digest and the allowed ones.
    pub fn check_pin(&self, fingerprint: &PeerId) -> Result<(), PeerError> {
        if self.pin_digests.contains(&fingerprint.digest()) {
            return Ok(());
        }
        Err(PeerError::Policy(format!(
            "a {} pin is not allowed by this policy; allowed digests: {}",
            fingerprint.digest(),
            list(&self.pin_digests)
        )))
    }

    /// Checks this policy as building a configuration under it does, without building one:
    /// its versions, cipher profiles, cipher suites and key-exchange groups against the crypto
    /// provider and this build, and, with the `acl` feature, that every fingerprint of its
    /// access control list is a SHA-256 peer id. A host that builds its configurations later
    /// (one per connection) checks the policy it read with this.
    ///
    /// # Errors
    ///
    /// [`PeerError::Policy`] naming the first setting that fails, as a configuration builder
    /// would report it.
    pub fn check(&self) -> Result<(), PeerError> {
        crate::profiles::select(self)?;
        #[cfg(feature = "acl")]
        if let Some(acl) = &self.acl {
            crate::gate::canonical(acl)?;
        }
        Ok(())
    }

    /// The provider, versions and FIPS requirement to build a configuration with.
    pub(crate) fn selection(&self) -> Result<crate::profiles::Selection, PeerError> {
        crate::profiles::select(self)
    }

    /// The crypto provider ([`crypto`](Self::crypto)) narrowed to what this policy offers: the
    /// union of its [`cipher_profiles`](Self::cipher_profiles), its versions, and its
    /// [`cipher_suites`](Self::cipher_suites) and [`kx_groups`](Self::kx_groups) when set.
    ///
    /// # Errors
    ///
    /// [`PeerError::Policy`] for an unknown suite or group name (listing the supported ones), a
    /// provider or profile this build lacks, or when no suite or no group is left.
    pub fn crypto_provider(&self) -> Result<Arc<CryptoProvider>, PeerError> {
        Ok(self.selection()?.provider)
    }

    /// The cipher suite IANA names the provider this policy selects can offer, for choosing
    /// [`cipher_suites`](Self::cipher_suites) from.
    ///
    /// # Errors
    ///
    /// [`PeerError::Policy`] when this build lacks that provider.
    pub fn supported_cipher_suites(&self) -> Result<Vec<String>, PeerError> {
        Ok(crate::profiles::supported(self)?.0)
    }

    /// The key-exchange group names the provider this policy selects can offer, for choosing
    /// [`kx_groups`](Self::kx_groups) from.
    ///
    /// # Errors
    ///
    /// [`PeerError::Policy`] when this build lacks that provider.
    pub fn supported_kx_groups(&self) -> Result<Vec<String>, PeerError> {
        Ok(crate::profiles::supported(self)?.1)
    }
}

/// The preset every field of a document defaults to.
fn base() -> Policy {
    Policy::intermediate()
}

#[cfg(feature = "serde")]
mod text {
    use coqui_builder::Partial;
    use serde::de::Error as _;
    use serde::{Deserialize, Deserializer};

    use super::{Policy, base};

    impl Policy {
        /// Reads a policy document over `base` instead of the intermediate preset: the keys it
        /// names replace the base's (a table such as `waiting` key by key, a list whole), and the
        /// rest are kept. A consumer with its own default profile reads its configuration with
        /// this.
        ///
        /// # Errors
        ///
        /// The deserializer's error for an unknown key or a value of the wrong type or form, and,
        /// with the `acl` feature, for a rule whose fingerprint is not a SHA-256 peer id; the
        /// list's fingerprints are made canonical.
        pub fn deserialize_over<'de, D: Deserializer<'de>>(
            base: Policy,
            deserializer: D,
        ) -> Result<Policy, D::Error> {
            let mut partial = Partial::from(base);
            partial.overlay(Partial::<Policy>::deserialize(deserializer)?);
            #[cfg_attr(not(feature = "acl"), expect(unused_mut))]
            let mut policy = partial.build().map_err(D::Error::custom)?;
            #[cfg(feature = "acl")]
            if let Some(acl) = &policy.acl {
                policy.acl = Some(crate::gate::canonical(acl).map_err(D::Error::custom)?);
            }
            Ok(policy)
        }
    }

    impl<'de> Deserialize<'de> for Policy {
        /// Reads the document over the intermediate preset.
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            Policy::deserialize_over(base(), deserializer)
        }
    }
}
