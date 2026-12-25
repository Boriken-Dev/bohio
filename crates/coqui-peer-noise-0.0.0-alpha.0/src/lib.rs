#![doc = include_str!("../README.md")]
#![cfg_attr(docsrs, feature(doc_cfg))]
// The one exception is `noise::cng`, built for ARM64 Windows alone.
#![cfg_attr(not(all(windows, target_arch = "aarch64")), forbid(unsafe_code))]
#![cfg_attr(all(windows, target_arch = "aarch64"), deny(unsafe_code))]
#![warn(missing_docs)]
#![warn(missing_debug_implementations)]
#![warn(
    clippy::std_instead_of_core,
    clippy::std_instead_of_alloc,
    clippy::alloc_instead_of_core
)]

extern crate alloc;

mod error;
mod framed;
mod handshake;
mod identity;
mod noise;
mod pairing;
pub mod prelude;
mod session;
mod settings;
mod trust;

pub use coqui_builder::NonDefault;
pub use coqui_peer::{
    Established, KeyMaterial, MessageTransport, Method, PeerId, Random, TrustStore, pair,
};
pub use error::Error;
pub use framed::{CurrentReadTimeout, FramedStream, MAX_HANDSHAKE_MESSAGE};
pub use handshake::{METHOD, Noise, NoiseBuilder, NoiseHandshake, NoiseParts, PROFILE, random};
pub use identity::Identity;
pub use noise::PROTOCOL_NAME;
pub use pairing::{
    DEFAULT_FIRST_MESSAGE_TIMEOUT, JoinExchange, MAX_PAIRING_RECORD, PAIR_EXPORT_LABEL, PairDial,
    PairingHandshake, PairingMethod, PairingMethodBuilder, PairingMethodParts, PairingSession,
};
pub use session::{DEFAULT_KEY_LIMIT, Opener, Sealer, Session, record_length};
pub use settings::{NoiseSettings, PairingSettings};
pub use trust::{Admit, Trust};
