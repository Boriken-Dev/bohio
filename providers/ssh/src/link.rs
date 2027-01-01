// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The connection to one host: the runtime that drives it, the host-key check, the login and the channels.

use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use bohio_api::guatiao::Status;
use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::{Asker, Identity, Question, unavailable};
use russh::client::{self, AuthResult, Handle, Msg};
use russh::keys::{
    Algorithm, HashAlg, PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate, load_secret_key,
};
use russh::{Channel, ChannelOpenFailure, MethodSet, Preferred, cipher, kex, mac};
use tokio::runtime::Runtime;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::asking::{Account, Asking, Unanswered};
use crate::forward::Forward;
use crate::known::{Known, Says};
use crate::reverse::Reverse;
use crate::settings::{HostKeyCheck, Settings, home};

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn refuse(status: Status, message: impl core::fmt::Display) -> ProviderError {
    ProviderError::new(status, &message.to_string())
}

/// The runtime a source's connection runs on. Dropping the last holder stops it without waiting for tasks.
pub(crate) struct Rt(Option<Runtime>);

impl Rt {
    pub(crate) fn new(threads: usize) -> Result<Arc<Self>, ProviderError> {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(threads)
            .thread_name("bohio-ssh")
            .enable_all()
            .build()
            .map(|runtime| Arc::new(Self(Some(runtime))))
            .map_err(|_| refuse(Status::GUATIAO_ERR_INTERNAL, "the runtime could not start"))
    }

    pub(crate) fn handle(&self) -> tokio::runtime::Handle {
        self.0
            .as_ref()
            .map(Runtime::handle)
            .cloned()
            .unwrap_or_else(|| unreachable!("a runtime is taken only when it is dropped"))
    }

    /// Runs `future` to its end on the calling thread, which may be one of a host's own runtime but not of this one.
    pub(crate) fn block_on<F: Future>(&self, future: F) -> F::Output {
        let handle = self.handle();
        let _entered = handle.enter();
        bohio_api::wait_for(tokio::task::unconstrained(future))
    }
}

impl Drop for Rt {
    fn drop(&mut self) {
        if let Some(runtime) = self.0.take() {
            runtime.shutdown_background();
        }
    }
}

/// What the handler and the link share across reconnects: the key trusted at first contact, and why a handshake was
/// refused.
#[derive(Default)]
pub(crate) struct HostKeys {
    pub(crate) trusted: Mutex<Option<String>>,
    /// The key whoever opened this link accepted when asked.
    accepted: Mutex<Option<String>>,
    refusal: Mutex<Option<String>>,
    /// What the host said before the login.
    said: Mutex<String>,
}

/// The most characters kept of what a host says before the login.
const MAX_BANNER: usize = 4096;

pub(crate) struct Client {
    settings: Arc<Settings>,
    keys: Arc<HostKeys>,
    forward: Option<Arc<Forward>>,
    reverse: Arc<Reverse>,
    /// Who can be asked whether the host is the one that is meant.
    asking: Option<Arc<Asking>>,
}

/// Why a host's key is not accepted.
enum NoKey {
    /// Nothing says whose it is: a person may know.
    Unknown(String),
    /// It is not the key the host is known by.
    Wrong(String),
}

/// The SHA-256 of the public key blob, as `sha256:HEX`.
pub(crate) fn fingerprint(key: &PublicKey) -> String {
    let digest = key.fingerprint(HashAlg::Sha256);
    let mut text = String::from("sha256:");
    for byte in digest.as_bytes() {
        text.push_str(&format!("{byte:02x}"));
    }
    text
}

impl Client {
    fn verdict(&self, key: &PublicKey) -> Result<(), NoKey> {
        let settings = &self.settings;
        let presented = fingerprint(key);
        if settings.check == HostKeyCheck::Off {
            return Ok(());
        }
        if let Some(pin) = &settings.pin {
            return if *pin == presented {
                Ok(())
            } else {
                Err(NoKey::Wrong(format!(
                    "the host presented key {presented}, which is not the pinned {pin}"
                )))
            };
        }
        if let Some(accepted) = lock(&self.keys.accepted).as_deref() {
            return if accepted == presented {
                Ok(())
            } else {
                Err(NoKey::Wrong(format!(
                    "the host presented key {presented}, which is not the {accepted} accepted before"
                )))
            };
        }
        let path = &settings.known_hosts;
        let known = Known::read(path, &settings.host, settings.port);
        let unreadable = known.as_ref().err().map(ToString::to_string);
        let others = match known.unwrap_or_default().says(key) {
            Says::Known => return Ok(()),
            Says::Revoked(line) => {
                return Err(NoKey::Wrong(format!(
                    "the host presented key {presented}, which line {line} of {} says is revoked",
                    path.display()
                )));
            }
            Says::Changed(line) => {
                return Err(NoKey::Wrong(format!(
                    "the host presented key {presented}, which is not the key line {line} of {} holds for it; if its owner changed the key, `ssh-keygen -R \"{}\" -f \"{}\"` forgets the old one",
                    path.display(),
                    crate::known::name_of(&settings.host, settings.port),
                    path.display()
                )));
            }
            Says::Unlisted(others) => others,
        };
        if settings.check == HostKeyCheck::Tofu {
            // First contact means no entry at all: a host the file lists under another key (or key type) is not new, and a
            // file that cannot be read cannot say that it is.
            if let Some(why) = unreadable {
                return Err(NoKey::Wrong(format!(
                    "{} cannot be read ({why}), so trust on first use cannot tell whether the host is known",
                    path.display()
                )));
            }
            if !others.is_empty() {
                let lines: Vec<String> = others.iter().map(ToString::to_string).collect();
                return Err(NoKey::Wrong(format!(
                    "the host presented key {presented}, but line {} of {} lists another key for it; trust on first use accepts only a host the file does not list",
                    lines.join(", "),
                    path.display()
                )));
            }
            let mut trusted = lock(&self.keys.trusted);
            return match trusted.as_deref() {
                None => {
                    *trusted = Some(presented);
                    Ok(())
                }
                Some(known) if known == presented => Ok(()),
                Some(known) => Err(NoKey::Wrong(format!(
                    "the host presented key {presented}, which is not the {known} trusted at first contact"
                ))),
            };
        }
        if settings.known_hosts.as_os_str().is_empty() {
            return Err(NoKey::Unknown(format!(
                "the host presented key {presented}, and the node has no home directory to find a known_hosts file in; set `known_hosts` or pin it with `host_key = \"{presented}\"` (after checking it with the host's owner)"
            )));
        }
        Err(NoKey::Unknown(format!(
            "the host presented key {presented}, which neither `host_key` nor {} holds for it; pin it with `host_key = \"{presented}\"` (after checking it with the host's owner), add it to known_hosts, or set host_key_check = \"tofu\" to trust it at first contact",
            settings.known_hosts.display()
        )))
    }

    /// Asks whether the host with `key`, which nothing here knows, is the one that is meant.
    async fn accepts(&self, asking: &Asking, key: &PublicKey) -> Result<bool, &'static str> {
        let settings = &self.settings;
        let presented = fingerprint(key);
        let mut identity = Identity::new(
            &format!("{}:{}", settings.host, settings.port),
            key.algorithm().as_str(),
            &presented,
        );
        identity.shown = Some(key.fingerprint(HashAlg::Sha256).to_string());
        let mut question = Question::identity("Is this the machine that is meant?", identity);
        let known = Known::read(&settings.known_hosts, &settings.host, settings.port);
        if let Says::Unlisted(others) = known.unwrap_or_default().says(key)
            && let Some(line) = others.first()
        {
            question = question.detail(&format!(
                "Line {line} of {} holds a key of another kind for it",
                settings.known_hosts.display()
            ));
        }
        match asking.put(question.clone(), || false).await {
            Ok(values) if question.trusts(&values) => {
                *lock(&self.keys.accepted) = Some(presented);
                Ok(true)
            }
            Ok(_) | Err(Unanswered::Declined) => Ok(false),
            Err(Unanswered::Over(why)) => Err(why),
        }
    }
}

impl client::Handler for Client {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let key = server_public_key.public_key();
        // The connection outlives the opening it was made for, and only that one is asked.
        let asking = self.asking.take();
        let reason = match (self.verdict(&key), asking) {
            (Ok(()), _) => return Ok(true),
            (Err(NoKey::Unknown(reason)), Some(asking)) => {
                match self.accepts(&asking, &key).await {
                    Ok(true) => return Ok(true),
                    Ok(false) => reason,
                    Err(why) => format!("{why}: {reason}"),
                }
            }
            (Err(NoKey::Unknown(reason) | NoKey::Wrong(reason)), _) => reason,
        };
        *lock(&self.keys.refusal) = Some(reason);
        Ok(false)
    }

    async fn auth_banner(
        &mut self,
        banner: &str,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        let mut said = lock(&self.keys.said);
        // A host may send any number of these; what is kept of them is what a person would read.
        let room = MAX_BANNER.saturating_sub(said.len());
        said.extend(banner.chars().take(room));
        Ok(())
    }

    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: Channel<Msg>,
        _connected_address: &str,
        connected_port: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        // A port nobody asked for is refused: dropping the reply tells the host no.
        let Some(target) = self.reverse.target(connected_port) else {
            return Ok(());
        };
        reply.accept().await;
        tokio::spawn(async move {
            if let Ok(mut near) = tokio::net::TcpStream::connect(&target).await {
                let mut far = channel.into_stream();
                let _ = tokio::io::copy_bidirectional(&mut far, &mut near).await;
            }
        });
        Ok(())
    }

    async fn server_channel_open_x11(
        &mut self,
        channel: Channel<Msg>,
        originator_address: &str,
        originator_port: u32,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        // Without forwarding, or past its limit, the reply is dropped and the host is told no.
        let Some(forward) = self.forward.clone() else {
            return Ok(());
        };
        let Ok(permit) = Arc::clone(&forward.slots).try_acquire_owned() else {
            tracing::warn!(
                "ssh source: an X connection from {originator_address}:{originator_port} was refused: x11_max_connections are open"
            );
            return Ok(());
        };
        reply.accept().await;
        tokio::spawn(async move {
            if let Err(why) = forward.relay(channel).await {
                tracing::warn!("ssh source: a forwarded X connection ended: {why}");
            }
            drop(permit);
        });
        Ok(())
    }
}

/// One authenticated connection.
pub(crate) struct Conn {
    pub(crate) handle: Handle<Client>,
}

impl Conn {
    pub(crate) fn is_closed(&self) -> bool {
        self.handle.is_closed()
    }
}

struct State {
    conn: Option<Arc<Conn>>,
    /// When and why the latest connect failed.
    failed: Option<(Instant, String)>,
    /// A connection was made and then lost, and `reconnect` is off.
    lost: bool,
}

/// Everything one source needs to reach its host.
pub(crate) struct Link {
    pub(crate) settings: Arc<Settings>,
    pub(crate) rt: Arc<Rt>,
    pub(crate) keys: Arc<HostKeys>,
    /// The reverse forwards the host listens for, kept across reconnects.
    pub(crate) reverse: Arc<Reverse>,
    state: tokio::sync::Mutex<State>,
    /// What the latest login probe of the system's ssh client found, and when: one probe at a time, kept `probe_every`.
    pub(crate) probed: tokio::sync::Mutex<Option<(Instant, Result<(), String>)>>,
    permits: Arc<Semaphore>,
    /// What X forwarding needs; `None` when the source does not forward.
    pub(crate) forward: Option<Arc<Forward>>,
    /// Whom every connection of this link asks; a link without one asks nobody unless an opening brings its own.
    owner: Option<Arc<Object<dyn Asker>>>,
    /// What only that owner should read of the last connection that was not made.
    trouble: Mutex<Option<String>>,
}

/// A session channel, and the slot it holds in the source's `max_channels` until it is let go.
pub(crate) struct Slot {
    pub(crate) channel: Channel<Msg>,
    pub(crate) permit: OwnedSemaphorePermit,
}

impl Link {
    pub(crate) fn new(settings: Settings, rt: Arc<Rt>) -> Arc<Self> {
        Self::owned(settings, rt, None)
    }

    /// A link whose connections ask `owner`, whatever they are made for.
    pub(crate) fn owned(
        settings: Settings,
        rt: Arc<Rt>,
        owner: Option<Arc<Object<dyn Asker>>>,
    ) -> Arc<Self> {
        let permits = Arc::new(Semaphore::new(settings.max_channels));
        let forward = Forward::new(&settings);
        Arc::new(Self {
            settings: Arc::new(settings),
            rt,
            keys: Arc::new(HostKeys::default()),
            reverse: Arc::new(Reverse::default()),
            state: tokio::sync::Mutex::new(State {
                conn: None,
                failed: None,
                lost: false,
            }),
            probed: tokio::sync::Mutex::new(None),
            permits,
            forward,
            owner,
            trouble: Mutex::default(),
        })
    }

    /// Whether its connections ask somebody of their own accord.
    pub(crate) fn is_attended(&self) -> bool {
        self.owner.is_some()
    }

    /// `host:port`, for messages. Whoever uses an attended link need not know where it leads.
    pub(crate) fn target(&self) -> String {
        if self.is_attended() {
            return "the machine".to_owned();
        }
        self.address()
    }

    fn address(&self) -> String {
        format!("{}:{}", self.settings.host, self.settings.port)
    }

    /// What kept the last connection from being made, in full, once.
    pub(crate) fn trouble(&self) -> Option<String> {
        lock(&self.trouble).take()
    }

    /// Why nothing can be done with the host now, as far as that is known without asking it.
    pub(crate) fn known_away(&self) -> Option<String> {
        // Somebody connects at this moment.
        let state = self.state.try_lock().ok()?;
        let (when, why) = state.failed.as_ref()?;
        (when.elapsed() < self.settings.reconnect_after).then(|| self.told(why, false))
    }

    /// `why` no connection was made, as whoever uses the link reads it. Of an attended link only its owner is told of
    /// accounts, keys, files and addresses.
    fn told(&self, why: &str, refused: bool) -> String {
        match (self.is_attended(), refused) {
            (false, _) => why.to_owned(),
            (true, true) => {
                "the machine let nobody in: what it asked was not answered, or not rightly"
                    .to_owned()
            }
            (true, false) => "the machine cannot be opened now".to_owned(),
        }
    }

    /// The live connection, made when there is none.
    pub(crate) async fn conn(&self) -> Result<Arc<Conn>, ProviderError> {
        self.conn_for(None).await
    }

    /// The live connection, made when there is none by asking `asking` what is needed for it. What was made with an answer
    /// serves whoever this link is for, so a link that is shared is never given an `asking`.
    pub(crate) async fn conn_for(
        &self,
        asking: Option<&Arc<Asking>>,
    ) -> Result<Arc<Conn>, ProviderError> {
        let mut state = self.state.lock().await;
        if let Some(conn) = &state.conn {
            if !conn.is_closed() {
                return Ok(Arc::clone(conn));
            }
            state.conn = None;
            if !self.settings.reconnect {
                state.lost = true;
            }
        }
        if state.lost {
            return Err(unavailable(&format!(
                "{}: the connection was lost and `reconnect` is off",
                self.target()
            )));
        }
        if asking.is_none()
            && let Some((when, why)) = &state.failed
            && when.elapsed() < self.settings.reconnect_after
        {
            return Err(unavailable(&self.told(why, false)));
        }
        let own = match (asking, &self.owner) {
            (None, Some(owner)) => Some(Arc::new(Asking::of(Arc::clone(owner)))),
            _ => None,
        };
        let asked = asking.or(own.as_ref());
        match self.connect(asked).await {
            Ok(conn) => {
                let conn = Arc::new(conn);
                // A remade connection asks the host to listen again for every reverse forward still open. A port the
                // host will not give back leaves that forward closed, as a dropped link does.
                for (host, port) in self.reverse.listening() {
                    let _ = conn.handle.tcpip_forward(host, port).await;
                }
                state.conn = Some(Arc::clone(&conn));
                state.failed = None;
                Ok(conn)
            }
            Err(why) if asked.is_some_and(|asked| asked.refused()) => {
                let told = self.told(&why, true);
                if self.is_attended() {
                    *lock(&self.trouble) = Some(why.clone());
                }
                // The owner is not asked again at once by the next thing that needs the host.
                if own.is_some() {
                    state.failed = Some((Instant::now(), why.clone()));
                }
                Err(refuse(Status::GUATIAO_ERR_REFUSED, told))
            }
            Err(why) => {
                let told = self.told(&why, false);
                if self.is_attended() {
                    *lock(&self.trouble) = Some(why.clone());
                }
                state.failed = Some((Instant::now(), why));
                Err(unavailable(&told))
            }
        }
    }

    /// Has the owner of an attended link asked what it needs, before a use of the host with a limit on its time.
    pub(crate) async fn answered(&self) -> Result<(), ProviderError> {
        if self.is_attended() {
            self.conn().await?;
        }
        Ok(())
    }

    /// The live connection if there is one; never makes one.
    pub(crate) async fn current(&self) -> Option<Arc<Conn>> {
        let state = self.state.lock().await;
        state.conn.clone().filter(|conn| !conn.is_closed())
    }

    /// Whether there is no connection to use now: none, or one that is still being made.
    pub(crate) async fn idle(&self) -> bool {
        match self.state.try_lock() {
            Ok(state) => state.conn.as_ref().is_none_or(|conn| conn.is_closed()),
            Err(_) => true,
        }
    }

    /// Forgets `conn` if it is still the current one, so the next use connects again.
    async fn reset(&self, conn: &Arc<Conn>) {
        let mut state = self.state.lock().await;
        if state
            .conn
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, conn))
        {
            state.conn = None;
            if !self.settings.reconnect {
                state.lost = true;
            }
        }
    }

    /// A slot of `max_channels`: waits for one for at most `operation_timeout`.
    pub(crate) async fn permit(&self) -> Result<OwnedSemaphorePermit, ProviderError> {
        tokio::time::timeout(
            self.settings.operation_timeout,
            Arc::clone(&self.permits).acquire_owned(),
        )
        .await
        .map_err(|_| {
            refuse(
                Status::GUATIAO_ERR_BUSY,
                format!(
                    "{}: {} sessions are open, which is max_channels",
                    self.target(),
                    self.settings.max_channels
                ),
            )
        })?
        .map_err(|_| unavailable("the source has been closed"))
    }

    /// A session channel: waits for a slot of `max_channels` (at most `operation_timeout`), then opens the channel,
    /// connecting again once when the connection turns out to be dead.
    pub(crate) async fn channel(&self) -> Result<Slot, ProviderError> {
        let wait = self.settings.operation_timeout;
        let permit = self.permit().await?;
        let conn = self.conn().await?;
        let opened = match tokio::time::timeout(wait, conn.handle.channel_open_session()).await {
            Ok(Ok(channel)) => Ok(channel),
            Ok(Err(error)) if !conn.is_closed() => Err(self.open_error(&error)),
            // A slow server is not a dead connection: the others using it keep it.
            Err(_) if !conn.is_closed() => Err(refuse(
                Status::GUATIAO_ERR_GONE,
                format!(
                    "{}: the server did not open a channel in time",
                    self.target()
                ),
            )),
            // The connection is gone: make it again (unless `reconnect` is off) and try once more.
            _ => {
                self.reset(&conn).await;
                let conn = self.conn().await?;
                match tokio::time::timeout(wait, conn.handle.channel_open_session()).await {
                    Ok(Ok(channel)) => Ok(channel),
                    Ok(Err(error)) => Err(self.open_error(&error)),
                    Err(_) => Err(refuse(
                        Status::GUATIAO_ERR_GONE,
                        format!(
                            "{}: the server did not open a channel in time",
                            self.target()
                        ),
                    )),
                }
            }
        };
        Ok(Slot {
            channel: opened?,
            permit,
        })
    }

    fn open_error(&self, error: &russh::Error) -> ProviderError {
        if matches!(
            error,
            russh::Error::ChannelOpenFailure(
                ChannelOpenFailure::ConnectFailed
                    | ChannelOpenFailure::ResourceShortage
                    | ChannelOpenFailure::AdministrativelyProhibited
            )
        ) {
            return refuse(
                Status::GUATIAO_ERR_BUSY,
                format!(
                    "{}: the server refused another session channel; its MaxSessions is below max_channels ({})",
                    self.target(),
                    self.settings.max_channels
                ),
            );
        }
        refuse(
            Status::GUATIAO_ERR_GONE,
            format!("{}: {error}", self.target()),
        )
    }

    async fn connect(&self, asking: Option<&Arc<Asking>>) -> Result<Conn, String> {
        let settings = &self.settings;
        let target = self.address();
        let known = Known::read(&settings.known_hosts, &settings.host, settings.port);
        let offered = offered();
        let kinds = known.unwrap_or_default().first(&offered.key);
        let config = Arc::new(client::Config {
            preferred: Preferred {
                key: kinds.into(),
                ..offered
            },
            keepalive_interval: settings.keepalive,
            keepalive_max: settings.keepalive_max,
            nodelay: true,
            ..client::Config::default()
        });
        let handler = Client {
            settings: Arc::clone(&self.settings),
            keys: Arc::clone(&self.keys),
            forward: self.forward.clone(),
            reverse: Arc::clone(&self.reverse),
            asking: asking.map(Arc::clone),
        };
        *lock(&self.keys.refusal) = None;
        lock(&self.keys.said).clear();
        let timeout = settings.connect_timeout;
        let asking = asking.map(Arc::as_ref);
        let agent = crate::asking::Stood::default();
        let dialled = settings
            .connect_to
            .as_ref()
            .map_or((settings.host.as_str(), settings.port), |(host, port)| {
                (host.as_str(), *port)
            });
        let attempt = crate::asking::within(timeout, asking, &agent, async {
            let mut handle = client::connect(config, dialled, handler)
                .await
                .map_err(|error| {
                    lock(&self.keys.refusal)
                        .clone()
                        .unwrap_or_else(|| error.to_string())
                })?;
            if let Err(why) = login(&mut handle, settings, &self.keys, asking, &agent).await {
                // A host that hung up may answer the next time; one that still listens has said no.
                if let (Some(asking), false) = (asking, handle.is_closed()) {
                    asking.turned_away();
                }
                return Err(why);
            }
            Ok::<_, String>(handle)
        })
        .await;
        match attempt {
            None => Err(format!(
                "{target}: no answer within {} ms",
                timeout.as_millis()
            )),
            Some(Err(why)) => Err(format!("{target}: {why}")),
            Some(Ok(handle)) => Ok(Conn { handle }),
        }
    }
}

/// Everything russh speaks. The client's order decides, so what is old or weak comes last and is used only with a server that has
/// nothing better.
fn offered() -> Preferred {
    fn then<T: Clone>(first: &[T], last: &[T]) -> std::borrow::Cow<'static, [T]> {
        [first, last].concat().into()
    }
    let usual = Preferred::DEFAULT;
    Preferred {
        kex: then(
            &usual.kex,
            &[
                kex::ECDH_SHA2_NISTP256,
                kex::ECDH_SHA2_NISTP384,
                kex::ECDH_SHA2_NISTP521,
                kex::DH_GEX_SHA1,
                kex::DH_G14_SHA1,
                kex::DH_G1_SHA1,
            ],
        ),
        key: then(&usual.key, &[Algorithm::Dsa]),
        cipher: then(
            &usual.cipher,
            &[
                cipher::AES_128_GCM,
                cipher::AES_256_CBC,
                cipher::AES_192_CBC,
                cipher::AES_128_CBC,
                cipher::TRIPLE_DES_CBC,
            ],
        ),
        mac: then(&usual.mac, &[mac::HMAC_SHA1_ETM, mac::HMAC_SHA1]),
        ..usual
    }
}

/// The key files to try: the one `identity` names, or the first default that exists.
fn identity_files(settings: &Settings) -> Vec<std::path::PathBuf> {
    if let Some(path) = &settings.identity {
        return vec![path.clone()];
    }
    let Some(ssh) = home().map(|home| home.join(".ssh")) else {
        return Vec::new();
    };
    ["id_ed25519", "id_ecdsa", "id_rsa"]
        .into_iter()
        .map(|name| ssh.join(name))
        .filter(|path| path.is_file())
        .take(1)
        .collect()
}

/// Logs in with the agent's keys, then the key files, then the password, then with what `asking` answers; the error names
/// each way that was tried.
async fn login(
    handle: &mut Handle<Client>,
    settings: &Settings,
    keys: &HostKeys,
    asking: Option<&Asking>,
    agent: &crate::asking::Stood,
) -> Result<(), String> {
    let user = settings.user.as_str();
    let mut tried: Vec<String> = Vec::new();
    // What the host said it still takes, when it last refused.
    let mut left: Option<MethodSet> = None;
    let rsa_hash = handle
        .best_supported_rsa_hash()
        .await
        .ok()
        .flatten()
        .flatten();
    if settings.agent {
        match crate::agent::login(handle, settings, agent, rsa_hash).await {
            Ok(true) => return Ok(()),
            Ok(false) => tried.push("the agent's keys were refused".to_owned()),
            Err(why) => tried.push(format!("agent: {why}")),
        }
    }
    for path in identity_files(settings) {
        let loaded = match (
            load_secret_key(&path, settings.passphrase.as_deref()),
            asking,
        ) {
            (Err(russh::keys::Error::KeyIsEncrypted), Some(asking)) => {
                match crate::asking::unlock(asking, &path, || handle.is_closed()).await? {
                    Some(key) => Ok(key),
                    None => {
                        tried.push(format!("{} was not opened", path.display()));
                        continue;
                    }
                }
            }
            (loaded, _) => loaded,
        };
        match loaded {
            Ok(key) => {
                let hash = matches!(key.algorithm(), Algorithm::Rsa { .. })
                    .then_some(rsa_hash)
                    .flatten();
                match handle
                    .authenticate_publickey(user, PrivateKeyWithHashAlg::new(Arc::new(key), hash))
                    .await
                {
                    Ok(AuthResult::Success) => return Ok(()),
                    Ok(AuthResult::Failure {
                        remaining_methods,
                        partial_success,
                    }) => {
                        left = Some(remaining_methods);
                        tried.push(if partial_success {
                            format!("the host took the key {} and wants more", path.display())
                        } else {
                            format!("the host refused the key {}", path.display())
                        });
                    }
                    Err(error) => tried.push(format!("{}: {error}", path.display())),
                }
            }
            Err(russh::keys::Error::KeyIsEncrypted) => tried.push(format!(
                "{} is encrypted and no passphrase is set",
                path.display()
            )),
            Err(error) => tried.push(format!("{}: {error}", path.display())),
        }
    }
    if let Some(password) = &settings.password {
        match handle.authenticate_password(user, password.clone()).await {
            Ok(AuthResult::Success) => return Ok(()),
            Ok(AuthResult::Failure {
                remaining_methods, ..
            }) => {
                left = Some(remaining_methods);
                tried.push("the host refused the password".to_owned());
            }
            Err(error) => tried.push(format!("password: {error}")),
        }
    }
    if let Some(asking) = asking {
        let machine = format!("{}:{}", settings.host, settings.port);
        let account = Account {
            user,
            machine: &machine,
        };
        if crate::asking::login(handle, asking, account, &keys.said, left, &mut tried).await? {
            return Ok(());
        }
    }
    if tried.is_empty() {
        return Err(format!(
            "no way to log in as {user:?}: no agent key, no key file and no password"
        ));
    }
    Err(format!("login as {user:?} failed ({})", tried.join("; ")))
}

/// Runs `future` on `link`'s runtime for at most `limit`, not counting its owner's answers, from a thread that is not the runtime's.
pub(crate) fn within<F: Future>(
    link: &Link,
    limit: Duration,
    future: F,
) -> Result<F::Output, ProviderError> {
    link.rt.block_on(link.answered())?;
    link.rt
        .block_on(async { tokio::time::timeout(limit, future).await })
        .map_err(|_| {
            refuse(
                Status::GUATIAO_ERR_GONE,
                format!("{}: the host did not answer in time", link.target()),
            )
        })
}
