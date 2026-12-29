//! Pairing two machines: one shows a PIN, a person types it at the other, and each learns the other's key.

use alloc::sync::Arc;
use core::net::{IpAddr, SocketAddr};
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use core::time::Duration;
use std::io::ErrorKind;
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Instant, SystemTime};

use cabuya::auth::{Proof, Trust};
use cabuya::pairing::{self, Answered, Ended, PairingHost};
use coqui_peer::pair::{CodeAlphabet, PairingDesk, Pin};
use coqui_peer::{PeerId, TrustStore};
use coqui_transport::Channel as _;

use crate::lobby::Lobby;
use crate::wire::{PAIRED_WITHIN, PROOF_MESSAGE, PROOF_WITHIN, connect, over};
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

/// Where a pairing keeps the other's public key while it runs: a directory of its own, gone with it. Who is paired is
/// the caller's to keep.
struct Keys {
    dir: PathBuf,
    store: TrustStore,
}

impl Keys {
    fn new(beside: &Path) -> Result<Self, Error> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = beside.join(format!(
            "pairing-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        let store = TrustStore::open(&dir).map_err(failed)?;
        Ok(Self { dir, store })
    }
}

impl Drop for Keys {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Shows a PIN through `show` and waits at `listener` for the machine it is typed at, until it expires or `stop` is
/// raised. Answers that machine's id. `work` is a directory to keep its public key in meanwhile.
///
/// A PIN is good for one guess. A wrong one, which may be a stranger's, spends it and `show` gets another, [`MAX_PINS`]
/// in all.
///
/// # Errors
///
/// [`Error::Pairing`] when nobody paired; it says so when wrong PINs ended it, and from where the last came.
pub fn pair_answer(
    listener: &TcpListener,
    identity: &Identity,
    work: &Path,
    stop: &Arc<AtomicBool>,
    mut show: impl FnMut(Shown<'_>),
) -> Result<PeerId, Error> {
    let desk = Arc::new(Desk {
        identity: identity.clone(),
        keys: Keys::new(work)?,
        pins: pairing::desk().map_err(failed)?,
        lobby: Arc::default(),
    });
    listener.set_nonblocking(true).map_err(failed)?;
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
        let answered = desk.answer(listener, Instant::now() + left, stop);
        desk.pins.clear_pin();
        match answered? {
            Round::Paired(peer) => return Ok(peer),
            Round::Wrong(source) => {
                tracing::warn!(%source, "a wrong PIN was typed");
                last = Some(source);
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
    keys: Keys,
    pins: PairingDesk,
    lobby: Arc<Lobby<IpAddr>>,
}

/// How a PIN's time ended.
enum Round {
    Paired(PeerId),
    /// A wrong guess spent it; where that came from.
    Wrong(SocketAddr),
}

/// How often the wait looks at the clock, at `stop` and at what the connections report.
const POLL: Duration = Duration::from_millis(50);

impl Desk {
    /// Answers connections until one pairs, the PIN shown is spent, `until` passes or `stop` is raised.
    fn answer(
        self: &Arc<Self>,
        listener: &TcpListener,
        until: Instant,
        stop: &AtomicBool,
    ) -> Result<Round, Error> {
        let (report, reports) = mpsc::channel::<(SocketAddr, Result<PeerId, Failed>)>();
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
                        tracing::warn!(%source, "a pairing failed: {why}");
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
            match listener.accept() {
                // With no PIN shown it is closed at once: kept, its old PIN would spend the next one.
                Ok(_) if spent => {}
                Ok((stream, source)) => {
                    // Seated here and not on its thread: the order they came in says which one is the oldest.
                    let Some(seated) = self.lobby.enter_tcp(&stream, source) else {
                        tracing::warn!(%source, "a connection was closed: it could not be used");
                        continue;
                    };
                    let (desk, report) = (Arc::clone(self), report.clone());
                    running += 1;
                    std::thread::spawn(move || {
                        let paired = desk.one(stream, source);
                        drop(seated);
                        let _ = report.send((source, paired));
                    });
                }
                Err(error) => {
                    if error.kind() != ErrorKind::WouldBlock {
                        tracing::warn!("a connection was not accepted: {}", error.kind());
                    }
                    std::thread::sleep(POLL);
                }
            }
        }
    }

    /// Pairs with the machine at the other end of `stream`.
    fn one(&self, stream: TcpStream, source: SocketAddr) -> Result<PeerId, Failed> {
        let other = |why: String| Failed {
            pairing: false,
            why,
        };
        stream
            .set_nonblocking(false)
            .map_err(|error| other(error.kind().to_string()))?;
        let wire = over(stream).map_err(|error| other(error.to_string()))?;
        // This listener only pairs: a machine that proves itself instead is turned away.
        let proof = Proof::builder(self.identity.0.clone())
            .initiators(Trust::pinned(Vec::<PeerId>::new()))
            .build()
            .map_err(|error| other(error.to_string()))?;
        let host = PairingHost {
            identity: &self.identity.0,
            store: &self.keys.store,
            desk: &self.pins,
        };
        let answered = pairing::answer(
            &wire,
            &proof,
            PROOF_MESSAGE,
            Some(host),
            Some(source),
            PAIRED_WITHIN,
        );
        wire.close();
        match answered {
            Ok(Answered::Paired(paired)) => Ok(paired.peer.id()),
            Ok(_) => Err(other("it did not ask to pair".to_owned())),
            Err(error) => Err(Failed {
                pairing: error.pairing,
                why: error.to_string(),
            }),
        }
    }
}

/// Why a connection did not pair, and whether it asked to.
struct Failed {
    pairing: bool,
    why: String,
}

/// Pairs with the machine that shows `pin` at `address` and answers its id. `work` is as in [`pair_answer`].
///
/// # Errors
///
/// [`Error::Unreachable`]; [`Error::Pairing`] for a PIN that is not one, is wrong or is spent.
pub fn pair_join(
    address: &str,
    identity: &Identity,
    pin: &str,
    work: &Path,
) -> Result<PeerId, Error> {
    let pin =
        Pin::parse(&CodeAlphabet::pin(), pin.trim()).map_err(|_| failed("that is not a PIN"))?;
    let keys = Keys::new(work)?;
    let wire = connect(address)?;
    let paired = pairing::join_shared(&wire, &identity.0, pin, &keys.store, PROOF_WITHIN);
    wire.close();
    paired.map(|paired| paired.peer.id()).map_err(failed)
}
