//! The sealed file where the host keeps it: taken from it as a call begins, and given back when the call wrote it.

use std::io;
use std::sync::{Mutex, MutexGuard, PoisonError};

use guacara_api::error::internal;
use guacara_api::guatiao::library::ProviderError;
use guacara_api::guatiao::{FromValue, Value};
use guacara_api::{Filed, Filing, Host};
use guacara_sealed::Kept;

/// The file for the length of a call. Its bytes are as sealed as on a disk.
#[derive(Default)]
pub(crate) struct Lent(Mutex<Held>);

#[derive(Default)]
struct Held {
    bytes: Option<Vec<u8>>,
    written: bool,
}

impl core::fmt::Debug for Lent {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Lent")
    }
}

fn file(host: &dyn Host, filing: Filing) -> Result<Filed, ProviderError> {
    let answer: Value = host.file(filing)?;
    Filed::from_value(&answer)
        .map_err(|_| internal("the host's answer about a file could not be read"))
}

impl Lent {
    fn held(&self) -> MutexGuard<'_, Held> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn is_there(&self) -> bool {
        self.held().bytes.is_some()
    }

    /// Takes the file `name` from `host`.
    pub fn take(&self, name: &str, host: &dyn Host) -> Result<(), ProviderError> {
        let filed = file(host, Filing::read(name))?;
        *self.held() = Held {
            bytes: filed.content.map(|bytes| bytes.expose().as_ref().to_vec()),
            written: false,
        };
        Ok(())
    }

    /// Gives the file back to `host` when it was written since [`Lent::take`].
    pub fn give(&self, name: &str, host: &dyn Host) -> Result<(), ProviderError> {
        let held = core::mem::take(&mut *self.held());
        if let (true, Some(bytes)) = (held.written, held.bytes) {
            file(host, Filing::write(name, &bytes))?;
        }
        Ok(())
    }
}

impl Kept for Lent {
    fn read(&self) -> io::Result<Option<Vec<u8>>> {
        Ok(self.held().bytes.clone())
    }

    fn replace(&self, bytes: &[u8]) -> io::Result<()> {
        *self.held() = Held {
            bytes: Some(bytes.to_vec()),
            written: true,
        };
        Ok(())
    }
}
