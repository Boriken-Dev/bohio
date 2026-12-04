//! A helper's own approval channel: where the person at the helper's desktop answers `approval = "local"`.
//!
//! The person who must decide is the helper's user, not the node's account, so the decision never travels through the node: the
//! helper serves `bohio-gui-approve/1` (the node's local protocol, the same frames) on an endpoint of its own that only its
//! own account may use. The socket is mode `0600` on Unix and the pipe's default descriptor on Windows gives the user alone
//! access, and the account of every connection is checked again once it is accepted: no other account, root and the node's
//! account included, can list or answer a request. Answering needs no right on the node.

#![forbid(unsafe_code)]

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use bohio_client::dial::Endpoint;
use bohio_client::link::Settings;
use bohio_proto::local::GUI_APPROVE;
use cabuya::link::{Accepted, Host, Options, Services, serve_with};
use cabuya::mux::{LinkStream, Side};
use cabuya::peers::{NoEvents, PeerRecord, PeerStore};
use coqui_transport::Channel;
use coqui_transport_pipe::Listener as PipeListener;

use super::Approvals;
use super::helper::admits;
use crate::config::GuiConfig;
use crate::local::serve_approvals;

/// The endpoint of the approval channel `config` names, or the user's own default: `pipe://bohio-gui-approve-` and the account's
/// SID or uid.
///
/// # Errors
///
/// A text that says why: the endpoint is not a `pipe://` one, or the account is not known.
pub fn approve_endpoint(config: &GuiConfig) -> Result<Endpoint, String> {
    let text = match &config.approve_endpoint {
        Some(text) => text.clone(),
        None => {
            let me = coqui_transport_pipe::current_user()
                .map_err(|error| format!("this account is not known: {error}"))?;
            format!("pipe://bohio-gui-approve-{me}")
        }
    };
    match Endpoint::parse(&text).map_err(|error| error.to_string())? {
        pipe @ Endpoint::Pipe(_) => Ok(pipe),
        _ => Err("the approval endpoint is a `pipe://` one".to_owned()),
    }
}

/// The bound approval endpoint of a helper, and the one account that may use it.
#[derive(Debug)]
pub struct ApproveListener {
    listener: PipeListener,
    endpoint: Endpoint,
    account: String,
}

impl ApproveListener {
    /// Binds the endpoint [`approve_endpoint`] gives, for this account alone.
    ///
    /// # Errors
    ///
    /// A text that says why the endpoint cannot be bound.
    pub fn bind(config: &GuiConfig) -> Result<Self, String> {
        Self::bind_for(config, None)
    }

    /// As [`ApproveListener::bind`], for `account` (as [`crate::gui::helper::resolve_account`] writes it) in place of this one: a test of
    /// the check on who connects.
    ///
    /// # Errors
    ///
    /// As [`ApproveListener::bind`].
    #[doc(hidden)]
    pub fn bind_for(config: &GuiConfig, account: Option<&str>) -> Result<Self, String> {
        let endpoint = approve_endpoint(config)?;
        let Endpoint::Pipe(name) = &endpoint else {
            return Err("the approval endpoint is a `pipe://` one".to_owned());
        };
        let account = match account {
            Some(account) => account.to_owned(),
            None => coqui_transport_pipe::current_user()
                .map_err(|error| format!("this account is not known: {error}"))?,
        };
        let listener = PipeListener::builder()
            .name(name)
            .build()
            .map_err(|error| error.to_string())?;
        Ok(Self {
            listener,
            endpoint,
            account,
        })
    }

    /// The endpoint as bound.
    pub const fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    /// Serves clients, each on a thread of its own, until `over` says so. A client that is not the account is closed unread.
    pub fn serve(
        &self,
        approvals: &Arc<Approvals>,
        settings: &Settings,
        over: &(dyn Fn() -> bool + Sync),
    ) {
        let accounts = [self.account.clone()];
        thread::scope(|scope| {
            while !over() {
                match self.listener.accept_timeout(Some(settings.accept_wait)) {
                    Ok(connection) => {
                        let user = connection.peer().ok().and_then(|who| who.user);
                        if !admits(user.as_deref(), &accounts) {
                            tracing::info!(
                                "a client of the helper's approval channel that is not its user was closed unread"
                            );
                            continue;
                        }
                        let Ok(channel) = bohio_client::link::stream(connection, settings) else {
                            continue;
                        };
                        scope.spawn(move || {
                            serve_channel(&channel, approvals, settings, over);
                            channel.close();
                        });
                    }
                    Err(coqui_transport_pipe::Error::TimedOut) => {}
                    Err(coqui_transport_pipe::Error::Io(error)) => {
                        if crate::listen::refused_accept(error, settings.accept_wait, settings)
                            .is_err()
                        {
                            return;
                        }
                    }
                    Err(_) => return,
                }
            }
        });
    }
}

/// The one protocol a client of the approval channel opens.
struct Only;

impl PeerStore for Only {
    fn get(&self, peer: &str) -> Result<Option<PeerRecord>, cabuya::Error> {
        Ok(Some(PeerRecord::new(peer).granting(GUI_APPROVE)))
    }

    fn put(&self, _record: &PeerRecord) -> Result<(), cabuya::Error> {
        Ok(())
    }

    fn remove(&self, _peer: &str) -> Result<(), cabuya::Error> {
        Ok(())
    }
}

/// Serves one client on `channel` until it ends or `over` says so.
fn serve_channel<C: Channel>(
    channel: &C,
    approvals: &Arc<Approvals>,
    settings: &Settings,
    over: &(dyn Fn() -> bool + Sync),
) {
    channel.set_max_message(settings.max_frame.saturating_add(5));
    let _ = channel.set_pending(settings.read_ahead);
    let poll = settings.poll_interval.max(Duration::from_millis(1));
    let approvals = Arc::clone(approvals);
    let services = Services::default().with(
        GUI_APPROVE,
        Box::new(move |stream: &dyn LinkStream, _: &Accepted| {
            serve_approvals(&approvals, poll, stream);
        }),
    );
    let host = Host {
        store: &Only,
        services: &services,
        events: &NoEvents,
    };
    let mut options = Options::default();
    options.limits = settings.limits();
    let finished = AtomicBool::new(false);
    thread::scope(|scope| {
        scope.spawn(|| {
            while !finished.load(Ordering::SeqCst) {
                if over() {
                    channel.close();
                    return;
                }
                thread::sleep(poll);
            }
        });
        serve_with(
            channel,
            Side::Answered,
            options,
            None,
            "approve",
            &host,
            |_| {},
        );
        finished.store(true, Ordering::SeqCst);
    });
}
