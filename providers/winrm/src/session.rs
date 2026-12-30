// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A runspace pool of one runspace, in a shell of its own.

use std::sync::{Arc, Mutex};

use psrp_rs::{HostInfo, PsHost, PsrpError, ReceiveLimits, RunspacePool, RunspacePoolBuilder};

use crate::client::{Client, lock};
use crate::errors::Failure;
use crate::observe::Observer;
use crate::shell::Shell;

/// Where the transport of a pool leaves why it failed.
pub(crate) type Cause = Arc<Mutex<Option<Failure>>>;

/// The transport's failure behind an error of the pool, or the error itself.
pub(crate) fn why(cause: &Cause, error: &PsrpError) -> Failure {
    lock(cause)
        .take()
        .unwrap_or_else(|| Failure::Protocol(error.to_string()))
}

pub(crate) async fn open(
    client: &Arc<Client>,
    host: Arc<dyn PsHost>,
    info: HostInfo,
    observer: Option<Arc<Observer>>,
    cause: &Cause,
) -> Result<RunspacePool<Shell>, Failure> {
    let (pool, creation) =
        RunspacePool::<Shell>::build_creation_fragments_with_host_info(1, 1, &info)
            .map_err(|error| why(cause, &error))?;
    let shell = Shell::create(Arc::clone(client), &creation, observer, Arc::clone(cause)).await?;
    // Output is handed on as it comes, so only a single value is bounded, not all of a pipeline's.
    let limits = ReceiveLimits::default()
        .with_max_message_size(client.settings.max_value)
        .with_max_pipeline_size(usize::MAX);
    RunspacePoolBuilder::new()
        .host_arc(host)
        .host_info(info)
        .receive_limits(limits)
        .open_from_transport(shell, pool)
        .await
        .map_err(|error| why(cause, &error))
}
