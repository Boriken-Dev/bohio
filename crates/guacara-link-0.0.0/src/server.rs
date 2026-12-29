//! The side that is connected to and answers.

use alloc::sync::Arc;
use core::net::SocketAddr;
use core::sync::atomic::{AtomicBool, Ordering};
use core::time::Duration;

use cabuya::auth::{Proof, Sealed, Trust, prove};
use cabuya::link::{Accepted, Host, Options, Services, serve_with};
use cabuya::mux::{LinkStream, Side};
use cabuya::peers::{Event, Events, PeerRecord, PeerStore};
use cabuya::places::{Holder, Seat};
use coqui_peer::PeerId;
use coqui_transport::Channel as _;
use coqui_transport_pipe::Error as PipeError;
use guacara_api::guatiao::Value;
use zeroize::Zeroizing;

use crate::address::Listener;
use crate::door;
use crate::message::{encoded, read};
use crate::standing::{Links, Place, Source, of_machines, of_programs, seats};
use crate::wire::{PROOF_MESSAGE, PROOF_WITHIN, PROVEN_WITHIN, READ_AHEAD, Wire, limits, within};
use crate::{
    Asking, Error, Identity, MAX_LINKS, MAX_LINKS_OF_A_PEER, MAX_REQUEST, MOST_THROUGH, Protocol,
};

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

    /// The most machines and programs a request may have come through before the one that asks.
    fn most_through(&self) -> usize {
        MOST_THROUGH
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
    place.set_known(serving.knows(&peer));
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

/// Whether a request that is passed on may be answered by the machine `here`: not one that came through it already, which
/// would go round, nor one that came through more than `most`.
fn goes_on(asking: &Asking, here: &PeerId, peer: &PeerId, most: usize) -> Result<(), Error> {
    let through = asking.came_through()?;
    if through.len() > most {
        return Err(Error::Refused {
            why: format!("the request came through more than {most} machines"),
        });
    }
    if through.contains(here) || through.contains(peer) {
        return Err(Error::Refused {
            why: "the request came through here already".to_owned(),
        });
    }
    Ok(())
}

fn services(serving: &Arc<dyn Serving>, place: &Arc<Place>, here: PeerId) -> Services {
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
                        if let Err(error) = goes_on(&asking, &here, peer, secrets.most_through()) {
                            tracing::warn!(%peer, "a request was refused: {error}");
                            return None;
                        }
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
    let from = From {
        source,
        counted: source.map_or(Source::Program(None), |at| Source::Machine(at.ip())),
        seat: None,
        end: Box::new(|| {}),
    };
    link(
        &wire,
        from,
        identity,
        serving,
        stop,
        &of_machines((MAX_LINKS, MAX_LINKS_OF_A_PEER)),
    )
}

/// What is known of a connection before anything is proven on it.
struct From {
    source: Option<SocketAddr>,
    counted: Source,
    /// Held until the peer is proven.
    seat: Option<Seat<Source>>,
    /// Ends the connection from another thread, without waiting.
    end: Box<dyn FnOnce() + Send>,
}

fn link(
    wire: &Wire,
    from: From,
    identity: &Identity,
    serving: &Arc<dyn Serving>,
    stop: &AtomicBool,
    links: &Links,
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
    drop(from.seat);
    // A channel that cannot bound what it reads ahead has no bound to raise.
    let _ = wire.set_pending(READ_AHEAD);
    let holder = Holder {
        peer,
        known: serving.knows(&peer),
        source: from.counted,
    };
    let Some(place) = links.enter(holder, from.end) else {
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
    serve_with(
        &sealed,
        Side::Answered,
        options,
        None,
        &peer.to_string(),
        &Host {
            store: &Peers(Arc::clone(serving)),
            services: &services(serving, &place, identity.peer_id()),
            events: &Log,
        },
        |mux| {
            let usage = mux.usage();
            place.set_unused_since(move || usage.unused_since());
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
    listener: &Listener,
    identity: &Identity,
    serving: &Arc<dyn Serving>,
    stop: &AtomicBool,
) {
    let (links, seats) = (of_machines(listener.links()), seats());
    std::thread::scope(|scope| {
        while !stop.load(Ordering::SeqCst) {
            let arrival = match listener.accept(POLL) {
                Ok(Some(arrival)) => arrival,
                Ok(None) => continue,
                Err(error) => {
                    tracing::warn!("a connection was not accepted: {error}");
                    std::thread::sleep(POLL);
                    continue;
                }
            };
            let source = arrival.source();
            let counted = match source {
                Some(source) => Source::Machine(seats.limits().source(source.ip())),
                None => Source::Program(arrival.process()),
            };
            // Seated here and not on its thread: the order they came in says which one is the oldest.
            let (waiting, standing) = (arrival.ender(), arrival.ender());
            let from = From {
                source,
                counted,
                seat: Some(seats.enter(counted, waiting)),
                end: standing,
            };
            let (links, silent) = (&links, arrival.is_line());
            scope.spawn(move || {
                let answered = arrival
                    .open()
                    .and_then(|wire| link(&wire, from, identity, serving, stop, links));
                match answered {
                    Err(error) if silent => tracing::debug!("nobody on the line: {error}"),
                    Err(error) => tracing::warn!("a connection was refused: {error}"),
                    Ok(()) => {}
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
    listener: &door::Listener,
    identity: &Identity,
    serving: &(dyn Fn(Option<u32>) -> Arc<dyn Serving> + Sync),
    stop: &AtomicBool,
) {
    let (links, seats) = (of_programs(), seats());
    std::thread::scope(|scope| {
        while !stop.load(Ordering::SeqCst) {
            links.end_idle();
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
            // Closing waits for what was sent to be read, which whoever is at the other end may never do.
            let end = |wire: &Arc<Wire>| {
                let wire = Arc::clone(wire);
                move || {
                    std::thread::spawn(move || wire.close());
                }
            };
            let counted = Source::Program(process);
            let from = From {
                source: None,
                counted,
                seat: Some(seats.enter(counted, end(&wire))),
                end: Box::new(end(&wire)),
            };
            let links = &links;
            scope.spawn(move || {
                let serving = serving(process);
                let answered = link(&wire, from, identity, &serving, stop, links);
                if let Err(error) = answered {
                    tracing::warn!("a connection was refused: {error}");
                }
            });
        }
    });
}
