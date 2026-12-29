//! The side that is connected to and answers.

use alloc::sync::Arc;
use core::net::{IpAddr, SocketAddr};
use core::sync::atomic::{AtomicBool, Ordering};
use core::time::Duration;
use std::net::TcpListener;

use cabuya::auth::{Proof, Sealed, Trust, prove};
use cabuya::link::{self, Accepted, Host, Options, Services};
use cabuya::mux::{LinkStream, Side};
use cabuya::peers::{Event, Events, PeerRecord, PeerStore};
use coqui_peer::PeerId;
use coqui_transport::Channel as _;
use coqui_transport_pipe::Error as PipeError;
use guacara_api::guatiao::Value;
use zeroize::Zeroizing;

use crate::door::{self, Listener};
use crate::lobby::Lobby;
use crate::message::{encoded, read};
use crate::standing::{Place, Rules, Standing};
use crate::wire::{PROOF_MESSAGE, PROOF_WITHIN, PROVEN_WITHIN, Wire, limits, over, within};
use crate::{Asking, Error, Identity, MAX_REQUEST, Protocol};

/// What a machine answers its peers with. `peer` is always the key the link proved, never a name in a message.
///
/// [`Serving::admits`] and [`Serving::grants`] are asked for every request and once a second while one runs, so an
/// answer that changes to no ends what runs.
pub trait Serving: Send + Sync {
    /// Whether `peer` may hold a link at all.
    fn admits(&self, peer: &PeerId) -> bool;

    /// Whether `peer` is one the person decided about. At a door, keys that are not have few links: nothing keeps a program
    /// from making keys.
    fn knows(&self, peer: &PeerId) -> bool {
        self.admits(peer)
    }

    /// Whether `peer` may ask anything of `protocol`.
    fn grants(&self, peer: &PeerId, protocol: Protocol) -> bool;

    /// Answers a message of the SSH agent protocol, both without their length.
    fn ssh_agent(&self, peer: &PeerId, request: &[u8]) -> Vec<u8>;

    /// Answers a question about secrets with the model it asks for, in memory that is wiped. `None` ends the request
    /// without an answer.
    fn secrets(&self, peer: &PeerId, asking: Asking) -> Option<Value>;
}

/// The peers as the link asks about them, over what [`Serving`] says now.
struct Peers(Arc<dyn Serving>);

fn not_kept() -> cabuya::Error {
    cabuya::Error::Identity("peers are not kept here".to_owned())
}

impl PeerStore for Peers {
    fn get(&self, peer: &str) -> Result<Option<PeerRecord>, cabuya::Error> {
        let Ok(id) = peer.parse::<PeerId>() else {
            return Ok(None);
        };
        if !self.0.admits(&id) {
            return Ok(None);
        }
        let record = Protocol::ALL
            .into_iter()
            .filter(|protocol| self.0.grants(&id, *protocol))
            .fold(PeerRecord::new(peer), |record, protocol| {
                record.granting(protocol.name())
            });
        Ok(Some(record))
    }

    fn put(&self, _: &PeerRecord) -> Result<(), cabuya::Error> {
        Err(not_kept())
    }

    fn remove(&self, _: &str) -> Result<(), cabuya::Error> {
        Err(not_kept())
    }
}

struct Log;

impl Events for Log {
    fn event(&self, event: &Event) {
        match event {
            Event::Refused { peer, protocol } => {
                tracing::warn!(peer, protocol, "a peer asked for what it is not granted");
            }
            Event::Revoked { peer, protocol } => {
                tracing::warn!(
                    peer,
                    protocol,
                    "a peer's request ended: it is no longer granted"
                );
            }
            other => tracing::debug!(event = ?other, "a link"),
        }
    }
}

/// Answers the one request a stream carries.
fn one(
    stream: &dyn LinkStream,
    accepted: &Accepted,
    (serving, place): (&Arc<dyn Serving>, &Place),
    answer: impl FnOnce(&PeerId, &[u8]) -> Option<Zeroizing<Vec<u8>>>,
) {
    let Ok(peer) = accepted.peer.parse::<PeerId>() else {
        return;
    };
    let _running = place.run(serving.knows(&peer));
    let Ok(Some(request)) = stream.receive(Some(PROOF_WITHIN)) else {
        return;
    };
    let request = Zeroizing::new(request);
    if request.is_empty() || request.len() > MAX_REQUEST {
        tracing::warn!(%peer, length = request.len(), "a request was refused: it is empty or too long");
        return;
    }
    if let Some(answer) = answer(&peer, &request)
        && stream.send_timeout(&answer, Some(PROOF_WITHIN)).is_ok()
    {
        let _ = stream.finish();
    }
}

fn services(serving: &Arc<dyn Serving>, place: &Arc<Place>) -> Services {
    let (agent, secrets) = (Arc::clone(serving), Arc::clone(serving));
    let (for_agent, for_secrets) = (Arc::clone(place), Arc::clone(place));
    Services::default()
        .with(
            Protocol::SshAgent.name(),
            Box::new(move |stream, accepted| {
                one(stream, accepted, (&agent, &for_agent), |peer, request| {
                    Some(Zeroizing::new(agent.ssh_agent(peer, request)))
                });
            }),
        )
        .with(
            Protocol::Secrets.name(),
            Box::new(move |stream, accepted| {
                one(
                    stream,
                    accepted,
                    (&secrets, &for_secrets),
                    |peer, request| {
                        let Ok(asking) = read::<Asking>(request) else {
                            tracing::warn!(%peer, "a request was refused: it is malformed");
                            return None;
                        };
                        encoded(&secrets.secrets(peer, asking)?).ok()
                    },
                );
            }),
        )
}

/// Proves whoever is at the other end of `wire` and answers it until the link ends, the peer is no longer admitted or
/// `stop` is raised. Blocks.
///
/// # Errors
///
/// [`Error::NotProven`] when the other end is not a peer that is admitted; nothing was answered.
pub fn serve_link(
    wire: Wire,
    source: Option<SocketAddr>,
    identity: &Identity,
    serving: &Arc<dyn Serving>,
    stop: &AtomicBool,
) -> Result<(), Error> {
    let standing = Standing::new(Rules::MACHINES);
    let from = Origin {
        source,
        process: None,
    };
    link(&wire, from, identity, serving, stop, &standing, ())
}

/// Where a connection comes from, as far as it is known.
struct Origin {
    source: Option<SocketAddr>,
    process: Option<u32>,
}

/// Holds `seated` until the peer is proven.
fn link<S>(
    wire: &Wire,
    from: Origin,
    identity: &Identity,
    serving: &Arc<dyn Serving>,
    stop: &AtomicBool,
    standing: &Arc<Standing>,
    seated: S,
) -> Result<(), Error> {
    let admitted = Arc::clone(serving);
    let proven = Proof::builder(identity.0.clone())
        .initiators(Trust::asked(move |key, _, _| admitted.admits(&key.id())))
        .build()
        .and_then(|proof| prove(&proof, wire, PROVEN_WITHIN, PROOF_MESSAGE));
    let proven = match proven {
        Ok(proven) => proven,
        Err(error) => {
            wire.close();
            return Err(Error::NotProven {
                why: match from.source {
                    Some(source) => format!("{source}: {error}"),
                    None => error.to_string(),
                },
            });
        }
    };
    let peer = proven.peer;
    drop(seated);
    let Some(place) = standing.enter(peer, serving.knows(&peer), from.process) else {
        wire.close();
        return Err(Error::Refused {
            why: format!("{peer} holds too many links, or all of its peers do together"),
        });
    };
    let place = Arc::new(place);
    let sealed = Sealed::new(wire, proven.session)
        .with_check(|| !stop.load(Ordering::SeqCst) && !place.is_ended() && serving.admits(&peer));
    let mut options = Options::default();
    options.limits = limits();
    link::serve(
        &sealed,
        Side::Answered,
        options,
        None,
        &peer.to_string(),
        &Host {
            store: &Peers(Arc::clone(serving)),
            services: &services(serving, &place),
            events: &Log,
        },
    );
    wire.close();
    Ok(())
}

/// How often the listener looks whether it was stopped.
const POLL: Duration = Duration::from_millis(100);

/// Answers every connection to `listener` on a thread of its own until `stop` is raised: at most
/// [`MAX_LINKS`](crate::MAX_LINKS) links of proven peers, and beside them [`MAX_UNPROVEN`](crate::MAX_UNPROVEN) connections
/// that have proved nothing yet, which take no link's place. Blocks, and returns once the links have ended.
pub fn serve(
    listener: &TcpListener,
    identity: &Identity,
    serving: &Arc<dyn Serving>,
    stop: &AtomicBool,
) {
    if listener.set_nonblocking(true).is_err() {
        tracing::error!("the listener cannot be used");
        return;
    }
    let standing = Standing::new(Rules::MACHINES);
    let lobby = Arc::<Lobby<IpAddr>>::default();
    std::thread::scope(|scope| {
        while !stop.load(Ordering::SeqCst) {
            let Ok((stream, source)) = listener.accept() else {
                std::thread::sleep(POLL);
                continue;
            };
            let Some(seated) = lobby.enter_tcp(&stream, source) else {
                tracing::warn!(%source, "a connection was closed: it could not be used");
                continue;
            };
            let standing = &standing;
            scope.spawn(move || {
                let answered = stream
                    .set_nonblocking(false)
                    .map_err(|_| Error::Unreachable {
                        why: "the connection could not be used".to_owned(),
                    })
                    .and_then(|()| over(stream))
                    .and_then(|wire| {
                        let from = Origin {
                            source: Some(source),
                            process: None,
                        };
                        link(&wire, from, identity, serving, stop, standing, seated)
                    });
                if let Err(error) = answered {
                    tracing::warn!("a connection was refused: {error}");
                }
            });
        }
    });
}

/// As [`serve`], for the programs of this user that knock at a [`door`]. None of them keeps the others out: a link that
/// stands unused ends after [`IDLE_AT_A_DOOR`](crate::IDLE_AT_A_DOOR), or at once when another needs its place, and what has
/// proved nothing, or a key that [`Serving::knows`] says no to, is counted for the process that opened it.
///
/// The system lets nobody else in, and a connection it does not say is this user's is closed unanswered. `serving` makes
/// what answers one connection from the id of the process that opened it, where the system says: it is for a person to read,
/// since the process may have ended and its id been given to another.
pub fn serve_door(
    listener: &Listener,
    identity: &Identity,
    serving: &(dyn Fn(Option<u32>) -> Arc<dyn Serving> + Sync),
    stop: &AtomicBool,
) {
    let standing = Standing::new(Rules::DOOR);
    let lobby = Arc::<Lobby<Option<u32>>>::default();
    std::thread::scope(|scope| {
        while !stop.load(Ordering::SeqCst) {
            standing.end_idle();
            let stream = match listener.accept_timeout(Some(POLL)) {
                Ok(stream) => stream,
                Err(PipeError::TimedOut) => continue,
                Err(error) => {
                    tracing::warn!("a connection was not accepted: {error}");
                    std::thread::sleep(POLL);
                    continue;
                }
            };
            if !door::is_ours(&stream) {
                tracing::warn!("a connection of another user was closed");
                continue;
            }
            let process = stream.peer().ok().and_then(|peer| peer.process);
            let wire = match within(stream) {
                Ok(wire) => Arc::new(wire),
                Err(error) => {
                    tracing::warn!("a connection was closed: {error}");
                    continue;
                }
            };
            let other = Arc::clone(&wire);
            // Closing waits for what was sent to be read, which whoever is at the other end may never do.
            let close = Box::new(move || {
                let wire = Arc::clone(&other);
                std::thread::spawn(move || wire.close());
            });
            let seated = lobby.enter(process, close);
            let standing = &standing;
            scope.spawn(move || {
                let serving = serving(process);
                let from = Origin {
                    source: None,
                    process,
                };
                let answered = link(&wire, from, identity, &serving, stop, standing, seated);
                if let Err(error) = answered {
                    tracing::warn!("a connection was refused: {error}");
                }
            });
        }
    });
}
