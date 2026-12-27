//! The window the system shows to open its store: asked for on a thread of its own, which waits for the person, while
//! the caller waits only until the request is made.

use alloc::sync::Arc;
use core::cell::Cell;
use core::sync::atomic::{AtomicBool, Ordering};
use core::time::Duration;
use std::sync::mpsc::{self, RecvTimeoutError};

use crate::vault::{Fault, Requested};

/// How long a caller waits for the request to be made. Past it the thread goes on alone.
const MADE_LIMIT: Duration = Duration::from_secs(5);

/// The window of one instance: whether it is up, and whether the last one was closed without opening the store.
#[derive(Debug, Default)]
pub(crate) struct Window {
    up: AtomicBool,
    dismissed: AtomicBool,
}

enum Told {
    Made,
    Ended { opened: bool },
}

/// What the thread that asks tells its caller by.
pub(crate) struct Asking {
    tell: mpsc::Sender<Told>,
    made: Cell<bool>,
}

impl Asking {
    /// The system has the request for its window.
    pub(crate) fn made(&self) {
        self.made.set(true);
        let _ = self.tell.send(Told::Made);
    }
}

impl Window {
    /// Runs `ask` on a thread of its own and returns once it says that the request was made, so a program that ends
    /// right after this answers has asked. `ask` answers whether the store was opened, which takes as long as the
    /// person does. A window already up is not made again.
    pub(crate) fn request(
        self: &Arc<Self>,
        ask: impl FnOnce(&Asking) -> bool + Send + 'static,
    ) -> Result<Requested, Fault> {
        if self.dismissed.swap(false, Ordering::SeqCst) {
            return Ok(Requested::Dismissed);
        }
        if self.up.swap(true, Ordering::SeqCst) {
            return Ok(Requested::Asked);
        }
        let window = Arc::clone(self);
        let (tell, told) = mpsc::channel();
        let started = std::thread::Builder::new()
            .name("guacara-system-window".to_owned())
            .spawn(move || {
                let asking = Asking {
                    tell,
                    made: Cell::new(false),
                };
                let opened = ask(&asking);
                // Only a window that was up can have been closed.
                window
                    .dismissed
                    .store(asking.made.get() && !opened, Ordering::SeqCst);
                window.up.store(false, Ordering::SeqCst);
                let _ = asking.tell.send(Told::Ended { opened });
            });
        if started.is_err() {
            self.up.store(false, Ordering::SeqCst);
            return Err(Fault::Damaged(
                "a thread for the system's window could not be started",
            ));
        }
        match told.recv_timeout(MADE_LIMIT) {
            Ok(Told::Made) | Err(RecvTimeoutError::Timeout) => Ok(Requested::Asked),
            Ok(Told::Ended { opened: true }) => Ok(Requested::Open),
            Ok(Told::Ended { opened: false }) => Err(Fault::Unreachable),
            Err(RecvTimeoutError::Disconnected) => {
                self.up.store(false, Ordering::SeqCst);
                Err(Fault::Unreachable)
            }
        }
    }
}
