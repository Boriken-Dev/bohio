#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]
#![cfg_attr(docsrs, feature(doc_cfg))]

mod crypto;
mod error;
mod file;
mod format;
mod sealed;

#[cfg(test)]
mod tests;

pub use error::Error;
pub use format::{Cost, MAX_LABEL, MAX_PAYLOAD, MAX_SLOTS, MAX_UNLOCK_WORK};
pub use sealed::{
    CEILING, DEFAULT_COST, DEFAULT_LOCK_TIMEOUT, FLOOR, Locked, NewSlot, Plaintext, Sealed,
    SlotInfo, SlotKind, create, create_within, open,
};
