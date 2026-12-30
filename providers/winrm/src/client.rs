// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A source's connections: each request takes a signed-in connection that nothing else is using, or makes one. A
//! sign-in the server refused ends the source: it is not sent again.

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use uuid::Uuid;

use crate::connection::{Broken, Connection, Dial};
use crate::errors::Failure;
use crate::settings::Settings;
use crate::soap::{self, Answer, Head, Request};

/// The lock, whether or not a holder panicked.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A name as WinRM writes one.
pub(crate) fn name() -> String {
    Uuid::new_v4().to_string().to_ascii_uppercase()
}

/// What connecting came to before.
#[derive(Default)]
struct Gate {
    refused: Option<Failure>,
    failed: Option<(Instant, Failure)>,
}

pub(crate) struct Client {
    pub settings: Settings,
    dial: Dial,
    idle: Mutex<Vec<Connection>>,
    /// One sign-in at a time, so a wrong password reaches the server once.
    gate: tokio::sync::Mutex<Gate>,
    session: String,
}

impl Client {
    /// Nothing touches the network.
    pub(crate) fn new(settings: Settings) -> Result<Self, Failure> {
        Ok(Self {
            dial: Dial::new(&settings)?,
            settings,
            idle: Mutex::default(),
            gate: tokio::sync::Mutex::default(),
            session: format!("uuid:{}", name()),
        })
    }

    fn idle(&self) -> Option<Connection> {
        let mut idle = lock(&self.idle);
        while let Some(connection) = idle.pop() {
            if connection.usable() {
                return Some(connection);
            }
        }
        None
    }

    fn keep(&self, connection: Connection) {
        let mut idle = lock(&self.idle);
        if idle.len() < self.settings.idle_connections && connection.usable() {
            idle.push(connection);
        }
    }

    async fn connect(&self) -> Result<Connection, Failure> {
        let mut gate = self.gate.lock().await;
        if let Some(refused) = &gate.refused {
            return Err(refused.clone());
        }
        if let Some((when, failure)) = &gate.failed
            && when.elapsed() < self.settings.reconnect_after
        {
            return Err(failure.clone());
        }
        match Connection::open(&self.dial, &self.settings).await {
            Ok(connection) => {
                gate.failed = None;
                Ok(connection)
            }
            Err(failure) => {
                if matches!(
                    failure,
                    Failure::Refused(_) | Failure::Credentials(_) | Failure::TurnedDown(_)
                ) {
                    gate.refused = Some(failure.clone());
                } else {
                    gate.failed = Some((Instant::now(), failure.clone()));
                }
                Err(failure)
            }
        }
    }

    /// Whether a connection can be had: one is kept, or one is made.
    pub(crate) async fn check(&self) -> Result<(), Failure> {
        let connection = match self.idle() {
            Some(connection) => connection,
            None => self.connect().await?,
        };
        self.keep(connection);
        Ok(())
    }

    /// Sends `request` for `shell` and reads the answer. `waits` is how long the server is to hold a request that
    /// waits for output; zero for one that is answered at once.
    pub(crate) async fn call(
        &self,
        shell: Option<&str>,
        request: &Request<'_>,
        waits: Duration,
    ) -> Result<Answer, Failure> {
        let settings = &self.settings;
        let message = format!("uuid:{}", name());
        let (url, resource) = (settings.url(), settings.resource());
        let head = Head {
            to: &url,
            resource: &resource,
            message: &message,
            session: &self.session,
            shell,
            max_envelope: settings.max_envelope,
            timeout: if waits.is_zero() {
                settings.operation_timeout
            } else {
                waits
            },
        };
        let envelope = soap::write(&head, request)?;
        let (mut connection, mut kept) = match self.idle() {
            Some(connection) => (connection, true),
            None => (self.connect().await?, false),
        };
        let limit = waits.saturating_add(settings.operation_timeout);
        let (status, body) = loop {
            let answered = tokio::time::timeout(limit, connection.exchange(settings, &envelope));
            match answered.await {
                Err(_) => {
                    return Err(Failure::Late(format!(
                        "{}: no answer in time",
                        settings.authority()
                    )));
                }
                Ok(Ok(answer)) => break answer,
                // A kept connection the server had closed: the request never left.
                Ok(Err(Broken::Unsent)) if kept => {
                    connection = self.connect().await?;
                    kept = false;
                }
                Ok(Err(Broken::Unsent)) => {
                    return Err(Failure::Unreachable(format!(
                        "{}: the connection closed before the request",
                        settings.authority()
                    )));
                }
                Ok(Err(Broken::Failed(failure))) => return Err(failure),
            }
        };
        let other = || {
            Failure::Protocol(format!(
                "{}: the server answered {status}",
                settings.authority()
            ))
        };
        let answer = match soap::read(&body) {
            Ok(answer) => answer,
            Err(_) if !status.is_success() => return Err(other()),
            Err(failure) => return Err(failure),
        };
        self.keep(connection);
        if let Some((code, reason)) = answer.fault {
            return Err(Failure::Fault { code, reason });
        }
        if !status.is_success() {
            return Err(other());
        }
        Ok(answer)
    }
}
