#![doc = include_str!("../README.md")]
#![cfg_attr(docsrs, feature(doc_cfg))]
#![forbid(unsafe_code)]
#![warn(missing_docs)]
#![warn(missing_debug_implementations)]
#![warn(
    clippy::std_instead_of_core,
    clippy::std_instead_of_alloc,
    clippy::alloc_instead_of_core
)]

extern crate alloc;

#[cfg(feature = "tokio")]
pub mod asynch;
#[cfg(feature = "ca")]
mod ca;
mod certificate;
mod config;
mod connection;
mod error;
#[cfg(feature = "fields")]
mod fields;
#[cfg(feature = "acl")]
mod gate;
mod handshake;
mod identity;
mod linger;
mod pairing;
mod policy;
pub mod prelude;
mod profiles;
mod roots;
mod settings;
mod source;
mod stream;
mod trust;
mod x509;

pub use certificate::{METHOD, TrustStoreExt, certificate_key, public_key_key};
pub use config::{
    Built, ClientAuth, ClientBuilder, ClientParts, ServerAuth, ServerBuilder, ServerParts,
    crypto_provider,
};
pub use connection::{ConnectionConfig, ServerConfigs};
pub use coqui_builder::NonDefault;
#[cfg(feature = "acl")]
pub use coqui_net_acl as acl;
pub use coqui_peer::pair;
pub use coqui_peer::{
    Clock, Digest, Invitation, InvitationOptions, KeyMaterial, PeerId, Random, ReadTimeout,
    RotationEvent, RotationOptions, TrustStore, WaitingEntry, WaitingLimits, WriteTimeout,
};
pub use error::{PeerError, Refusal};
#[cfg(feature = "fields")]
pub use fields::{CertificateFields, Name, San};
pub use handshake::{Tls, TlsHandshake};
pub use identity::{Identity, PeerIdentity};
#[cfg(feature = "generate")]
pub use identity::{IdentityBuilder, KeyAlgorithm};
pub use linger::{Linger, linger};
pub use pairing::{
    EXPORTER_LABEL, PAIR_ALPN, PairConfig, PairDial, ResponderTrust, announce, announce_as,
    pair_accept, pair_client_config, pair_dial, pair_server_config, random, receive_announcement,
};
pub use policy::{CertificateType, Policy, TlsVersion, offers_raw_public_key};
pub use profiles::{CipherProfile, Crypto};
pub use roots::Roots;
pub use settings::{Alpn, TlsSettings};
pub use source::with_addresses;
pub use stream::{
    Addressed, PeerAddr, Refused, SERVER_NAME, accept, accept_or_return, default_server_name, dial,
    dial_named,
};
#[cfg(feature = "ca")]
pub use trust::CaPolicy;
pub use trust::{PeerClientVerifier, PeerClientVerifierBuilder, PeerServerVerifier, Pins, Trust};
