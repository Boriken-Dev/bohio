//! The Secret Service on the session bus (GNOME Keyring, KWallet).
//!
//! The store crate prompts and waits inside any call on a locked collection, and a bus with no service on it can
//! make a call wait for the bus's own time-out. So before a call this reads the default collection's `Locked`
//! property (a property read: no item is opened and nothing is prompted), answers at once when there is no service
//! or the collection is locked, and bounds the call itself, because the collection can lock between the two.
//! What it learns is kept for a short time so a run of calls does not connect each time.

use alloc::sync::Arc;
use core::time::Duration;
use std::io::{self, Read as _, Write as _};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::mpsc;
use std::time::Instant;

use futures_util::StreamExt as _;
use secret_service::blocking::SecretService;
use secret_service::{EncryptionType, Error as SsError};
use zbus::{Connection, OwnedObjectPath, OwnedVariant, Proxy};
use zeroize::Zeroizing;

use crate::vault::{Fault, Requested, Standing};
use crate::window::{Asking, Window};

/// How long reading the collection's lock may take before the service counts as not there.
const PROBE_LIMIT: Duration = Duration::from_secs(3);
/// How long a service found missing is believed to be missing.
const ABSENT_FOR: Duration = Duration::from_secs(10);
/// How long an open collection is believed to stay open.
const OPEN_FOR: Duration = Duration::from_secs(2);

const SERVICE: &str = "org.freedesktop.secrets";
const SERVICE_PATH: &str = "/org/freedesktop/secrets";

/// How long GNOME Keyring may take to answer a password.
const CONTROL_LIMIT: Duration = Duration::from_secs(20);
/// Its control socket's word for "unlock the login keyring with this password, or make it".
const CONTROL_UNLOCK: u32 = 1;

const NO_SERVICE: &str = "there is no Secret Service on the session bus";

/// What one instance has seen of the bus, and the window it asked for.
#[derive(Debug, Default)]
pub(crate) struct Native {
    seen: Mutex<Seen>,
    window: Arc<Window>,
}

#[derive(Debug, Default)]
struct Seen {
    absent_until: Option<Instant>,
    open_until: Option<Instant>,
}

/// Where a running GNOME Keyring takes a password, as a login gives it one. The Secret Service itself has no call for that.
fn control_socket() -> Option<PathBuf> {
    let named = std::env::var_os("GNOME_KEYRING_CONTROL").map(PathBuf::from);
    let usual = std::env::var_os("XDG_RUNTIME_DIR").map(|dir| PathBuf::from(dir).join("keyring"));
    [named, usual]
        .into_iter()
        .flatten()
        .map(|dir| dir.join("control"))
        .find(|socket| socket.exists())
}

/// Gives the daemon at `socket` the password and answers its result: 0 opened, 1 denied. A message is its length, the
/// request and each argument behind its own length, the numbers big-endian, after one byte that carries who asks.
fn hand_over(socket: &Path, password: &str) -> io::Result<u32> {
    let too_long = |_| io::Error::from(io::ErrorKind::InvalidInput);
    let length = u32::try_from(password.len()).map_err(too_long)?;
    let whole = length.checked_add(12).ok_or(io::ErrorKind::InvalidInput)?;
    let mut message = Zeroizing::new(Vec::with_capacity(password.len() + 13));
    message.push(0);
    for number in [whole, CONTROL_UNLOCK, length] {
        message.extend_from_slice(&number.to_be_bytes());
    }
    message.extend_from_slice(password.as_bytes());
    let mut stream = UnixStream::connect(socket)?;
    stream.set_read_timeout(Some(CONTROL_LIMIT))?;
    stream.set_write_timeout(Some(CONTROL_LIMIT))?;
    stream.write_all(&message)?;
    let mut answer = [0; 8];
    stream.read_exact(&mut answer)?;
    let [.., a, b, c, d] = answer;
    Ok(u32::from_be_bytes([a, b, c, d]))
}

/// Reads the default collection's lock on a connection of its own.
fn read_standing() -> Result<Standing, Fault> {
    let unavailable = || Fault::Unavailable(NO_SERVICE.to_owned());
    let service = SecretService::connect(EncryptionType::Plain).map_err(|_| unavailable())?;
    match service.get_collection_by_alias("default") {
        Ok(collection) => match collection.is_locked() {
            Ok(true) => Ok(Standing::Locked),
            Ok(false) => Ok(Standing::Open),
            Err(_) => Err(unavailable()),
        },
        Err(SsError::NoResult) => Ok(Standing::NoKeyring),
        Err(_) => Err(unavailable()),
    }
}

/// Asks the system to unlock the default collection and waits for the person: whether it was opened. Says when the
/// system has the request for its window, which the store crate has no way to tell.
async fn unlock_collection(asking: &Asking) -> zbus::Result<bool> {
    let bus = Connection::session().await?;
    let service = Proxy::new(
        &bus,
        SERVICE,
        SERVICE_PATH,
        "org.freedesktop.Secret.Service",
    )
    .await?;
    let collection: OwnedObjectPath = service.call("ReadAlias", &"default").await?;
    let (opened, prompt): (Vec<OwnedObjectPath>, OwnedObjectPath) =
        service.call("Unlock", &(vec![&collection],)).await?;
    if opened.contains(&collection) {
        return Ok(true);
    }
    let prompt = Proxy::new(&bus, SERVICE, prompt, "org.freedesktop.Secret.Prompt").await?;
    let mut completed = prompt.receive_signal("Completed").await?;
    // No window of ours for the system's to stand before.
    prompt.call::<_, _, ()>("Prompt", &"").await?;
    asking.made();
    let Some(message) = completed.next().await else {
        return Ok(false);
    };
    let (dismissed, _result): (bool, OwnedVariant) = message.body().deserialize()?;
    Ok(!dismissed)
}

impl Native {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Runs `work` on a thread of its own and waits `limit` for it; past that the call did not answer and the
    /// thread is left to end by itself.
    pub(crate) fn limited<T: Send + 'static>(
        &self,
        limit: Duration,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, Fault> {
        let (sender, receiver) = mpsc::channel();
        std::thread::Builder::new()
            .name("guacara-secret-service".to_owned())
            .spawn(move || {
                let _ = sender.send(work());
            })
            .map_err(|_| Fault::Damaged("a thread for the store could not be started"))?;
        receiver.recv_timeout(limit).map_err(|_| Fault::Unreachable)
    }

    /// Whether a call to the store may go ahead: not when there is no service or the collection is locked, which
    /// the call would otherwise wait on.
    pub(crate) fn before_call(&self) -> Result<(), Fault> {
        match self.is_locked()? {
            Standing::Open | Standing::Unknown => Ok(()),
            Standing::Locked | Standing::NoKeyring => Err(Fault::Locked),
        }
    }

    fn seen(&self) -> std::sync::MutexGuard<'_, Seen> {
        self.seen
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn is_locked(&self) -> Result<Standing, Fault> {
        let now = Instant::now();
        {
            let seen = self.seen();
            if seen.absent_until.is_some_and(|until| now < until) {
                return Err(Fault::Unavailable(NO_SERVICE.to_owned()));
            }
            if seen.open_until.is_some_and(|until| now < until) {
                return Ok(Standing::Open);
            }
        }
        // A service that does not answer in time is as good as none.
        let read = self
            .limited(PROBE_LIMIT, read_standing)
            .unwrap_or_else(|_| Err(Fault::Unavailable(NO_SERVICE.to_owned())));
        let mut seen = self.seen();
        match &read {
            Err(Fault::Unavailable(_)) => seen.absent_until = Some(now + ABSENT_FOR),
            Ok(Standing::Open) => {
                seen.absent_until = None;
                seen.open_until = Some(now + OPEN_FOR);
            }
            _ => {
                seen.absent_until = None;
                seen.open_until = None;
            }
        }
        read
    }

    pub(crate) fn takes_password(&self) -> bool {
        control_socket().is_some()
    }

    pub(crate) fn open_with(&self, password: &str) -> Result<(), Fault> {
        let socket = control_socket().ok_or(Fault::Unreachable)?;
        match hand_over(&socket, password) {
            // Opened, or not its password: which of the two is asked of the store.
            Ok(0 | 1) => Ok(()),
            _ => Err(Fault::Unreachable),
        }
    }

    pub(crate) fn look_again(&self) {
        *self.seen() = Seen::default();
    }

    pub(crate) fn request_unlock(&self) -> Result<Requested, Fault> {
        match self.is_locked()? {
            Standing::Open => Ok(Requested::Open),
            // No keyring: the first password a person gives makes one, when the store is next written.
            Standing::NoKeyring | Standing::Unknown => Ok(Requested::ByUse),
            Standing::Locked => self
                .window
                .request(|asking| zruntime::block_on(unlock_collection(asking)).unwrap_or(false)),
        }
    }
}
