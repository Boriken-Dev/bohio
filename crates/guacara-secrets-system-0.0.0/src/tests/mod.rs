//! The provider's tests: the contract suite and its behaviours on an in-memory store, and the real store behind a switch.

mod behaviour;
mod double;
mod real;
mod suite;

use alloc::sync::Arc;
use core::sync::atomic::{AtomicU64, Ordering};
use std::path::PathBuf;

use crate::System;
use crate::keep::Keep;
use double::Double;

/// A provider over an in-memory store, with a lock directory of its own that is removed when this drops.
pub(super) struct Rig {
    pub(super) system: System,
    pub(super) double: Arc<Double>,
    pub(super) dir: PathBuf,
}

impl Rig {
    pub(super) fn new(listable: bool) -> Self {
        Self::serving("guacara-test", listable)
    }

    pub(super) fn serving(service: &str, listable: bool) -> Self {
        static MADE: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "guacara-system-test-{}-{}",
            std::process::id(),
            MADE.fetch_add(1, Ordering::Relaxed)
        ));
        let double = Arc::new(Double::new(listable));
        let system = System {
            keep: Keep::new(double.clone(), &dir, service),
            others: false,
        };
        Self {
            system,
            double,
            dir,
        }
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}
