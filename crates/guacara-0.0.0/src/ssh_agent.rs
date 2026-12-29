//! An SSH agent over the keys the instances hold: what `ssh`, `git` and `ssh-add -l` talk to through `SSH_AUTH_SOCK`.
//!
//! It answers two requests of the agent protocol, listing keys and signing, and refuses every other (adding,
//! removing, locking, extensions). Which keys it offers is [`SshAgentSettings`]: none until the settings name them. A
//! private key is read for one signature and never leaves the process, and nothing is signed with SHA-1 but where an instance's settings say so.
//!
//! [`SshAgent::answer`] is the protocol over one message, wherever it came from; [`serve`] runs it on a Unix socket or
//! a Windows named pipe that only this user can open.

use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use core::time::Duration;
use std::io::{self, ErrorKind, Read as _, Write as _};
use std::path::Path;
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use coqui_transport_pipe::{BuildError, Listener, PipeName, Stream};
use guacara_api::question::{MAX_TEXT, plain};
use guacara_api::{Caller, Outcome, Signing};
use ssh_agent_lib::proto::{Identity, PublicCredential, Request, Response, SignRequest};
use ssh_encoding::{Decode, Decoder, Encode};
use ssh_key::public::KeyData;
use ssh_key::{Algorithm, PublicKey, Signature};
use zeroize::Zeroizing;

use crate::agents::{is_beneath, names};
use crate::confirm::Confirmed;
use crate::settings::SshAgentSettings;
use crate::{Error, Guacara, KeyInfo};

/// The longest message taken, which is OpenSSH's own limit.
pub const MAX_MESSAGE: usize = 256 * 1024;
/// The most connections served at once on the local endpoint; one past it is closed.
pub const MAX_CONNECTIONS: usize = 32;
/// What the local endpoint's name begins with when none is configured.
const ENDPOINT: &str = "guacara-ssh-agent";

/// How often a waiting connection looks whether the agent was stopped.
const POLL: Duration = Duration::from_millis(250);
/// How long a message may take to come in once it began.
const MESSAGE_WITHIN: Duration = Duration::from_secs(10);

/// The number of a request this agent answers: `SSH_AGENTC_REQUEST_IDENTITIES` and `SSH_AGENTC_SIGN_REQUEST`.
const REQUEST_IDENTITIES: u8 = 11;
const SIGN_REQUEST: u8 = 13;
/// The flags of a sign request that ask an RSA key for SHA-256 and for SHA-512.
const RSA_SHA2_256: u32 = 2;
const RSA_SHA2_512: u32 = 4;

/// The agent over a library's keys.
pub struct SshAgent<'a> {
    guacara: &'a Guacara,
    settings: SshAgentSettings,
    caller: Caller,
    /// Whether keys of an instance that is itself another machine's are offered.
    relays: bool,
    /// Whether every use of every key is asked about, whatever the settings name.
    confirms: bool,
    /// Which of the keys the settings name are offered; absent, all.
    may: Option<May<'a>>,
    /// The keys last listed, so a signature does not list every item again.
    listed: Mutex<Vec<Offered>>,
}

type May<'a> = Box<dyn Fn(&str, &KeyInfo) -> bool + Send + Sync + 'a>;

#[derive(Clone)]
struct Offered {
    key: KeyInfo,
    public: PublicKey,
    /// Whether a person is asked about every use.
    confirm: bool,
}

impl core::fmt::Debug for SshAgent<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("SshAgent")
            .field("settings", &self.settings)
            .finish_non_exhaustive()
    }
}

/// `response` as the bytes that follow a message's length.
fn encoded(response: &Response) -> Vec<u8> {
    let mut bytes = Vec::new();
    if response.encode(&mut bytes).is_err() {
        return failure();
    }
    bytes
}

/// What every refused request is answered: `SSH_AGENT_FAILURE`, which says no more.
#[must_use]
pub fn failure() -> Vec<u8> {
    vec![Response::Failure.message_type()]
}

/// Whether `request` is one this agent answers: listing keys or signing.
#[must_use]
pub fn is_answered(request: &[u8]) -> bool {
    matches!(request.first(), Some(&REQUEST_IDENTITIES | &SIGN_REQUEST))
}

/// The algorithm a sign request asks for; `Err` for flags that ask for what is not made: an unknown one, or
/// none, which is SHA-1, without `sha1`.
fn algorithm(key: &KeyData, flags: u32, sha1: bool) -> Result<Option<&'static str>, &'static str> {
    if flags & !(RSA_SHA2_256 | RSA_SHA2_512) != 0 {
        return Err("a flag this agent does not know");
    }
    if !matches!(key, KeyData::Rsa(_)) {
        return Ok(None);
    }
    if flags & RSA_SHA2_512 != 0 {
        Ok(Some("rsa-sha2-512"))
    } else if flags & RSA_SHA2_256 != 0 {
        Ok(Some("rsa-sha2-256"))
    } else if sha1 {
        Ok(Some("ssh-rsa"))
    } else {
        Err("an RSA signature with SHA-1, which the vault's setting signs_sha1 does not allow")
    }
}

impl<'a> SshAgent<'a> {
    /// An agent over `guacara` that offers what `settings` name, asking its providers as `caller`. A key marked for
    /// confirmation is used only when `caller` is attended and the library has an [`Asker`](crate::Asker).
    #[must_use]
    pub fn new(guacara: &'a Guacara, settings: SshAgentSettings, caller: Caller) -> Self {
        Self {
            guacara,
            settings,
            caller,
            relays: true,
            confirms: false,
            may: None,
            listed: Mutex::default(),
        }
    }

    /// This, offering no key of an instance whose answers are another machine's, unless its settings pass on its keys.
    #[must_use]
    pub fn without_relaying(mut self) -> Self {
        self.relays = false;
        self
    }

    /// This, offering only the keys `may` lets: it is given the entry of the settings that found the key, and the key.
    #[cfg(feature = "peers")]
    pub(crate) fn only(mut self, may: impl Fn(&str, &KeyInfo) -> bool + Send + Sync + 'a) -> Self {
        self.may = Some(Box::new(may));
        self
    }

    /// This, asking a person about every use of every key when `every`; the keys the settings name are asked about
    /// either way.
    #[must_use]
    pub fn confirming_every_use(mut self, every: bool) -> Self {
        self.confirms = every;
        self
    }

    /// Answers one message of the agent protocol, given and answered without its length. `from` says who asks, in
    /// words a person reads when a key needs their word. What is refused, malformed or not known is answered
    /// `SSH_AGENT_FAILURE`.
    #[must_use]
    pub fn answer(&self, from: &str, request: &[u8]) -> Vec<u8> {
        // Decided by the number alone: a refused request may hold a private key, which is not worth decoding.
        if !is_answered(request) || request.len() > MAX_MESSAGE {
            tracing::info!(
                target: SERVED,
                from,
                kind = request.first(),
                outcome = "refused",
                "a request this agent does not answer"
            );
            return failure();
        }
        let decoded = Decoder::from_bytes(request)
            .ok()
            .and_then(|mut reader| Request::decode(&mut reader).ok().zip(Some(reader)))
            .filter(|(_, reader)| reader.is_finished());
        match decoded {
            Some((Request::RequestIdentities, _)) => self.identities(from),
            Some((Request::SignRequest(sign), _)) => self.sign(from, &sign),
            _ => {
                tracing::info!(target: SERVED, from, outcome = "refused", "a malformed request");
                failure()
            }
        }
    }

    /// The keys the settings offer now, each once.
    fn offered(&self) -> Vec<Offered> {
        let mut held: Vec<Offered> = Vec::new();
        for entry in &self.settings.keys {
            let (instance, item) = match entry.split_once('/') {
                Some((instance, item)) => (instance, Some(item)),
                None => (entry.as_str(), None),
            };
            if instance.is_empty() || item.is_some_and(str::is_empty) {
                continue;
            }
            if !self.relays && self.guacara.holds_back_keys(instance, &self.caller) {
                tracing::warn!(instance, "not offered: its items are another machine's");
                continue;
            }
            let beneath = item.filter(|item| is_beneath(item));
            let one = item.filter(|_| beneath.is_none());
            for key in self.guacara.public_keys(instance, one, &self.caller) {
                if beneath.is_some_and(|within| !key.item.starts_with(within)) {
                    continue;
                }
                let Ok(public) = PublicKey::from_openssh(&key.public_key) else {
                    continue;
                };
                if self.may.as_ref().is_some_and(|may| !may(entry, &key)) {
                    continue;
                }
                held.push(Offered {
                    key,
                    public,
                    confirm: self.confirms,
                });
            }
        }
        self.mark_confirmed(&mut held);
        let mut offered: Vec<Offered> = Vec::new();
        for key in held {
            match offered
                .iter_mut()
                .find(|other| other.public.key_data() == key.public.key_data())
            {
                // One key held twice is asked about when either is.
                Some(other) => other.confirm |= key.confirm,
                None => offered.push(key),
            }
        }
        self.listed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone_from(&offered);
        offered
    }

    /// Marks the keys `confirm` names. An entry that is no stored id may be meant for any key of its instance, and one
    /// that names no instance for any key: all of those are asked about. So is every key while an entry's instance does
    /// not answer: which key it names is not known, and another instance may offer the same one.
    fn mark_confirmed(&self, held: &mut [Offered]) {
        for entry in self.settings.confirm.iter().filter(|e| !e.is_empty()) {
            let (instance, item) = match entry.split_once('/') {
                Some((instance, item)) => (instance, Some(item)),
                None => (entry.as_str(), None),
            };
            let is_named =
                |key: &KeyInfo| names(core::slice::from_ref(entry), &key.instance, &key.item);
            let beneath = item.is_some_and(is_beneath);
            let names_none = beneath && !held.iter().any(|each| is_named(&each.key));
            let mut within = |marked: &dyn Fn(&KeyInfo) -> bool| {
                for each in held.iter_mut().filter(|each| marked(&each.key)) {
                    each.confirm = true;
                }
            };
            if !self.guacara.instances.contains_key(instance) {
                tracing::warn!(
                    entry,
                    "ssh_agent.confirm names no instance: every key is asked about"
                );
                within(&|_| true);
                continue;
            }
            let found = item.filter(|_| !beneath).map(|item| {
                self.guacara
                    .find(instance, item, &self.caller)
                    .map(|looked| looked.outcome)
            });
            let answers = match &found {
                Some(found) => matches!(
                    found,
                    Ok(Outcome::Done | Outcome::Missing | Outcome::Ambiguous)
                ),
                None => self
                    .guacara
                    .state(instance, &self.caller)
                    .is_ok_and(|lock| lock.state.is_unlocked()),
            };
            if !answers {
                tracing::warn!(
                    entry,
                    "ssh_agent.confirm names what does not answer now: every key is asked about"
                );
                within(&|_| true);
            } else if names_none {
                tracing::warn!(
                    entry,
                    "ssh_agent.confirm names a vault that holds no key offered: every key of the instance is asked about"
                );
                within(&|key| key.instance == instance);
            } else if found.is_none_or(|found| found.is_ok_and(|outcome| outcome.is_done())) {
                within(&is_named);
            } else {
                tracing::warn!(
                    entry,
                    "ssh_agent.confirm names no item by its stored id: every key of the instance is asked about"
                );
                within(&|key| key.instance == instance);
            }
        }
    }

    fn identities(&self, from: &str) -> Vec<u8> {
        let offered = self.offered();
        tracing::info!(target: SERVED, from, keys = offered.len(), outcome = "done", "keys listed");
        let identities = offered
            .into_iter()
            .map(|held| Identity {
                credential: PublicCredential::Key(held.public.key_data().clone()),
                comment: format!("{}/{}", held.key.instance, held.key.item),
            })
            .collect();
        encoded(&Response::IdentitiesAnswer(identities))
    }

    fn sign(&self, from: &str, request: &SignRequest) -> Vec<u8> {
        let PublicCredential::Key(wanted) = &request.credential else {
            tracing::info!(target: SERVED, from, outcome = "refused", "a certificate is not a key held here");
            return failure();
        };
        let known = |held: &Vec<Offered>| {
            held.iter()
                .find(|held| held.public.key_data() == wanted)
                .cloned()
        };
        let listed = known(&self.listed.lock().unwrap_or_else(PoisonError::into_inner));
        let Some(held) = listed.or_else(|| known(&self.offered())) else {
            tracing::info!(target: SERVED, from, outcome = "refused", "a key that is not offered");
            return failure();
        };
        let (instance, item) = (held.key.instance.as_str(), held.key.item.as_str());
        let record = |outcome: &str, why: &str| {
            tracing::info!(target: SERVED, from, instance, item, outcome, why, "a signature asked for");
        };
        let algorithm = match algorithm(wanted, request.flags, self.guacara.signs_sha1(instance)) {
            Ok(algorithm) => algorithm,
            Err(why) => {
                record("refused", why);
                return failure();
            }
        };
        if held.confirm {
            let name = plain(held.key.title.as_deref().unwrap_or(item), MAX_TEXT);
            let asked = self.guacara.confirm(
                &self.caller,
                format!("Sign with the SSH key {name:?} of {instance:?}?"),
                instance,
                item,
                format!("asked by {}", plain(from, MAX_TEXT)),
            );
            if asked != Confirmed::Yes {
                record("refused", asked.why());
                return failure();
            }
        }
        let mut signing = Signing::new(item, &request.data, self.caller.clone());
        signing.algorithm = algorithm.map(str::to_owned);
        let signed = match self.guacara.sign(instance, signing) {
            Ok(signed) => signed,
            Err(error) => {
                record("failed", &error.to_string());
                return failure();
            }
        };
        let (Outcome::Done, Some(name), Some(bytes)) =
            (&signed.outcome, &signed.algorithm, &signed.signature)
        else {
            record(
                &format!("{:?}", signed.outcome),
                signed.why.as_deref().unwrap_or_default(),
            );
            return failure();
        };
        let signature = Algorithm::new(name)
            .ok()
            .and_then(|algorithm| Signature::new(algorithm, bytes.to_vec()).ok());
        match signature {
            Some(signature) => {
                record("done", "");
                encoded(&Response::SignResponse(signature))
            }
            None => {
                record("failed", "the provider's signature is not well formed");
                failure()
            }
        }
    }
}

/// The target of the event every served request leaves: who asked, for what and how it ended, never a value.
pub(crate) const SERVED: &str = "guacara::served";

/// Listens at `endpoint` (a socket's path, or `\\.\pipe\NAME` on Windows), or at the default when absent. Only this
/// user can connect: the socket has the mode 0600 and is refused in a directory others write to, and the pipe's
/// descriptor names this user alone and refuses clients from other machines.
///
/// # Errors
///
/// [`Error::Serve`] when the name is no endpoint, is taken or cannot be made.
pub fn listen(endpoint: Option<&Path>) -> Result<Listener, Error> {
    let failed = |error: &dyn core::fmt::Display| Error::Serve {
        why: format!("the SSH agent's endpoint: {error}"),
    };
    let name = match endpoint {
        Some(path) => PipeName::at(path),
        None => own_endpoint(),
    }
    .map_err(|error| failed(&error))?;
    let taken = format!(
        "another program already answers at {}",
        name.path().display()
    );
    Listener::builder()
        .name(name)
        .read_timeout(POLL)
        .write_timeout(MESSAGE_WITHIN)
        .build()
        .map_err(|error| match error {
            BuildError::Failed(coqui_transport_pipe::Error::NameTaken) => failed(&taken),
            error => failed(&error),
        })
}

/// Serves the agent protocol on `listener` until `stop` is raised: each connection on a thread of its own, one message
/// at a time, each given to `answer` with who asks. A message past [`MAX_MESSAGE`] or one that stalls ends its
/// connection.
pub fn serve(
    listener: &Listener,
    stop: &AtomicBool,
    answer: &(dyn Fn(&str, &[u8]) -> Vec<u8> + Sync),
) {
    let running = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        while !stop.load(Ordering::SeqCst) {
            let stream = match listener.accept_timeout(Some(POLL)) {
                Ok(stream) => stream,
                Err(coqui_transport_pipe::Error::TimedOut) => continue,
                Err(error) => {
                    tracing::warn!("a connection was not accepted: {error}");
                    std::thread::sleep(POLL);
                    continue;
                }
            };
            if running.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
                running.fetch_sub(1, Ordering::SeqCst);
                tracing::warn!("a connection was closed: too many at once");
                continue;
            }
            let running = &running;
            scope.spawn(move || {
                connection(&stream, stop, answer);
                running.fetch_sub(1, Ordering::SeqCst);
            });
        }
    });
}

fn connection(
    stream: &Stream,
    stop: &AtomicBool,
    answer: &(dyn Fn(&str, &[u8]) -> Vec<u8> + Sync),
) {
    // The listener lets only this user in; a peer that cannot be told to be this user is turned away all the same.
    let Ok(peer) = stream.peer() else { return };
    if !matches!(peer.is_current_user(), Ok(Some(true))) {
        tracing::warn!("a connection of another user was closed");
        return;
    }
    let from = match peer.process {
        Some(pid) => format!("a program of yours (process {pid})"),
        None => "a program of yours".to_owned(),
    };
    while let Some(request) = message(stream, stop) {
        let answer = answer(&from, &request);
        let Ok(length) = u32::try_from(answer.len()) else {
            return;
        };
        let mut framed = length.to_be_bytes().to_vec();
        framed.extend_from_slice(&answer);
        let mut writer = stream;
        if writer.write_all(&framed).is_err() || writer.flush().is_err() {
            return;
        }
    }
}

/// The next message, without its length; `None` when the connection ends, stalls or sends one that is empty or too long.
fn message(stream: &Stream, stop: &AtomicBool) -> Option<Zeroizing<Vec<u8>>> {
    let mut length = [0_u8; 4];
    let mut began = None;
    fill(stream, stop, &mut length, &mut began)?;
    let length = usize::try_from(u32::from_be_bytes(length)).ok()?;
    if length == 0 || length > MAX_MESSAGE {
        tracing::warn!(length, "a connection was closed: a message of that length");
        return None;
    }
    let mut body = Zeroizing::new(vec![0_u8; length]);
    fill(stream, stop, &mut body, &mut began)?;
    Some(body)
}

/// Fills `buffer`, waiting without end for a message's first byte and [`MESSAGE_WITHIN`] for the rest.
fn fill(
    mut stream: &Stream,
    stop: &AtomicBool,
    buffer: &mut [u8],
    began: &mut Option<Instant>,
) -> Option<()> {
    let mut at = 0;
    while at < buffer.len() {
        if stop.load(Ordering::SeqCst)
            || began.is_some_and(|began| began.elapsed() > MESSAGE_WITHIN)
        {
            return None;
        }
        match stream.read(&mut buffer[at..]) {
            Ok(0) => return None,
            Ok(read) => {
                at += read;
                began.get_or_insert_with(Instant::now);
            }
            Err(error) if waiting(&error) => {}
            Err(_) => return None,
        }
    }
    Some(())
}

fn waiting(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::TimedOut | ErrorKind::WouldBlock | ErrorKind::Interrupted
    )
}

/// This user's own endpoint: `\\.\pipe\guacara-ssh-agent-<SID>` on Windows, where every user of the machine sees one set
/// of names, and `guacara-ssh-agent.sock` in the user's runtime directory elsewhere.
fn own_endpoint() -> Result<PipeName, coqui_transport_pipe::Error> {
    if cfg!(windows) {
        let user = coqui_transport_pipe::current_user()?;
        return PipeName::named(&format!("{ENDPOINT}-{user}"));
    }
    PipeName::named(ENDPOINT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_endpoint_is_this_users_own() {
        #[cfg(windows)]
        {
            let user = coqui_transport_pipe::current_user().unwrap().to_string();
            assert!(user.starts_with("S-1-"), "{user}");
            let name = own_endpoint().unwrap().path().display().to_string();
            let expected = format!(r"\\.\pipe\guacara-ssh-agent-{}", user.to_lowercase());
            assert_eq!(name, expected);
        }
        #[cfg(unix)]
        if let Ok(name) = own_endpoint() {
            assert!(name.path().ends_with("guacara-ssh-agent.sock"));
            assert!(name.path().is_absolute());
        }
    }
}
