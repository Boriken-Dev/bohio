// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The connection to one share: the runtime that drives it, the sign-in and when it is made again.
//!
//! The connection is made at the first use. One that is lost is made again at the next use, never within the call that
//! lost it, so nothing that changes the share is sent twice. A sign-in the server refused is never sent again.

use std::future::Future;
use std::sync::Arc;
use std::time::Instant;

use bohio_api::guatiao::Status;
use bohio_api::guatiao::library::ProviderError;
use bohio_api::unavailable;
use smb2::Tree;
use smb2::client::connection::Connection;
use smb2::client::session::Session;
use smb2::types::Dialect;
use tokio::runtime::Runtime;

use crate::errors::{Fail, refuses_sign_in};
use crate::settings::Settings;

/// The runtime a source's connection runs on. Dropping it stops it without waiting for tasks.
struct Rt(Option<Runtime>);

impl Drop for Rt {
    fn drop(&mut self) {
        if let Some(runtime) = self.0.take() {
            runtime.shutdown_background();
        }
    }
}

/// A signed-in connection with the share connected on it.
pub(crate) struct Live {
    pub(crate) conn: Connection,
    pub(crate) tree: Tree,
    /// The most bytes one read, write and listing request carries.
    pub(crate) read_bytes: u32,
    pub(crate) write_bytes: u32,
    pub(crate) list_bytes: u32,
}

/// Why a connection was not made.
enum NoConnection {
    /// The server judged the account: it is not asked again.
    Refused(String),
    /// Anything else: it may be tried again after `reconnect_after`.
    Away(String),
}

#[derive(Default)]
struct State {
    live: Option<Arc<Live>>,
    failed: Option<(Instant, String)>,
    refused: Option<String>,
}

pub(crate) struct Link {
    pub(crate) settings: Settings,
    state: tokio::sync::Mutex<State>,
    /// Declared after `state`, so a connection is let go of while its runtime is still there.
    rt: Rt,
}

impl Link {
    /// Starts the runtime; nothing touches the network.
    pub(crate) fn new(settings: Settings) -> Result<Arc<Self>, ProviderError> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(settings.worker_threads)
            .thread_name("bohio-smb")
            .enable_all()
            .build()
            .map_err(|_| {
                ProviderError::new(Status::GUATIAO_ERR_INTERNAL, "the runtime could not start")
            })?;
        Ok(Arc::new(Self {
            settings,
            rt: Rt(Some(runtime)),
            state: tokio::sync::Mutex::default(),
        }))
    }

    fn handle(&self) -> &tokio::runtime::Handle {
        match &self.rt.0 {
            Some(runtime) => runtime.handle(),
            None => unreachable!("a runtime is taken only when it is dropped"),
        }
    }

    /// Runs `future` to its end on the calling thread, which may be one of a host's own runtime but not of this one.
    pub(crate) fn block_on<F: Future>(&self, future: F) -> F::Output {
        let _entered = self.handle().enter();
        bohio_api::wait_for(tokio::task::unconstrained(future))
    }

    /// The connection, made when there is none.
    pub(crate) async fn live(&self) -> Result<Arc<Live>, ProviderError> {
        // Held while connecting, so one sign-in is in flight at a time and its refusal is seen by everyone waiting.
        let mut state = self.state.lock().await;
        if let Some(why) = &state.refused {
            return Err(unavailable(why));
        }
        if let Some(live) = &state.live
            && !live.conn.is_disconnected()
        {
            return Ok(Arc::clone(live));
        }
        state.live = None;
        if let Some((at, why)) = &state.failed
            && at.elapsed() < self.settings.reconnect_after
        {
            return Err(unavailable(why));
        }
        match self.connect().await {
            Ok(live) => {
                let live = Arc::new(live);
                state.failed = None;
                state.live = Some(Arc::clone(&live));
                Ok(live)
            }
            Err(NoConnection::Away(why)) => {
                let why = format!("{}: {why}", self.settings.target());
                state.failed = Some((Instant::now(), why.clone()));
                Err(unavailable(&why))
            }
            Err(NoConnection::Refused(why)) => {
                let why = format!(
                    "{}: the sign-in was refused ({why}); it is not tried again until the source is made again",
                    self.settings.target()
                );
                tracing::warn!("{why}");
                state.refused = Some(why.clone());
                Err(unavailable(&why))
            }
        }
    }

    /// Drops `live`, when it is still the connection, so the next use makes another.
    pub(crate) async fn forget(&self, live: &Arc<Live>) {
        let mut state = self.state.lock().await;
        if state
            .live
            .as_ref()
            .is_some_and(|held| Arc::ptr_eq(held, live))
        {
            state.live = None;
        }
    }

    /// What `request`, sent on `live`, answered; a connection that turns out lost is dropped.
    pub(crate) async fn on<T>(
        &self,
        live: &Arc<Live>,
        request: impl Future<Output = Result<T, Fail>>,
    ) -> Result<T, ProviderError> {
        match request.await {
            Ok(value) => Ok(value),
            Err(fail) => {
                if fail.lost {
                    self.forget(live).await;
                }
                Err(fail.error)
            }
        }
    }

    async fn connect(&self) -> Result<Live, NoConnection> {
        use NoConnection::{Away, Refused};
        let settings = &self.settings;
        let wait = settings.connect_timeout;
        let mut conn = tokio::time::timeout(wait, async {
            let mut conn = Connection::connect(&settings.address(), wait).await?;
            conn.set_response_timeout(Some(wait));
            conn.negotiate().await?;
            Ok::<_, smb2::Error>(conn)
        })
        .await
        .map_err(|_| Away("no answer in time".to_owned()))?
        .map_err(|error| Away(error.to_string()))?;
        let params = conn
            .params()
            .ok_or_else(|| Away("the server negotiated nothing".to_owned()))?;
        if settings.require_encryption {
            if matches!(params.dialect, Dialect::Smb2_0_2 | Dialect::Smb2_1) {
                return Err(Away(format!(
                    "the server speaks {}, which has no encryption, and require_encryption is set; nothing was signed in",
                    params.dialect
                )));
            }
            if params.cipher.is_none() {
                return Err(Away(
                    "the server offers no encryption, and require_encryption is set; nothing was signed in".to_owned(),
                ));
            }
        }
        conn.set_require_encryption(settings.require_encryption);
        // Nothing but the server's silence ends these: a sign-in given up half way may still be judged, and would then
        // be sent a second time.
        let attempt = settings
            .password
            .attempt()
            .await
            .map_err(|error| Refused(error.message().to_owned()))?;
        let session = Session::setup(
            &mut conn,
            &settings.user,
            attempt.password().expose(),
            &settings.domain,
        )
        .await;
        match &session {
            // A guest session is no answer about the password.
            Ok(session) if session.should_sign => attempt.accept(),
            Err(error) if crate::errors::rejects_password(error) => attempt.refuse(&format!(
                "{}: the SMB sign-in was refused ({error})",
                settings.target()
            )),
            _ => drop(attempt),
        }
        let session = session.map_err(|error| {
            if refuses_sign_in(&error) {
                Refused(error.to_string())
            } else {
                Away(format!("signing in: {error}"))
            }
        })?;
        // A guest or anonymous session has no key to sign with.
        if !session.should_sign {
            return Err(Refused(
                "the server offered a guest or anonymous session in place of the account"
                    .to_owned(),
            ));
        }
        let tree = Tree::connect(&mut conn, &settings.share)
            .await
            .map_err(|error| Away(format!("connecting the share: {error}")))?;
        conn.set_response_timeout(Some(settings.operation_timeout));
        let cap = |server: u32| settings.request_bytes.min(server).max(1);
        Ok(Live {
            read_bytes: cap(params.max_read_size),
            write_bytes: cap(params.max_write_size),
            list_bytes: cap(params.max_transact_size),
            conn,
            tree,
        })
    }
}
