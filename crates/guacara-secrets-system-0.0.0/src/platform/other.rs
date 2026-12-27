//! Windows, the macOS Keychain and systems with no store this provider knows.
//!
//! Credential Manager is never locked for a person who is logged on. The Keychain and the crates that open it offer
//! no way to read its lock that cannot show the system's own prompt, so nothing is asked and what is not known is
//! said so.

use core::time::Duration;

use crate::vault::{Fault, Requested, Standing};

/// What this system keeps between calls: nothing.
#[derive(Debug, Default)]
pub(crate) struct Native;

impl Native {
    pub(crate) fn new() -> Self {
        Self
    }

    /// Runs `work` and answers its result; the limit matters only where a call can wait on a bus.
    pub(crate) fn limited<T: Send + 'static>(
        &self,
        limit: Duration,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, Fault> {
        let _ = limit;
        Ok(work())
    }

    /// Whether a call to the store may go ahead: always, here.
    pub(crate) fn before_call(&self) -> Result<(), Fault> {
        Ok(())
    }

    pub(crate) fn is_locked(&self) -> Result<Standing, Fault> {
        Ok(if cfg!(windows) {
            Standing::Open
        } else {
            Standing::Unknown
        })
    }

    pub(crate) fn request_unlock(&self) -> Result<Requested, Fault> {
        Ok(if cfg!(windows) {
            Requested::Open
        } else {
            Requested::ByUse
        })
    }
}
