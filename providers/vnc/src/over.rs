//! A desktop over a connection that somebody else makes: a hypervisor or a broker that carries RFB inside its own link.

use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use bohio_api::guatiao::Secret;
use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::model::DesktopOpen;
use bohio_api::{DesktopSession, unavailable};
use coqui_vnc::{Client, Credentials, Error, LoginOptions, Options, Tls};
use tokio::io::{AsyncRead, AsyncWrite};

use crate::far::{Far, Wire};
use crate::session::{Session, Way};
use crate::sound;

/// Opens a desktop session on the stream that `connect` makes, and waits for its first picture.
///
/// `connect` answers the stream to an RFB server and the password its VNC authentication takes. The stream is taken to be
/// encrypted and to reach the machine that is meant: nothing here checks either, and the session does not warn of it.
///
/// `connect` runs on the session's own thread and runtime, so what it opens belongs to that runtime. It and the login have
/// `limit` together, and the first picture has `limit` again: it asks nobody anything. `machine` names the machine in errors.
///
/// # Errors
///
/// What `connect` answers; `REFUSED` when the server turns the password down; `GONE` when there is no session in time.
pub fn open_over<S, F>(
    machine: &str,
    limit: Duration,
    request: &DesktopOpen,
    connect: F,
) -> Result<Object<dyn DesktopSession>, ProviderError>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    F: Future<Output = Result<(S, Secret<String>), ProviderError>> + Send + 'static,
{
    let way = Over {
        machine: machine.to_owned(),
        limit,
        shared: request.shared.unwrap_or(true),
        connect: Mutex::new(Some(Box::pin(async move {
            let (stream, password) = connect.await?;
            Ok((Box::new(stream) as Wire, password))
        }))),
    };
    Ok(Session::open(way, machine, limit, request)?.into_object())
}

type Made =
    std::pin::Pin<Box<dyn Future<Output = Result<(Wire, Secret<String>), ProviderError>> + Send>>;

struct Over {
    machine: String,
    limit: Duration,
    shared: bool,
    /// Taken by the one connection a session has.
    connect: Mutex<Option<Made>>,
}

impl Over {
    async fn log_in(&self, connect: Made) -> Result<Far, ProviderError> {
        let (stream, password) = connect.await?;
        let login = LoginOptions::new("")
            .tls(Tls::Never)
            .shared(self.shared)
            .timeout(self.limit);
        let mut who = Credentials::new("", password.expose().as_str());
        let options = Options::new().sound(sound::format());
        match Client::connect(stream, login, options, &mut who).await {
            Ok(client) => Ok(Far::Vnc {
                client,
                sealed: true,
            }),
            Err(why @ Error::LoginFailed(_)) => {
                Err(ProviderError::refused(&format!("{}: {why}", self.machine)))
            }
            Err(why) => Err(unavailable(&format!("{}: {why}", self.machine))),
        }
    }
}

impl Way for Over {
    async fn connect(&self) -> Result<Far, ProviderError> {
        let connect = self
            .connect
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .ok_or_else(|| unavailable("the connection was made already"))?;
        tokio::time::timeout(self.limit, self.log_in(connect))
            .await
            .unwrap_or_else(|_| {
                Err(unavailable(&format!(
                    "{} did not answer in time",
                    self.machine
                )))
            })
    }
}
