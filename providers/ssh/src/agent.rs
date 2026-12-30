// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Logging in with a key an ssh agent holds: the OpenSSH agent's named pipe or Pageant on Windows, `SSH_AUTH_SOCK`
//! elsewhere, or where `agent_address` says. The agent signs; the key never reaches this process.
//!
//! An agent may be locked, or ask its user before each signature, and then answers late or never. Each answer has a time of its
//! own, which the time to connect does not count.

use std::time::Duration;

use russh::client::Handle;
use russh::keys::agent::AgentIdentity;
use russh::keys::agent::client::{AgentClient, AgentStream};
use russh::keys::{Algorithm, HashAlg};
use russh::{AgentAuthError, Signer};

use crate::asking::Stood;
use crate::link::Client;
use crate::settings::Settings;

/// How long an agent may take to answer, and the clock that says how long it took.
#[derive(Clone, Copy)]
struct Patience<'a> {
    limit: Duration,
    stood: &'a Stood,
}

impl Patience<'_> {
    async fn wait<T>(self, answer: impl Future<Output = T>) -> Result<T, String> {
        self.stood.begin();
        let answer = tokio::time::timeout(self.limit, answer).await;
        self.stood.end();
        answer.map_err(|_| {
            format!(
                "no answer within {} ms (is it locked, or does it wait for a yes?)",
                self.limit.as_millis()
            )
        })
    }
}

/// An agent that is given up once it was late: its answer could still come, and be read as that to the next request.
struct Signing<'a, S: AgentStream> {
    agent: AgentClient<S>,
    patience: Patience<'a>,
    late: Option<String>,
}

impl<S: AgentStream + Unpin + Send> Signer for Signing<'_, S> {
    type Error = AgentAuthError;

    async fn auth_sign(
        &mut self,
        key: &AgentIdentity,
        hash: Option<HashAlg>,
        to_sign: Vec<u8>,
    ) -> Result<Vec<u8>, AgentAuthError> {
        let signature = self.agent.auth_sign(key, hash, to_sign);
        match self.patience.wait(signature).await {
            Ok(signature) => signature,
            Err(late) => {
                self.late = Some(late);
                Err(russh::keys::Error::AgentFailure.into())
            }
        }
    }
}

/// Tries every key the agent holds; whether one was accepted.
async fn offer<S: AgentStream + Unpin + Send + 'static>(
    mut agent: AgentClient<S>,
    patience: Patience<'_>,
    handle: &mut Handle<Client>,
    user: &str,
    rsa_hash: Option<HashAlg>,
) -> Result<bool, String> {
    let identities = patience
        .wait(agent.request_identities())
        .await?
        .map_err(|error| error.to_string())?;
    let mut signing = Signing {
        agent,
        patience,
        late: None,
    };
    for identity in identities {
        let AgentIdentity::PublicKey { key, .. } = identity else {
            continue;
        };
        let hash = matches!(key.algorithm(), Algorithm::Rsa { .. })
            .then_some(rsa_hash)
            .flatten();
        let result = handle
            .authenticate_publickey_with(user, key, hash, &mut signing)
            .await;
        if let Some(late) = signing.late {
            return Err(late);
        }
        // A key the agent declines to sign with, or the host refuses, leaves the next one to try.
        if result.is_ok_and(|result| result.success()) {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(unix)]
pub(crate) async fn login(
    handle: &mut Handle<Client>,
    settings: &Settings,
    stood: &Stood,
    rsa_hash: Option<HashAlg>,
) -> Result<bool, String> {
    let patience = Patience {
        limit: settings.agent_timeout,
        stood,
    };
    let agent = patience
        .wait(async {
            match &settings.agent_address {
                Some(path) => AgentClient::connect_uds(path).await,
                None => AgentClient::connect_env().await,
            }
        })
        .await?
        .map_err(|error| error.to_string())?;
    offer(agent, patience, handle, &settings.user, rsa_hash).await
}

/// The named pipe of Windows' OpenSSH agent, which other agents take as well.
#[cfg(windows)]
const OPENSSH_PIPE: &str = r"\\.\pipe\openssh-ssh-agent";

#[cfg(windows)]
pub(crate) async fn login(
    handle: &mut Handle<Client>,
    settings: &Settings,
    stood: &Stood,
    rsa_hash: Option<HashAlg>,
) -> Result<bool, String> {
    let patience = Patience {
        limit: settings.agent_timeout,
        stood,
    };
    let user = settings.user.as_str();
    let named = settings.agent_address.clone().or_else(|| {
        std::env::var("SSH_AUTH_SOCK")
            .ok()
            .filter(|path| path.starts_with(crate::settings::PIPES))
    });
    let pipe = named.as_deref().unwrap_or(OPENSSH_PIPE);
    let mut why = Vec::new();
    // Opening waits as long as the pipe has no instance free.
    match patience.wait(AgentClient::connect_named_pipe(pipe)).await {
        Ok(Ok(agent)) => return offer(agent, patience, handle, user, rsa_hash).await,
        Ok(Err(error)) => why.push(format!("{pipe}: {error}")),
        Err(late) => why.push(format!("{pipe}: {late}")),
    }
    if settings.agent_address.is_none() {
        match patience.wait(AgentClient::connect_pageant()).await {
            Ok(Ok(agent)) => return offer(agent, patience, handle, user, rsa_hash).await,
            Ok(Err(error)) => why.push(format!("pageant: {error}")),
            Err(late) => why.push(format!("pageant: {late}")),
        }
    }
    Err(why.join("; "))
}

#[cfg(not(any(unix, windows)))]
pub(crate) async fn login(
    _handle: &mut Handle<Client>,
    _settings: &Settings,
    _stood: &Stood,
    _rsa_hash: Option<HashAlg>,
) -> Result<bool, String> {
    Err("this platform has no agent".to_owned())
}
