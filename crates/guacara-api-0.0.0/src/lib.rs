#![doc = include_str!("../README.md")]
#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(docsrs, feature(doc_cfg))]

extern crate alloc;
// The suite starts threads to race two writers.
#[cfg(feature = "testing")]
extern crate std;

pub mod answer;
pub mod error;
pub mod hold;
pub mod kept;
pub mod kinds;
pub mod model;
pub mod question;
pub mod reference;
mod setting;
#[cfg(feature = "testing")]
#[cfg_attr(docsrs, doc(cfg(feature = "testing")))]
pub mod testing;

pub use guatiao;

pub use answer::Answer;
pub use hold::{
    Held, HoldAct, HoldPurpose, Holder, Holding, Holds, Known, News, Watched, Watching,
};
pub use kinds::{Host, SecretProvider};
pub use model::{
    Acted, Acting, ActionInfo, Caller, Carried, Carry, EnvVar, Fetch, Fetched, Field, FieldInfo,
    Filed, Filing, Header, ItemInfo, Listed, Listing, Lock, LockState, Locking, Looked, Looking,
    Outcome, Place, PlaceInfo, Placed, Placing, ProviderInfo, Ran, Read, Reading, Removing, Run,
    Signed, Signing, Stating, Unlocked, Unlocking, VaultInfo, Vaulted, Vaulting, Writing, Written,
};
pub use reference::{Reference, ReferenceError};
pub use setting::SettingUse;

/// The prefix of every kind's name.
pub const PREFIX: &str = "guacara";

/// Every kind, for `guatiao::library::kind::kind_document`: the description other languages' kinds are generated
/// from (`include/guacara.kinds.json`).
pub const KINDS: &[guatiao::library::kind::Describe] = &[
    <dyn SecretProvider as guatiao::library::Kind>::describe,
    <dyn Host as guatiao::library::Kind>::describe,
];
