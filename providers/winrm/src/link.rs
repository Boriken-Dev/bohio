// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A source's connections and the runtime that drives them, kept while anything of the source is alive; and how the
//! host's threads take what the tasks of that runtime produce.

use std::future::Future;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use bohio_api::guatiao::Status;
use bohio_api::guatiao::library::ProviderError;
use bohio_api::model::TerminalExit;
use tokio::runtime::{Handle, Runtime};
use tokio::sync::mpsc;

use crate::client::{Client, lock};
use crate::errors::Failure;
use crate::settings::Settings;

pub(crate) struct Link {
    pub client: Arc<Client>,
    /// `Some` until the drop.
    runtime: Option<Runtime>,
    handle: Handle,
}

impl Link {
    /// Starts the runtime; nothing touches the network.
    pub(crate) fn new(settings: Settings) -> Result<Arc<Self>, ProviderError> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(settings.worker_threads)
            .thread_name("bohio-winrm")
            .enable_all()
            .build()
            .map_err(|error| {
                ProviderError::new(
                    Status::GUATIAO_ERR_INTERNAL,
                    &format!("the runtime could not start: {error}"),
                )
            })?;
        let client = Client::new(settings).map_err(|failure| failure.provider())?;
        Ok(Arc::new(Self {
            client: Arc::new(client),
            handle: runtime.handle().clone(),
            runtime: Some(runtime),
        }))
    }

    pub(crate) fn handle(&self) -> &Handle {
        &self.handle
    }

    /// Runs `future` to its end on the calling thread, which may be one of a host's own runtime but not of this one.
    pub(crate) fn block_on<F: Future>(&self, future: F) -> F::Output {
        let _entered = self.handle.enter();
        bohio_api::wait_for(tokio::task::unconstrained(future))
    }
}

impl Drop for Link {
    /// Stops the runtime without waiting for its tasks.
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

/// Output as a task sends it, and what of its last piece is not read yet.
pub(crate) struct Pieces {
    pieces: mpsc::Receiver<Vec<u8>>,
    piece: Vec<u8>,
    taken: usize,
}

impl Pieces {
    pub(crate) fn new(pieces: mpsc::Receiver<Vec<u8>>) -> Mutex<Self> {
        Mutex::new(Self {
            pieces,
            piece: Vec::new(),
            taken: 0,
        })
    }

    /// Reads into `dst`, waiting up to `wait_ms` for something: the bytes read, `0` when nothing came in time, `-1`
    /// when nothing more will come.
    pub(crate) fn read(&mut self, link: &Link, dst: &mut [u8], wait_ms: u64) -> i64 {
        if self.taken == self.piece.len() {
            let wait = Duration::from_millis(wait_ms);
            let next =
                link.block_on(async { tokio::time::timeout(wait, self.pieces.recv()).await });
            match next {
                Err(_) => return 0,
                Ok(None) => return -1,
                Ok(Some(piece)) => {
                    self.piece = piece;
                    self.taken = 0;
                }
            }
        }
        let rest = &self.piece[self.taken..];
        let count = rest.len().min(dst.len());
        dst[..count].copy_from_slice(&rest[..count]);
        self.taken += count;
        i64::try_from(count).unwrap_or(i64::MAX)
    }
}

/// How a program or a terminal ended, once it has.
#[derive(Default)]
pub(crate) struct Outcome {
    state: Mutex<Option<Result<TerminalExit, Failure>>>,
    changed: Condvar,
}

impl Outcome {
    /// The first call is the one that counts.
    pub(crate) fn set(&self, ended: Result<TerminalExit, Failure>) {
        lock(&self.state).get_or_insert(ended);
        self.changed.notify_all();
    }

    pub(crate) fn get(&self) -> Option<Result<TerminalExit, Failure>> {
        lock(&self.state).clone()
    }

    pub(crate) fn wait(&self, limit: Duration) -> Option<Result<TerminalExit, Failure>> {
        let deadline = Instant::now().checked_add(limit);
        let mut state = lock(&self.state);
        while state.is_none() {
            let left = deadline.map_or(limit, |deadline| {
                deadline.saturating_duration_since(Instant::now())
            });
            if left.is_zero() {
                break;
            }
            state = self
                .changed
                .wait_timeout(state, left)
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0;
        }
        state.clone()
    }
}

/// Sets an outcome however the task that owes it ends.
pub(crate) struct Finish(pub Arc<Outcome>);

impl Drop for Finish {
    fn drop(&mut self) {
        self.0.set(Err(Failure::Unreachable(
            "the source was closed".to_owned(),
        )));
    }
}
