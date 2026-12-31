//! Pairing two machines: one shows a PIN, a person types it at the other, and each learns the other's key.

use alloc::sync::Arc;
use core::net::SocketAddr;
use core::sync::atomic::{AtomicBool, Ordering};
use core::time::Duration;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Instant, SystemTime};
use std::{io, thread};

use cabuya::auth::{Proof, Trust};
use cabuya::pairing::{self, Answered, Ended, PairingHost};
use coqui_peer::pair::{CodeAlphabet, PairingDesk, Pin};
use coqui_peer::storage::Memory;
use coqui_peer::{PeerId, TrustStore};
use coqui_transport::Channel as _;

use crate::address::{Listener, Route};
use crate::standing::{Seats, Source, seats};
use crate::wire::{PAIRED_WITHIN, PROOF_MESSAGE, PROOF_WITHIN, Wire, before_proof};
use crate::{Error, Identity, MAX_PINS};

/// The PIN a person types at the other machine.
#[derive(Clone, Copy)]
#[non_exhaustive]
pub struct Shown<'a> {
    /// The PIN. It pairs one machine, or takes one wrong guess, and is then spent.
    pub pin: &'a str,
    /// How many seconds it stands.
    pub seconds: u64,
    /// How many PINs of this pairing a wrong guess has spent before it. Not 0: say so, since the guess may have been a
    /// stranger's.
    pub wrong: u32,
}

impl core::fmt::Debug for Shown<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Shown")
            .field("seconds", &self.seconds)
            .field("wrong", &self.wrong)
            .finish_non_exhaustive()
    }
}

fn failed(error: impl core::fmt::Display) -> Error {
    Error::Pairing {
        why: error.to_string(),
    }
}

/// Where a pairing keeps the other's public key while it runs. Who is paired is the caller's to keep.
fn keys() -> TrustStore {
    TrustStore::open(Memory::default())
}

/// Shows a PIN through `show` and waits at `listener` for the machine it is typed at, until it expires or `stop` is
/// raised. Answers that machine's id.
///
/// A PIN is good for one guess. A wrong one, which may be a stranger's, spends it and `show` gets another, [`MAX_PINS`]
/// in all.
///
/// # Errors
///
/// [`Error::Pairing`] when nobody paired; it says so when wrong PINs ended it, and from where the last came.
pub fn pair_answer(
    listener: &Listener,
    identity: &Identity,
    stop: &Arc<AtomicBool>,
    show: impl FnMut(Shown<'_>),
) -> Result<PeerId, Error> {
    let mut next = |wait| {
        Ok(match listener.accept(wait)? {
            Some(arrival) => Next::Came(Came {
                source: arrival.source(),
                end: arrival.ender(),
                open: Box::new(move || arrival.open().map(Arc::new)),
            }),
            None => Next::Nobody,
        })
    };
    show_pins(&mut next, identity, stop, show)
}

/// As [`pair_answer`], for a program that takes the connections itself and hands each to `wires`, with where it came from when it
/// knows: a gateway that passes on what reaches it, say. Whoever drops the sender ends the pairing.
///
/// # Errors
///
/// As [`pair_answer`].
pub fn pair_answer_over(
    wires: &Receiver<(Wire, Option<SocketAddr>)>,
    identity: &Identity,
    stop: &Arc<AtomicBool>,
    show: impl FnMut(Shown<'_>),
) -> Result<PeerId, Error> {
    let mut next = |wait| {
        Ok(match wires.recv_timeout(wait) {
            Ok((wire, source)) => {
                let wire = Arc::new(wire);
                let ended = Arc::clone(&wire);
                Next::Came(Came {
                    source,
                    // Closing waits for what was sent to be read, which whoever is at the other end may never do.
                    end: Box::new(move || {
                        thread::spawn(move || ended.close());
                    }),
                    open: Box::new(move || Ok(wire)),
                })
            }
            Err(RecvTimeoutError::Timeout) => Next::Nobody,
            Err(RecvTimeoutError::Disconnected) => Next::Closed,
        })
    };
    show_pins(&mut next, identity, stop, show)
}

/// One other end that may pair. It has proven nothing.
struct Came {
    source: Option<SocketAddr>,
    /// Ends it from another thread, without waiting.
    end: Box<dyn FnOnce() + Send>,
    open: Box<dyn FnOnce() -> Result<Arc<Wire>, Error> + Send>,
}

enum Next {
    Came(Came),
    /// Nobody in the time given.
    Nobody,
    /// Nobody can come any more.
    Closed,
}

type Nexts<'a> = &'a mut dyn FnMut(Duration) -> io::Result<Next>;

fn show_pins(
    next: Nexts<'_>,
    identity: &Identity,
    stop: &AtomicBool,
    mut show: impl FnMut(Shown<'_>),
) -> Result<PeerId, Error> {
    let desk = Arc::new(Desk {
        identity: identity.clone(),
        keys: keys(),
        pins: pairing::desk().map_err(failed)?,
        seats: seats(),
    });
    let mut last = None;
    for wrong in 0..MAX_PINS {
        let shown = desk.pins.show_pin().map_err(failed)?;
        let left = shown
            .expires
            .duration_since(SystemTime::now())
            .unwrap_or(Duration::ZERO);
        show(Shown {
            pin: shown.pin.as_str(),
            seconds: left.as_secs(),
            wrong,
        });
        let answered = desk.answer(&mut *next, Instant::now() + left, stop);
        desk.pins.clear_pin();
        match answered? {
            Round::Paired(peer) => return Ok(peer),
            Round::Wrong(source) => {
                tracing::warn!(?source, "a wrong PIN was typed");
                last = source;
            }
        }
    }
    let from = last.map(|source| format!(", the last from {}", source.ip()));
    Err(failed(format!(
        "a wrong PIN came {MAX_PINS} times{}: nothing was paired. If it was not you, someone else reaches this address: \
         start again on another one",
        from.unwrap_or_default()
    )))
}

/// What a pairing runs with, shared by the threads of its connections.
struct Desk {
    identity: Identity,
    keys: TrustStore,
    pins: PairingDesk,
    seats: Seats,
}

/// How a PIN's time ended.
enum Round {
    Paired(PeerId),
    /// A wrong guess spent it; where that came from, when the carrier says.
    Wrong(Option<SocketAddr>),
}

/// How often the wait looks at the clock, at `stop` and at what the connections report.
const POLL: Duration = Duration::from_millis(50);

impl Desk {
    /// Answers connections until one pairs, the PIN shown is spent, `until` passes or `stop` is raised.
    fn answer(
        self: &Arc<Self>,
        next: Nexts<'_>,
        until: Instant,
        stop: &AtomicBool,
    ) -> Result<Round, Error> {
        let (report, reports) = mpsc::channel::<(Option<SocketAddr>, Result<PeerId, Failed>)>();
        let (mut running, mut wrong) = (0_usize, None);
        loop {
            if stop.load(Ordering::SeqCst) {
                return Err(failed(Ended::Cancelled));
            }
            while let Ok((source, paired)) = reports.try_recv() {
                running -= 1;
                match paired {
                    Ok(peer) => return Ok(Round::Paired(peer)),
                    Err(Failed { pairing, why }) => {
                        tracing::warn!(?source, "a pairing failed: {why}");
                        if pairing {
                            wrong = Some(source);
                        }
                    }
                }
            }
            // Whoever took the PIN may be the right machine: what runs is waited for before the PIN counts as lost.
            let spent = self.pins.shown_pin().is_none();
            if spent && running == 0 {
                return match wrong {
                    Some(source) if Instant::now() < until => Ok(Round::Wrong(source)),
                    _ => Err(failed(Ended::TimedOut)),
                };
            }
            match next(POLL) {
                // With no PIN shown it is closed at once: kept, its old PIN would spend the next one.
                Ok(Next::Came(came)) if spent => (came.end)(),
                Ok(Next::Came(Came { source, end, open })) => {
                    let counted = source.map_or(Source::Program(None), |source| {
                        Source::Machine(self.seats.limits().source(source.ip()))
                    });
                    // Seated here and not on its thread: the order they came in says which one is the oldest.
                    let seat = self.seats.enter(counted, end);
                    let (desk, report) = (Arc::clone(self), report.clone());
                    running += 1;
                    thread::spawn(move || {
                        let paired = desk.one(open, source);
                        drop(seat);
                        let _ = report.send((source, paired));
                    });
                }
                Ok(Next::Nobody) => {}
                Ok(Next::Closed) if running == 0 => return Err(failed(Ended::Cancelled)),
                Ok(Next::Closed) => thread::sleep(POLL),
                Err(error) => {
                    tracing::warn!("a connection was not accepted: {error}");
                    thread::sleep(POLL);
                }
            }
        }
    }

    /// Pairs with the machine at the other end of what `open` opens.
    fn one(
        &self,
        open: impl FnOnce() -> Result<Arc<Wire>, Error>,
        source: Option<SocketAddr>,
    ) -> Result<PeerId, Failed> {
        let other = |why: String| Failed {
            pairing: false,
            why,
        };
        let wire = open().map_err(|error| other(error.to_string()))?;
        // This listener only pairs: a machine that proves itself instead is turned away.
        let proof = Proof::builder(self.identity.0.clone())
            .initiators(Trust::pinned(Vec::<PeerId>::new()))
            .build()
            .map_err(|error| other(error.to_string()))?;
        let host = PairingHost {
            identity: &self.identity.0,
            store: &self.keys,
            desk: &self.pins,
        };
        let answered = pairing::answer(
            &*wire,
            &proof,
            PROOF_MESSAGE,
            Some(host),
            source,
            PAIRED_WITHIN,
        );
        wire.close();
        match answered {
            Ok(Answered::Paired(paired)) => Ok(paired.peer.id()),
            Ok(_) => Err(other("it did not ask to pair".to_owned())),
            Err(error) => Err(Failed {
                pairing: error.pairing,
                why: before_proof(&error.error),
            }),
        }
    }
}

/// Why a connection did not pair, and whether it asked to.
struct Failed {
    pairing: bool,
    why: String,
}

/// Pairs with the machine that shows `pin` where `route` says and answers its id.
///
/// # Errors
///
/// [`Error::Address`]; [`Error::Unreachable`]; [`Error::Pairing`] for a PIN that is not one, is wrong or is spent.
pub fn pair_join(route: impl Into<Route>, identity: &Identity, pin: &str) -> Result<PeerId, Error> {
    let pin = read(pin)?;
    join(&route.into().open()?, identity, pin)
}

/// As [`pair_join`], over a connection the caller made.
///
/// # Errors
///
/// As [`pair_join`], but for those of an address.
pub fn pair_join_over(wire: Wire, identity: &Identity, pin: &str) -> Result<PeerId, Error> {
    join(&wire, identity, read(pin)?)
}

fn read(pin: &str) -> Result<Pin, Error> {
    Pin::parse(&CodeAlphabet::pin(), pin.trim()).map_err(|_| failed("that is not a PIN"))
}

fn join(wire: &Wire, identity: &Identity, pin: Pin) -> Result<PeerId, Error> {
    let paired = pairing::join_shared(wire, &identity.0, pin, &keys(), PROOF_WITHIN);
    wire.close();
    paired
        .map(|paired| paired.peer.id())
        .map_err(|error| failed(before_proof(&error)))
}
