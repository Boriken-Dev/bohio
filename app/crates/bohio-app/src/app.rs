//! The sessions of one app.

use std::collections::HashMap;
use std::fmt;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use bohio_api::ask::{Identity as Shown, Question};
use bohio_api::vocab::ask as word;
use bohio_app_collection::{
    Collection, Kind, Opening, Resolved, Setup, SetupError, Share, Shelf, Trusted,
};
use bohio_app_sound::{Kept, Plays};
use bohio_app_video::Decoders;
use bohio_client::connect::Connection;
use cabuya::auth::Identity;
use coqui_peer::PeerId;
use guatiao::{Bytes, Map, Secret, Timestamp, ToValue, TryAsRef};

use crate::address::{self, Place};
use crate::behind::{self, Behind};
use crate::desktop::{self, Command, Desktop, Said};
use crate::gate;
use crate::here::{self, Here, Target};
use crate::link::{self, Over, Reach};
use crate::model::{
    Area, Clip, Ending, Event, Locks, Open, Reply, Served, Serving, Settings, Surface,
};
use crate::questions::{Person, Questions};
use crate::queue::Queue;
use crate::reach::Check;
use crate::relay::{self, Hop, Relayed, Via};
use crate::saved;
use crate::search;
use crate::sound::{self, Speakers};
use crate::terminal::{self, Input, Tty, What};
use crate::vault::{self, Keeper, Offered, Vaults};
use crate::video::Videos;

/// How many inputs may wait for a node that is not reading.
const WAITING_INPUTS: usize = 1024;
/// How long an answer is waited for before it is looked again.
const LONGEST_WAIT: Duration = Duration::from_secs(60);
/// How long the end of what other apps have open is waited for.
const TIME_TO_END: Duration = Duration::from_secs(1);

/// Why the core did not do something at once.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The key file cannot be read or made.
    #[error("{0}")]
    Key(String),
    /// The request cannot be used as it is.
    #[error("{0}")]
    BadRequest(String),
    /// No such session, or it has ended.
    #[error("there is no session {0}")]
    NoSession(u64),
    /// The session is not open yet, or shows something this does not apply to.
    #[error("the session does not take that now")]
    NotNow,
    /// The node does not allow it.
    #[error("the node does not allow that")]
    NotAllowed,
    /// The person only watches.
    #[error("nothing is sent while the session is view only")]
    ViewOnly,
    /// The question was answered, withdrawn or never put.
    #[error("no such question is waiting")]
    NoQuestion,
    /// The node does not read what it is sent.
    #[error("the node is not taking input")]
    Busy,
    /// The collection cannot be read, or there is none.
    #[error("{0}")]
    NoCollection(String),
    /// Nothing can be served there.
    #[error("{0}")]
    NotServed(String),
    /// The system started no thread.
    #[error("a thread could not be started: {0}")]
    Thread(String),
    /// The caller asked to read sound this core plays itself.
    #[error("this core plays the sound itself")]
    Unsupported,
}

type Sessions = Arc<Mutex<HashMap<u64, Arc<Session>>>>;

/// The core of one app: its key, its sessions, and the queue of what happens in them.
///
/// Dropping it ends every session.
pub struct BohioApp {
    identity: Identity,
    maker: Maker,
    sessions: Sessions,
    collection: Result<Arc<Collection>, Error>,
    /// The folder with the key of each node that is made for a machine other apps open.
    machine_keys: PathBuf,
    /// Set while other apps are served.
    serving: Mutex<Option<gate::Open>>,
    /// Held while serving begins or ends.
    turning: Mutex<()>,
    /// The address with a password that was asked for last, until it is taken.
    held_out: Arc<Mutex<Option<HeldOut>>>,
}

/// The number it was asked for under, and the address.
type HeldOut = (u64, Secret<String>);

/// What a session is made from.
#[derive(Clone)]
pub(crate) struct Maker {
    pub(crate) queue: Arc<Queue>,
    pub(crate) vaults: Option<Arc<Vaults>>,
    next: Arc<AtomicU64>,
    /// What asks the person as a session does, and is never open: the searches and the checks that go on, and the machines
    /// other apps have open.
    asides: Sessions,
    playing: Playing,
    videos: Videos,
}

/// Where a session's sound goes.
#[derive(Clone)]
enum Playing {
    /// Opened for each format, and played on this computer.
    Here(Speakers),
    /// Kept for [`Session::sound`]. Each session has its own.
    Caller,
}

impl Maker {
    /// A session with a number of its own, among `those`.
    fn number(
        &self,
        those: &Sessions,
        memory: Option<Memory>,
        keeper: Option<Keeper>,
    ) -> Arc<Session> {
        let (speakers, heard) = match &self.playing {
            Playing::Here(speakers) => (Arc::clone(speakers), None),
            Playing::Caller => {
                let kept = Arc::new(Kept::new());
                (sound::for_caller(Arc::clone(&kept)), Some(kept))
            }
        };
        let session = Arc::new_cyclic(|me| Session {
            me: me.clone(),
            keeper,
            id: self.next.fetch_add(1, Ordering::Relaxed),
            queue: Arc::clone(&self.queue),
            state: Mutex::default(),
            changed: Condvar::new(),
            memory,
            speakers,
            heard,
            videos: Arc::clone(&self.videos),
        });
        lock(those).insert(session.id, Arc::clone(&session));
        session
    }

    /// One that only asks, until [`Maker::over`].
    pub(crate) fn aside(&self, memory: Option<Memory>, keeper: Option<Keeper>) -> Arc<Session> {
        self.number(&self.asides, memory, keeper)
    }

    /// Ends one that only asks.
    pub(crate) fn over(&self, session: &Session) {
        lock(&self.asides).remove(&session.id);
        session.end();
    }
}

impl BohioApp {
    /// A core that proves itself with the key `settings` names.
    ///
    /// # Errors
    ///
    /// [`Error::Key`] when the key can neither be read nor made.
    pub fn new(settings: &Settings) -> Result<Self, Error> {
        Ok(Self {
            identity: link::identity(&settings.key_file).map_err(Error::Key)?,
            maker: Maker {
                queue: Arc::default(),
                next: Arc::new(AtomicU64::new(1)),
                asides: Sessions::default(),
                vaults: settings
                    .vaults
                    .then(|| Arc::new(Vaults::new(settings.config.clone()))),
                playing: Playing::Here(sound::own()),
                videos: Arc::new(bohio_app_video::Own::default()),
            },
            sessions: Sessions::default(),
            collection: collection(settings),
            machine_keys: settings.key_file.with_file_name("machines"),
            serving: Mutex::default(),
            turning: Mutex::default(),
            held_out: Arc::default(),
        })
    }

    /// Plays sound on what `open` gives for so many frames a second of so many channels, in place of this computer's
    /// loudspeaker.
    #[must_use]
    pub fn speakers(
        mut self,
        open: impl Fn(u32, usize) -> Result<Box<dyn Plays>, String> + Send + Sync + 'static,
    ) -> Self {
        self.maker.playing = Playing::Here(Arc::new(open));
        self
    }

    /// Keeps each session's sound for its caller to read with [`Session::sound`], in place of playing it here.
    #[must_use]
    pub fn caller_plays(mut self) -> Self {
        self.maker.playing = Playing::Caller;
        self
    }

    /// Decodes the video of a desktop with `videos`, in place of what this computer has for it.
    #[must_use]
    pub fn videos(mut self, videos: impl Decoders + 'static) -> Self {
        self.maker.videos = Arc::new(videos);
        self
    }

    /// What the person keeps.
    ///
    /// # Errors
    ///
    /// Why there is none. Sessions open all the same.
    pub fn collection(&self) -> Result<&Arc<Collection>, Error> {
        self.collection.as_ref().map_err(Clone::clone)
    }

    /// The vaults of `bohio-app.cfg`, to list, open and change.
    ///
    /// # Errors
    ///
    /// [`Error::BadRequest`] for a core whose settings leave the vaults alone.
    pub fn vaults(&self) -> Result<&Arc<Vaults>, Error> {
        let vaults = self.maker.vaults.as_ref();
        vaults.ok_or_else(|| Error::BadRequest("the vaults are not used".to_owned()))
    }

    /// The id a node knows this app by.
    #[must_use]
    pub fn client_id(&self) -> PeerId {
        self.identity.peer_id()
    }

    /// Begins to open the saved connection `id`, with all it inherits, and answers the session's number.
    ///
    /// # Errors
    ///
    /// As [`BohioApp::open`], and [`Error::BadRequest`] too when there is no such connection or this version cannot open it.
    pub fn open_saved(&self, id: &str) -> Result<u64, Error> {
        self.open_kept(id, None)
    }

    /// As [`BohioApp::open_saved`], showing `surface` in place of what the connection would.
    ///
    /// # Errors
    ///
    /// As [`BohioApp::open_saved`], and [`Error::BadRequest`] too when its machine does not show `surface`.
    pub fn open_saved_showing(&self, id: &str, surface: Surface) -> Result<u64, Error> {
        self.open_kept(id, Some(surface))
    }

    fn open_kept(&self, id: &str, surface: Option<Surface>) -> Result<u64, Error> {
        let contents = self.collection()?.contents().map_err(no_collection)?;
        let shelf = Shelf::from(contents);
        let kept = shelf
            .connections
            .get(id)
            .ok_or_else(|| Error::BadRequest("there is no such connection".to_owned()))?;
        let resolved = shelf.resolve(kept);
        let mut request = saved::request(&resolved).map_err(Error::BadRequest)?;
        if let Some(surface) = surface {
            request.surface = surface;
        }
        let of = Of {
            shelf: &shelf,
            connection: kept,
            resolved: &resolved,
            kept: true,
        };
        self.begin(request, Some(of))
    }

    /// Begins to open `connection`, which is not kept, with all it would inherit, and answers the session's number.
    /// Nothing of it stays in the history.
    ///
    /// # Errors
    ///
    /// As [`BohioApp::open`], and [`Error::BadRequest`] too when this version cannot open it.
    pub fn open_once(&self, connection: &bohio_app_collection::Connection) -> Result<u64, Error> {
        let contents = self.collection()?.contents().map_err(no_collection)?;
        let shelf = Shelf::from(contents);
        let resolved = shelf.resolve(connection);
        let request = saved::request(&resolved).map_err(Error::BadRequest)?;
        let of = Of {
            shelf: &shelf,
            connection,
            resolved: &resolved,
            kept: false,
        };
        self.begin(request, Some(of))
    }

    /// A connection, not kept yet, that opens what `request` does.
    ///
    /// # Errors
    ///
    /// [`Error::BadRequest`] when its address does not read.
    pub fn connection_of(&self, request: &Open) -> Result<bohio_app_collection::Connection, Error> {
        crate::connection_of(request)
    }

    /// Begins to open `request` and answers the session's number. What becomes of it is among the events, and nothing of it
    /// stays in the history.
    ///
    /// # Errors
    ///
    /// [`Error::BadRequest`] when the request makes no sense, before the network is touched.
    pub fn open(&self, request: Open) -> Result<u64, Error> {
        self.begin(request, None)
    }

    /// The history of the machine `job` opens, `kept` being its connection when it has one.
    fn memory(&self, job: &Job, kept: Option<&bohio_app_collection::Connection>) -> Option<Memory> {
        let collection = self.collection.as_ref().ok()?;
        Some(Memory::new(collection, &job.scheme, &job.address, kept))
    }

    /// The passwords of the connection `kept`, for the machine `job` opens.
    fn keeper(
        &self,
        job: &Job,
        kept: &bohio_app_collection::Connection,
        resolved: &Resolved,
    ) -> Option<Keeper> {
        let (vaults, collection) = (self.maker.vaults.as_ref()?, self.collection.as_ref().ok()?);
        let named = (kept.id.as_str(), kept.name.as_str());
        Some(Keeper::of_connection(
            vaults,
            collection,
            named,
            resolved,
            &job.address,
        ))
    }

    /// What the source `id` signs in with, when `address` is on the server it asks.
    fn source_at(&self, id: &str, address: &str) -> Option<Resolved> {
        let contents = self.collection.as_ref().ok()?.contents().ok()?;
        let source = Shelf::from(contents).source(id)?;
        let job = search::Job::kept(id, &source, &self.identity).ok()?;
        job.is_at(address).then_some(source)
    }

    fn begin(&self, request: Open, of: Option<Of<'_>>) -> Result<u64, Error> {
        let (view_only, play_sound) = (request.view_only, request.play_sound);
        let found_by = request.source.clone();
        let mut job = Job::new(request, self.identity.clone())?;
        let relays = match &of {
            Some(of) => relay::chain(
                of.shelf,
                &of.connection.id,
                of.resolved,
                &job,
                &self.identity,
            )
            .map_err(Error::BadRequest)?,
            None => Vec::new(),
        };
        let relays: Vec<Via> = relays
            .into_iter()
            .map(|hop| {
                let Hop {
                    kept,
                    resolved,
                    job,
                } = hop;
                let relay = Arc::new(Relayed {
                    memory: self.memory(&job, Some(&kept)),
                    keeper: self.keeper(&job, &kept, &resolved),
                    name: kept.name,
                });
                Via { relay, job }
            })
            .collect();
        let kept = of.filter(|of| of.kept);
        let memory = self.memory(&job, kept.as_ref().map(|of| of.connection));
        let keeper = match kept {
            Some(of) => self.keeper(&job, of.connection, of.resolved),
            None => self.maker.vaults.as_ref().and_then(|vaults| {
                let collection = self.collection.as_ref().ok()?;
                let (scheme, address) = (&job.scheme, &job.address);
                let keeper = Keeper::of_address(vaults, collection, scheme, address);
                let source = found_by.and_then(|id| self.source_at(&id, address));
                Some(match source {
                    Some(source) => keeper.signing_in_as(&source),
                    None => keeper,
                })
            }),
        };
        let session = self.maker.number(&self.sessions, memory, keeper);
        {
            let mut state = lock(&session.state);
            (state.view_only, state.play_sound) = (view_only, play_sound);
        }
        let id = session.id;
        let sessions = Arc::clone(&self.sessions);
        let started = spawn("bohio-app-session", move || {
            session.remember(Memory::begun);
            // Let go of after what goes through them.
            let mut carried = Vec::new();
            let ran = relay::open(&session, relays, &mut job).and_then(|opened| {
                carried = opened;
                session.run(&job)
            });
            let (over, held) = match ran {
                Ok((over, held)) => (over, Some(held)),
                Err(over) => (session.said_no().unwrap_or(over), None),
            };
            let over = relay::blame(&carried, over);
            lock(&sessions).remove(&session.id);
            session.tell_ended(over);
            // Ending it can wait for the other side, which nobody need hear of.
            if let Some(Held::Terminal(terminal)) = &held {
                terminal.finish();
            }
            drop(held);
            drop(carried);
        });
        if let Err(error) = started {
            lock(&self.sessions).remove(&id);
            return Err(error);
        }
        Ok(id)
    }

    /// Begins to look for machines with `provider`, on and on when `watch`, and answers the search's number.
    ///
    /// # Errors
    ///
    /// [`Error::BadRequest`] when nothing here looks for machines so.
    pub fn search(&self, provider: &str, watch: bool) -> Result<u64, Error> {
        self.look(
            search::Job::new(provider, &self.identity).map_err(Error::BadRequest)?,
            watch,
            None,
        )
    }

    /// Begins to look with the source `id` that is kept, as [`BohioApp::search`] does.
    ///
    /// # Errors
    ///
    /// As [`BohioApp::search`], and [`Error::BadRequest`] too when there is no such source or a setting of it is none.
    pub fn search_saved(&self, id: &str, watch: bool) -> Result<u64, Error> {
        let contents = self.collection()?.contents().map_err(no_collection)?;
        let source = Shelf::from(contents)
            .source(id)
            .ok_or_else(|| Error::BadRequest("there is no such source".to_owned()))?;
        let collection = self.collection()?;
        let vaults = self.maker.vaults.as_ref();
        let keeper = vaults.map(|vaults| Keeper::of_source(vaults, collection, id, &source));
        self.look(
            search::Job::kept(id, &source, &self.identity).map_err(Error::BadRequest)?,
            watch,
            keeper,
        )
    }

    /// Lets other apps see and open what the person shares with them, where `how` says; what was served before ends first.
    /// An app that is not let in is told of as an [`Event::Knocked`].
    ///
    /// # Errors
    ///
    /// [`Error::NoCollection`] when nothing is kept, and [`Error::NotServed`] with why, when nothing is served.
    pub fn serve(&self, how: &Serving) -> Result<Served, Error> {
        let collection = self.collection()?;
        let _one = lock(&self.turning);
        // Its places are free again before they are taken anew.
        self.end_serving();
        let open = gate::Open::new(
            how,
            self.identity.clone(),
            &self.machine_keys,
            collection,
            self.maker.clone(),
        )?;
        let served = open.served.clone();
        *lock(&self.serving) = Some(open);
        Ok(served)
    }

    /// Ends what [`BohioApp::serve`] began, and all that other apps have open.
    pub fn stop_serving(&self) {
        let _one = lock(&self.turning);
        self.end_serving();
    }

    fn end_serving(&self) {
        let Some(open) = lock(&self.serving).take() else {
            return;
        };
        // From here on no app may do anything. What still waits for a machine ends in a thread of its own.
        open.close();
        let (tell, ended) = mpsc::channel::<()>();
        let waits = spawn("app-gate-end", move || {
            drop(open);
            drop(tell);
        });
        if waits.is_ok() {
            let _ = ended.recv_timeout(TIME_TO_END);
        }
    }

    /// Where other apps are served; `None` while they are not.
    #[must_use]
    pub fn served(&self) -> Option<Served> {
        lock(&self.serving).as_ref().map(|open| open.served.clone())
    }

    /// Keeps `share`, as [`Collection::share`] does, when Bohío has what it names.
    ///
    /// # Errors
    ///
    /// [`Error::BadRequest`] when it names no role and no act, and why the collection does not take it.
    pub fn share(&self, share: &Share) -> Result<(), Error> {
        gate::check(share).map_err(Error::BadRequest)?;
        self.collection()?.share(share).map_err(|why| match why {
            bohio_app_collection::Error::Database(why) => Error::NoCollection(why.to_string()),
            why => Error::BadRequest(why.to_string()),
        })
    }

    pub(crate) fn look(
        &self,
        job: search::Job,
        watch: bool,
        keeper: Option<Keeper>,
    ) -> Result<u64, Error> {
        // What it trusts is remembered. That it was made is not: the history is of what was opened.
        let memory = self.collection.as_ref().ok();
        let memory = memory.map(|collection| Memory::new(collection, job.provider(), "", None));
        self.aside("app-search", memory, keeper, move |asking| {
            job.run(asking, watch)
        })
    }

    /// Does `work` in a thread of its own, among the searches, and answers its number.
    fn aside(
        &self,
        name: &str,
        memory: Option<Memory>,
        keeper: Option<Keeper>,
        work: impl FnOnce(&Arc<Session>) -> Over + Send + 'static,
    ) -> Result<u64, Error> {
        let asking = self.maker.aside(memory, keeper);
        let id = asking.id;
        let searches = Arc::clone(&self.maker.asides);
        let started = spawn(name, move || {
            let over = work(&asking);
            lock(&searches).remove(&asking.id);
            asking.tell_ended(asking.said_no().unwrap_or(over));
        });
        if let Err(error) = started {
            lock(&self.maker.asides).remove(&id);
            return Err(error);
        }
        Ok(id)
    }

    /// Begins to look whether the machines of the kept connections `ids` answer, and answers the check's number. How each
    /// is comes as an [`Event::Checked`], and its end as an [`Event::Ended`].
    ///
    /// A TCP connection is opened to each and closed again with nothing sent.
    ///
    /// # Errors
    ///
    /// [`Error::NoCollection`] when nothing is kept, and [`Error::Thread`].
    pub fn check(&self, ids: Vec<String>) -> Result<u64, Error> {
        let contents = self.collection()?.contents().map_err(no_collection)?;
        let check = Check::new(&Shelf::from(contents), ids);
        self.aside("app-check", None, None, move |asking| check.run(asking))
    }

    /// Begins to read the password of the kept connection `id`, and answers a number. The person may be asked to unlock
    /// its vault, as in a search. Once that ends as [`Ending::Exited`], [`BohioApp::take_address`] has the whole address.
    ///
    /// # Errors
    ///
    /// [`Error::BadRequest`] when the connection names no password of its own: one it inherits is not given out.
    pub fn address_with_password(&self, id: &str) -> Result<u64, Error> {
        let refused = |why: &str| Err(Error::BadRequest(why.to_owned()));
        let collection = self.collection()?;
        let shelf = Shelf::from(collection.contents().map_err(no_collection)?);
        let Some(kept) = shelf.connections.get(id) else {
            return refused("there is no such connection");
        };
        let resolved = shelf.resolve(kept);
        let address = resolved.uri().map_err(Error::BadRequest)?;
        match resolved.secrets.get("password") {
            None => return refused("no password is kept for it"),
            Some(said) if said.by.kind != Kind::Connection => {
                return refused("its password is inherited, and is not given out with it");
            }
            Some(_) => {}
        }
        let Some(vaults) = &self.maker.vaults else {
            return refused("the vaults are not used");
        };
        let named = (kept.id.as_str(), kept.name.as_str());
        let keeper = Keeper::of_connection(vaults, collection, named, &resolved, &address);
        let held_out = Arc::clone(&self.held_out);
        self.aside("app-address", None, Some(keeper), move |asking| {
            let read = asking
                .keeper
                .as_ref()
                .ok_or_else(String::new)
                .and_then(|keeper| vault::kept_password(asking, keeper))
                .and_then(|password| resolved.uri_with(password.expose()));
            match read {
                Ok(_) if asking.closing() => Over::new(Ending::Closed, ""),
                Ok(address) => {
                    *lock(&held_out) = Some((asking.id, address));
                    Over::new(Ending::Exited, "")
                }
                Err(why) => Over::new(Ending::Failed, why),
            }
        })
    }

    /// The address that `number` of [`BohioApp::address_with_password`] was for. It is given once.
    ///
    /// # Errors
    ///
    /// [`Error::NoSession`] when it is not there: not yet, not any more, or never.
    pub fn take_address(&self, number: u64) -> Result<Secret<String>, Error> {
        lock(&self.held_out)
            .take_if(|(held, _)| *held == number)
            .map(|(_, address)| address)
            .ok_or(Error::NoSession(number))
    }

    /// Ends the search or the check `number`, if it still goes on.
    pub fn stop_search(&self, number: u64) {
        let search = lock(&self.maker.asides).get(&number).cloned();
        if let Some(search) = search {
            search.end();
        }
    }

    /// What happened since the last call, in every session; waits up to `wait` for something to.
    #[must_use]
    pub fn events(&self, wait: Duration) -> Vec<Event> {
        self.maker.queue.take(wait)
    }

    /// The session `id`, open or on its way, or the search `id`, whose questions are answered as a session's are.
    ///
    /// # Errors
    ///
    /// [`Error::NoSession`] when there is none, or it has ended.
    pub fn session(&self, id: u64) -> Result<Arc<Session>, Error> {
        let session = lock(&self.sessions).get(&id).cloned();
        session
            .or_else(|| lock(&self.maker.asides).get(&id).cloned())
            .ok_or(Error::NoSession(id))
    }
}

impl Drop for BohioApp {
    fn drop(&mut self) {
        self.stop_serving();
        let sessions: Vec<_> = lock(&self.sessions).values().cloned().collect();
        let searches: Vec<_> = lock(&self.maker.asides).values().cloned().collect();
        for session in sessions.into_iter().chain(searches) {
            session.end();
        }
    }
}

impl fmt::Debug for BohioApp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BohioApp")
            .field("client_id", &self.client_id())
            .finish_non_exhaustive()
    }
}

/// The collection `settings` ask for.
fn collection(settings: &Settings) -> Result<Arc<Collection>, Error> {
    let Some(usual) = &settings.collection else {
        return Err(Error::NoCollection("nothing is kept".to_owned()));
    };
    let location = setup(settings.config.as_deref())
        .map_err(no_collection)?
        .collection(usual)
        .map_err(no_collection)?;
    let collection = Collection::open(location).map_err(no_collection)?;
    Ok(Arc::new(collection))
}

/// What `config` sets, or without one the system's and the user's `bohio-app.cfg`.
pub(crate) fn setup(config: Option<&Path>) -> Result<Setup, SetupError> {
    match config {
        Some(file) => Setup::read(file),
        None => Setup::find(),
    }
}

fn no_collection(why: impl fmt::Display) -> Error {
    Error::NoCollection(why.to_string())
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn spawn(name: &str, work: impl FnOnce() + Send + 'static) -> Result<(), Error> {
    thread::Builder::new()
        .name(name.to_owned())
        .spawn(work)
        .map(drop)
        .map_err(|error| Error::Thread(error.to_string()))
}

/// Queues an input without waiting for the node.
fn offer<T>(queue: &SyncSender<T>, input: T) -> Result<(), Error> {
    queue.try_send(input).map_err(|error| match error {
        TrySendError::Full(_) => Error::Busy,
        TrySendError::Disconnected(_) => Error::NotNow,
    })
}

/// The connection a request was read from.
struct Of<'a> {
    shelf: &'a Shelf,
    connection: &'a bohio_app_collection::Connection,
    resolved: &'a Resolved,
    /// Whether it is kept: the history and the vaults are then its own.
    kept: bool,
}

/// A request that was read and found to make sense.
pub(crate) struct Job {
    /// Where it is, with no account.
    pub(crate) address: String,
    /// The protocol.
    pub(crate) scheme: String,
    pub(crate) way: Way,
}

pub(crate) enum Way {
    /// To a node, or to a machine that one leads to.
    Node(Box<ToNode>),
    /// To a machine without Bohío.
    Here(Box<Target>),
}

pub(crate) struct ToNode {
    /// The node's address as the person wrote it.
    pub(crate) address: String,
    /// The address with its carrier and port, which the node is known by.
    pub(crate) known_as: String,
    /// Where it is dialled: `known_as`, or the port of the relay that leads there.
    pub(crate) dial: String,
    pub(crate) expected: Option<PeerId>,
    /// The machine it leads to, when that is meant and not the node.
    pub(crate) machine: Option<Behind>,
    show: Show,
    pub(crate) identity: Identity,
}

/// What outlasts a session until it is let go.
enum Held {
    Node(#[expect(dead_code, reason = "ended when it is dropped")] Connection),
    Terminal(Arc<Tty>),
    Desktop(#[expect(dead_code, reason = "ended when it is dropped")] Arc<Desktop>),
}

enum Show {
    Terminal(What),
    Desktop(Option<String>),
}

impl Job {
    /// The host and the port it is at.
    pub(crate) fn place(&self) -> Result<Place, String> {
        match &self.way {
            Way::Here(_) => address::place(&self.address),
            Way::Node(to) => address::place(&to.known_as),
        }
    }

    /// Whether what this opens can be reached through a relay.
    pub(crate) fn may_go_through(&self) -> Result<(), String> {
        match &self.way {
            Way::Here(target) => target.may_go_through_a_relay(),
            Way::Node(to) => {
                let carrier = address::split(&to.known_as)?.0;
                // The others are UDP, or check a certificate against the name that is dialled.
                if matches!(carrier.as_str(), "tcp" | "ws") {
                    Ok(())
                } else {
                    Err(format!(
                        "a node at a {carrier}:// address is not reached through a relay: tcp:// and ws:// are"
                    ))
                }
            }
        }
    }

    /// Has it dialled at `at`; who it is stays as it was.
    pub(crate) fn through(&mut self, at: SocketAddr) -> Result<(), String> {
        match &mut self.way {
            Way::Here(target) => target.through(at),
            Way::Node(to) => {
                let (carrier, _, _, path) = address::split(&to.known_as)?;
                to.dial = address::join(&carrier, "127.0.0.1", Some(at.port()), &path);
                Ok(())
            }
        }
    }

    pub(crate) fn new(request: Open, identity: Identity) -> Result<Self, Error> {
        if let Some(scheme) = address::own_scheme(&request.address) {
            let (target, address) = Target::new(&scheme, request).map_err(Error::BadRequest)?;
            return Ok(Self {
                address,
                scheme,
                way: Way::Here(Box::new(target)),
            });
        }
        let (node, machine) = address::behind(&request.address).map_err(Error::BadRequest)?;
        let known_as = address::full(&node).map_err(Error::BadRequest)?;
        let machine = machine
            .map(|id| {
                let known_as = address::leading(&known_as, &id)?;
                Ok(Behind { id, known_as })
            })
            .transpose()
            .map_err(Error::BadRequest)?;
        if request.username.is_some() || !request.settings.is_empty() {
            let words = "a node takes no account and no settings";
            return Err(Error::BadRequest(words.to_owned()));
        }
        let expected = match request.node {
            None => None,
            Some(id) => Some(
                id.parse()
                    .map_err(|_| Error::BadRequest("that is not the id of a node".to_owned()))?,
            ),
        };
        let show = match request.surface {
            Surface::Terminal {
                shell,
                folder,
                term,
                columns,
                rows,
            } => Show::Terminal(
                What::shell(shell.as_deref(), folder, term, (columns, rows))
                    .map_err(Error::BadRequest)?,
            ),
            Surface::Attached { id } => Show::Terminal(What::Session(id)),
            Surface::Desktop { display } => Show::Desktop(display),
        };
        Ok(Self {
            address: request.address,
            scheme: saved::SCHEME.to_owned(),
            way: Way::Node(Box::new(ToNode {
                address: node,
                dial: known_as.clone(),
                known_as,
                expected,
                machine,
                show,
                identity,
            })),
        })
    }
}

/// One session, open or on its way.
pub struct Session {
    id: u64,
    queue: Arc<Queue>,
    state: Mutex<State>,
    /// A question was answered or the session ends.
    changed: Condvar,
    memory: Option<Memory>,
    /// The passwords of the record it opens.
    keeper: Option<Keeper>,
    me: Weak<Self>,
    speakers: Speakers,
    /// Sound kept for [`Session::sound`], when the caller plays it.
    heard: Option<Arc<Kept>>,
    videos: Videos,
}

/// What the collection remembers of a session.
pub(crate) struct Memory {
    collection: Arc<Collection>,
    opening: Opening,
}

impl Memory {
    pub(crate) fn new(
        collection: &Arc<Collection>,
        scheme: &str,
        address: &str,
        kept: Option<&bohio_app_collection::Connection>,
    ) -> Self {
        let now = now();
        let mut opening = Opening::new(scheme, address, now);
        if let Some(kept) = kept {
            opening.connection = Some(kept.id.clone());
            opening.name.clone_from(&kept.name);
        }
        Self {
            collection: Arc::clone(collection),
            opening,
        }
    }

    /// Whether the history tells of it: of what is kept, and not of what is opened once.
    fn is_told(&self) -> bool {
        self.opening.connection.is_some()
    }

    fn begun(&self) -> Result<(), bohio_app_collection::Error> {
        if !self.is_told() {
            return Ok(());
        }
        self.collection.opened(&self.opening)
    }

    fn went(&self, how: &str) -> Result<(), bohio_app_collection::Error> {
        if !self.is_told() {
            return Ok(());
        }
        self.collection.went(&self.opening.id, how)
    }

    /// The name the collection has for a machine that calls itself `machine`.
    fn name_of(&self, machine: &str) -> String {
        if machine.contains("://") {
            machine.to_owned()
        } else {
            format!("{}://{machine}", here::trusted_by(&self.opening.scheme))
        }
    }

    fn trusted(&self, machine: &str) -> Option<Trusted> {
        let known = self.collection.trusted(&self.name_of(machine));
        known.unwrap_or_else(|error| {
            tracing::warn!(%error, "the machines that are trusted cannot be read");
            None
        })
    }

    fn trust(&self, shown: &Shown) -> Result<(), bohio_app_collection::Error> {
        let machine = self.name_of(&shown.machine);
        self.collection.trust(&Trusted::new(
            machine,
            &shown.algorithm,
            &shown.fingerprint,
            now(),
        ))
    }
}

fn now() -> Timestamp {
    Timestamp::try_from(SystemTime::now())
        .unwrap_or_else(|_| Timestamp::from_unix(0, 0).expect("the epoch is a time"))
}

#[derive(Default)]
struct State {
    /// This side ends it.
    closing: bool,
    /// Its end was told, so nothing more is.
    told: bool,
    /// It was open.
    opened: bool,
    questions: Questions,
    /// The machine showed a key or a certificate.
    identified: bool,
    /// Why the machine is not the one that was meant.
    distrusted: Option<String>,
    /// The person said so.
    declined: bool,
    /// The name the machine is trusted under and the key it is known by, for a session that connects again and again. What
    /// serves its screen may have a port that the address does not say.
    known: Option<(String, String)>,
    live: Option<Live>,
    /// The person only watches.
    view_only: bool,
    /// Its sound is played as soon as it is open.
    play_sound: bool,
}

/// What an open session is acted on through.
#[derive(Clone)]
enum Live {
    Terminal {
        terminal: Arc<Tty>,
        input: SyncSender<Input>,
    },
    Desktop {
        desktop: Arc<Desktop>,
        commands: SyncSender<Command>,
    },
}

impl Live {
    /// Ends it without waiting for the node.
    fn close(&self) {
        match self {
            Self::Terminal { terminal, .. } => terminal.close(),
            // The held keys are let go first. With no room to ask for that, it ends at once.
            Self::Desktop { desktop, commands } => {
                if commands.try_send(Command::Close).is_err() {
                    desktop.close();
                }
            }
        }
    }
}

impl Session {
    /// Its number.
    #[must_use]
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Answers the question `number`.
    ///
    /// # Errors
    ///
    /// [`Error::NoQuestion`] when it is not waiting.
    pub fn answer(&self, number: u64, reply: Reply) -> Result<(), Error> {
        if let Some(reference) = reply.login {
            return self.give(number, reference);
        }
        let always = reply.always;
        let (place, values) = (reply.keep_in.clone(), reply.values.clone());
        let accepted = reply.values.as_ref().and_then(|values| {
            let accepted = values.get(Question::TRUSTED)?;
            TryAsRef::<str>::try_as_ref(accepted).map(str::to_owned)
        });
        let mut state = lock(&self.state);
        if state.closing {
            return Err(Error::NoQuestion);
        }
        let answered = state.questions.answer(number, reply);
        let (question, from) = answered.ok_or(Error::NoQuestion)?;
        let (memory, keeper) = self.holds(from.as_deref());
        if let (Some(keeper), Some(values)) = (keeper, values) {
            keeper.typed(&question, &values);
            if let Some(vault) = place {
                keeper.note(&question, &vault, &values);
            }
        }
        let shown = question.identity;
        let trusted = shown.filter(|shown| {
            let same = accepted.as_deref() == Some(&shown.fingerprint);
            if !same {
                state.distrusted = Some(format!("{} is not trusted", shown.machine));
                state.declined = true;
            }
            same
        });
        drop(state);
        self.changed.notify_all();
        if let (Some(shown), true, Some(memory)) = (trusted, always, memory) {
            match memory.trust(&shown) {
                Ok(()) => {
                    if from.is_none() {
                        lock(&self.state).known = Some((shown.machine, shown.fingerprint));
                    }
                }
                Err(error) => self.said(Said::Wrong(format!(
                    "that {} is trusted could not be kept: {error}",
                    shown.machine
                ))),
            }
        }
        Ok(())
    }

    /// Types `data` into the terminal.
    ///
    /// # Errors
    ///
    /// [`Error::NotNow`] when no terminal is open, [`Error::ViewOnly`] while it is only watched, [`Error::Busy`] when the
    /// node does not read.
    pub fn write(&self, data: &[u8]) -> Result<(), Error> {
        let input = self.terminal()?;
        self.acts()?;
        if data.is_empty() {
            return Ok(());
        }
        offer(&input, Input::Typed(data.to_vec()))
    }

    /// Says how large the terminal is shown.
    ///
    /// # Errors
    ///
    /// As [`Session::write`], and [`Error::BadRequest`] for no columns or no rows.
    pub fn resize(&self, columns: u16, rows: u16) -> Result<(), Error> {
        if columns == 0 || rows == 0 {
            let words = "a terminal has at least one column and one row";
            return Err(Error::BadRequest(words.to_owned()));
        }
        let input = self.terminal()?;
        self.acts()?;
        offer(&input, Input::Resized(columns, rows))
    }

    /// Sends a Break, where [`Event::Opened`] says that one can be sent.
    ///
    /// # Errors
    ///
    /// As [`Session::write`].
    pub fn send_break(&self) -> Result<(), Error> {
        let input = self.terminal()?;
        self.acts()?;
        offer(&input, Input::Break)
    }

    /// Only watches from now on, or not any more. While it does nothing that is typed or clicked is sent, and no size or
    /// clipboard; every key and button that is down is let go first.
    ///
    /// # Errors
    ///
    /// [`Error::Busy`] when what is down cannot be let go: it goes on as it was.
    pub fn watch(&self, only: bool) -> Result<(), Error> {
        let mut state = lock(&self.state);
        if let (true, Some(Live::Desktop { commands, .. })) = (only, &state.live) {
            offer(commands, Command::LetGo)?;
        }
        state.view_only = only;
        Ok(())
    }

    /// That what the person does is sent.
    fn acts(&self) -> Result<(), Error> {
        if lock(&self.state).view_only {
            return Err(Error::ViewOnly);
        }
        Ok(())
    }

    /// Says that `bytes` more of the terminal's output were read. With a megabyte of it unread the machine is not read
    /// from until this is said.
    pub fn output_read(&self, bytes: usize) {
        self.queue.read(self.id, bytes);
    }

    /// Presses or lets go a key: an X11 keysym, and a number that is the same for both, or 0.
    ///
    /// # Errors
    ///
    /// [`Error::NotNow`] when no desktop is open, [`Error::NotAllowed`] when it may only be seen, [`Error::Busy`] when
    /// the node does not read.
    pub fn key(&self, keysym: u32, code: u32, down: bool) -> Result<(), Error> {
        self.control(Command::Key { keysym, code, down })
    }

    /// Moves the pointer to a pixel of the picture with these buttons down.
    ///
    /// # Errors
    ///
    /// As [`Session::key`].
    pub fn pointer(&self, x: i32, y: i32, buttons: u16) -> Result<(), Error> {
        self.control(Command::Pointer {
            at: (x, y),
            buttons,
        })
    }

    /// Puts `clip` on the node's clipboard in place of what it holds: in every format the node takes.
    ///
    /// # Errors
    ///
    /// As [`Session::key`].
    pub fn set_clipboard(&self, clip: Clip) -> Result<(), Error> {
        let (desktop, commands) = self.desktop()?;
        if !desktop.clipboard() {
            return Err(Error::NotAllowed);
        }
        self.acts()?;
        offer(&commands, Command::Clipboard(clip))
    }

    /// Asks for what the node's clipboard holds, which comes as [`Event::Copied`].
    ///
    /// # Errors
    ///
    /// As [`Session::key`].
    pub fn ask_clipboard(&self) -> Result<(), Error> {
        let (desktop, commands) = self.desktop()?;
        if !desktop.clipboard() {
            return Err(Error::NotAllowed);
        }
        offer(&commands, Command::AskClipboard)
    }

    /// Asks for the whole picture again.
    ///
    /// # Errors
    ///
    /// [`Error::NotNow`] when no desktop is open, [`Error::Busy`] when the node does not read.
    pub fn refresh(&self) -> Result<(), Error> {
        offer(&self.desktop()?.1, Command::Refresh)
    }

    /// Plays the machine's sound here, or stops. [`Event::Sound`] says when it does, a notice why it does not.
    ///
    /// # Errors
    ///
    /// [`Error::NotNow`] when no desktop is open, [`Error::Busy`] when the machine does not read.
    pub fn play_sound(&self, on: bool) -> Result<(), Error> {
        // What was left when it was muted is old by now.
        if let (true, Some(kept)) = (on, &self.heard) {
            kept.clear();
        }
        offer(&self.desktop()?.1, Command::Sound(on))
    }

    /// What of the machine's sound has arrived since it was last read.
    ///
    /// Waits up to `wait_ms` when nothing has, and never longer than 250 ms. Nothing arrived is a rate and a channel
    /// count of 0 and no samples. Silence is as many zero samples as its frames take. One answer is one rate and one
    /// channel count.
    ///
    /// # Errors
    ///
    /// [`Error::Unsupported`] when this core plays the sound itself.
    pub fn sound(&self, wait_ms: u32) -> Result<crate::model::Sound, Error> {
        let Some(kept) = &self.heard else {
            return Err(Error::Unsupported);
        };
        let wait = Duration::from_millis(u64::from(wait_ms.min(250)));
        Ok(match kept.read(wait) {
            Some(heard) => crate::model::Sound {
                rate: heard.rate,
                channels: u32::try_from(heard.channels).unwrap_or(u32::MAX),
                samples: Bytes(heard.samples),
            },
            None => crate::model::Sound {
                rate: 0,
                channels: 0,
                samples: Bytes(Vec::new()),
            },
        })
    }

    /// Asks for the machine's screen to be this large. What comes of it is seen in the picture, or told as a notice.
    ///
    /// # Errors
    ///
    /// As [`Session::key`], [`Error::NotAllowed`] when its size cannot be asked for, and [`Error::BadRequest`] for a side
    /// without pixels.
    pub fn resize_screen(&self, width: u32, height: u32) -> Result<(), Error> {
        if width == 0 || height == 0 {
            return Err(Error::BadRequest(
                "a screen has at least one pixel".to_owned(),
            ));
        }
        let (desktop, commands) = self.desktop()?;
        if !desktop.resizes() {
            return Err(Error::NotAllowed);
        }
        self.acts()?;
        offer(&commands, Command::Resize(width, height))
    }

    /// Copies `area` of the picture into `pixels` as BGRA, rows `stride` bytes apart.
    ///
    /// # Errors
    ///
    /// [`Error::NotNow`] before there is a picture, [`Error::BadRequest`] when it or `pixels` does not hold the area.
    pub fn read_picture(&self, area: Area, stride: usize, pixels: &mut [u8]) -> Result<(), Error> {
        match self.desktop()?.0.read(area, stride, pixels) {
            Some(true) => Ok(()),
            Some(false) => Err(Error::BadRequest(
                "the area is not inside the picture and the buffer".to_owned(),
            )),
            None => Err(Error::NotNow),
        }
    }

    /// Ends the session and withdraws its question.
    pub fn end(&self) {
        let live = {
            let mut state = lock(&self.state);
            state.closing = true;
            state.live.clone()
        };
        self.changed.notify_all();
        match live {
            Some(live) => live.close(),
            // The thread that opens it may be long in the network, and has nothing more to say.
            None => self.tell_ended(Over::new(Ending::Closed, "")),
        }
    }

    fn terminal(&self) -> Result<SyncSender<Input>, Error> {
        match &lock(&self.state).live {
            Some(Live::Terminal { input, .. }) => Ok(input.clone()),
            _ => Err(Error::NotNow),
        }
    }

    fn desktop(&self) -> Result<(Arc<Desktop>, SyncSender<Command>), Error> {
        match &lock(&self.state).live {
            Some(Live::Desktop { desktop, commands }) => {
                Ok((Arc::clone(desktop), commands.clone()))
            }
            _ => Err(Error::NotNow),
        }
    }

    fn control(&self, command: Command) -> Result<(), Error> {
        let (desktop, commands) = self.desktop()?;
        if !desktop.controls() {
            return Err(Error::NotAllowed);
        }
        self.acts()?;
        offer(&commands, command)
    }

    pub(crate) fn closing(&self) -> bool {
        lock(&self.state).closing
    }

    /// Has the collection remember this session. That it cannot is no reason to end the session.
    fn remember(&self, what: impl FnOnce(&Memory) -> Result<(), bohio_app_collection::Error>) {
        if let Some(Err(error)) = self.memory.as_ref().map(what) {
            tracing::warn!(session = self.id, %error, "the history was not kept");
        }
    }

    /// What is remembered and kept for the relay `from`, or for the machine that is opened.
    fn holds<'a>(&'a self, from: Option<&'a Relayed>) -> (Option<&'a Memory>, Option<&'a Keeper>) {
        match from {
            Some(relay) => (relay.memory.as_ref(), relay.keeper.as_ref()),
            None => (self.memory.as_ref(), self.keeper.as_ref()),
        }
    }

    /// Puts `question` to the person, unless what the collection remembers answers it. `None` when the session is over.
    pub(crate) fn put(&self, question: Question) -> Option<u64> {
        self.put_for(question, None)
    }

    /// As [`Session::put`], for the relay `from` when it is one that asks.
    pub(crate) fn put_for(&self, question: Question, from: Option<&Arc<Relayed>>) -> Option<u64> {
        let question = match from {
            Some(relay) => relay.told(question),
            None => question,
        };
        let question = question.plain();
        let (memory, keeper) = self.holds(from.map(Arc::as_ref));
        let shown = question.identity.as_ref();
        let known = shown.and_then(|shown| Some((shown, memory?.trusted(&shown.machine)?)));
        let answer = known.map(|(shown, known)| {
            if known.fingerprint == shown.fingerprint {
                if from.is_none() {
                    let is = (shown.machine.clone(), shown.fingerprint.clone());
                    lock(&self.state).known.get_or_insert(is);
                }
                (Reply::trusting(&known.fingerprint, false), None)
            } else {
                (Reply::declined(), Some(another_key(shown, &known)))
            }
        });
        // It would be given a password.
        let answer = answer.or_else(|| {
            let unshown = shown.is_none() && from.is_none();
            let words = unshown.then(|| self.keyless()).flatten()?;
            Some((Reply::declined(), Some(words)))
        });
        let mut state = lock(&self.state);
        if state.closing || state.told {
            return None;
        }
        state.identified |= shown.is_some() && from.is_none();
        let keepable = shown.is_some() && memory.is_some();
        // Nothing is given to a machine that is not trusted.
        let keeper = keeper.filter(|_| state.distrusted.is_none());
        let known = keeper.is_some_and(|keeper| keeper.may_know(&question));
        let number = state.questions.put(question.clone(), from.cloned());
        match answer {
            Some((reply, distrusted)) => {
                state.questions.answer(number, reply);
                if distrusted.is_some() {
                    state.distrusted = distrusted;
                }
            }
            None if known => {
                drop(state);
                self.look_up(number, question, from.cloned());
            }
            None => self.queue.push(Event::Asked {
                session: self.id,
                number,
                question,
                keepable,
                vaults: Vec::new(),
                from_vault: false,
            }),
        }
        Some(number)
    }

    /// Answers the question `number` with the password `reference` names in a vault.
    fn give(&self, number: u64, reference: String) -> Result<(), Error> {
        let state = lock(&self.state);
        if state.closing {
            return Err(Error::NoQuestion);
        }
        let waiting = state.questions.waiting(number).cloned();
        let question = waiting.ok_or(Error::NoQuestion)?;
        let from = state.questions.of(number);
        drop(state);
        let keeper = self.holds(from.as_deref()).1;
        if !keeper.is_some_and(|keeper| keeper.may_hold(&question)) {
            let why = "no login of a vault answers this question";
            return Err(Error::BadRequest(why.to_owned()));
        }
        let session = self.me.clone();
        spawn("app-vault", move || {
            if let Some(session) = session.upgrade()
                && let Some(keeper) = session.holds(from.as_deref()).1
            {
                vault::give(&session, keeper, number, &question, reference, from.clone());
            }
        })
    }

    /// Looks for the answer to `question` in the vaults; the person is asked when it is not there.
    fn look_up(&self, number: u64, question: Question, from: Option<Arc<Relayed>>) {
        let session = self.me.clone();
        let looked = spawn("app-vault", move || {
            if let Some(session) = session.upgrade()
                && let Some(keeper) = session.holds(from.as_deref()).1
            {
                vault::look_up(&session, keeper, number, &question, from.clone());
            }
        });
        if looked.is_err() {
            self.hand_over(number, Offered::default());
        }
    }

    /// Asks the person the question `number`, if it still waits, with what the vaults can do about it.
    pub(crate) fn hand_over(&self, number: u64, offered: Offered) {
        let state = lock(&self.state);
        if state.told || state.closing {
            return;
        }
        if let Some(question) = state.questions.waiting(number) {
            self.queue.push(Event::Asked {
                session: self.id,
                number,
                question: question.clone(),
                keepable: false,
                vaults: offered.places,
                from_vault: offered.from_vault,
            });
        }
    }

    /// Answers the question `number` in place of the person.
    pub(crate) fn fill(&self, number: u64, reply: Reply) {
        lock(&self.state).questions.answer(number, reply);
        self.changed.notify_all();
    }

    /// Tells the person something, unless the end was told already.
    pub(crate) fn notice(&self, words: String) {
        self.said(Said::Wrong(words));
    }

    /// What was typed let the person in, so what is to be kept is.
    pub(crate) fn let_in(&self) {
        self.keeper.iter().for_each(Keeper::let_in);
        self.keep_typed(None);
    }

    /// The relay `relay` let the person in.
    pub(crate) fn let_in_relay(&self, relay: &Arc<Relayed>) {
        relay.keeper.iter().for_each(Keeper::let_in);
        if relay.keeper.as_ref().is_some_and(Keeper::settle) {
            self.keep_typed(Some(Arc::clone(relay)));
        }
    }

    fn keep_typed(&self, from: Option<Arc<Relayed>>) {
        // Held while it is kept: a session that ends at once would take what was typed with it.
        let holds = |me: &Arc<Self>| me.holds(from.as_deref()).1.is_some();
        let Some(session) = self.me.upgrade().filter(holds) else {
            return;
        };
        let kept = spawn("app-vault", move || {
            if let Some(keeper) = session.holds(from.as_deref()).1 {
                vault::keep_typed(&session, keeper, from.clone());
            }
        });
        if let Err(error) = kept {
            self.notice(format!("the password was not kept: {error}"));
        }
    }

    /// Another connection to the machine begins, which shows itself anew.
    pub(crate) fn anew(&self) {
        let mut state = lock(&self.state);
        state.identified = false;
        state.distrusted = None;
        state.declined = false;
    }

    /// As [`Session::let_in`], for one that connects again and again: what is kept may be given at the next.
    pub(crate) fn let_in_again(&self) {
        self.keeper.iter().for_each(Keeper::let_in);
        if self.keeper.as_ref().is_some_and(Keeper::settle) {
            self.let_in();
        }
    }

    /// How the question `number` ended, waiting up to `wait` for that; `None` while it stands.
    pub(crate) fn outcome(&self, number: u64, wait: Duration) -> Option<&'static str> {
        let until = Instant::now() + wait.min(LONGEST_WAIT);
        let mut state = lock(&self.state);
        loop {
            let over = match state.questions.outcome(number) {
                Ok(outcome) => return Some(outcome),
                Err(over) => over,
            };
            if state.closing {
                return Some(word::CANCELLED);
            }
            let until = over.map_or(until, |over| over.min(until));
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return state.questions.outcome(number).ok();
            }
            state = self
                .changed
                .wait_timeout(state, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// What was filled in for the question `number`, once.
    pub(crate) fn take_answer(&self, number: u64) -> Map {
        lock(&self.state).questions.take(number)
    }

    /// Lets go of the question `number`.
    pub(crate) fn withdraw(&self, number: u64) {
        let mut state = lock(&self.state);
        if state.questions.withdraw(number) && !state.told {
            self.queue.push(Event::Withdrawn {
                session: self.id,
                number,
            });
        }
    }

    /// Why this is not the machine that was trusted: that one has a key, and this one showed none.
    pub(crate) fn keyless(&self) -> Option<String> {
        let memory = self.memory.as_ref()?;
        let opening = &memory.opening;
        if !here::may_lack_key(&opening.scheme) || lock(&self.state).identified {
            return None;
        }
        let known = memory.trusted(&opening.address)?;
        Some(format!(
            "{} is known by a key, and showed none now. Somebody may be in its place. If it was set up anew, forget it \
             among the trusted machines and open it again",
            known.machine
        ))
    }

    /// Whether the node with the id `node` is the one the person means; `false` when the session ends meanwhile.
    pub(crate) fn ask(&self, node: PeerId, known_as: &str) -> bool {
        self.ask_for(node, known_as, None)
    }

    /// As [`Session::ask`], for the relay `from` when it is the one that shows itself.
    pub(crate) fn ask_for(
        &self,
        node: PeerId,
        known_as: &str,
        from: Option<&Arc<Relayed>>,
    ) -> bool {
        let shown = Shown::new(known_as, "bohio", &node.to_string());
        let question = Question::identity("Is this the machine you mean?", shown);
        self.trusts_for(&question, from)
    }

    /// Whether the person trusts whom `question` shows; `false` when the session ends meanwhile.
    fn trusts(&self, question: &Question) -> bool {
        self.trusts_for(question, None)
    }

    /// As [`Session::trusts`], for the relay `from` when it is one that shows itself.
    pub(crate) fn trusts_for(&self, question: &Question, from: Option<&Arc<Relayed>>) -> bool {
        let Some(number) = self.put_for(question.clone(), from) else {
            return false;
        };
        let outcome = loop {
            if let Some(outcome) = self.outcome(number, LONGEST_WAIT) {
                break outcome;
            }
        };
        let trusts = outcome == word::ANSWERED && question.trusts(&self.take_answer(number));
        self.withdraw(number);
        trusts
    }

    /// Why the machine is not the one that was meant, once.
    fn distrusted(&self) -> Option<String> {
        lock(&self.state).distrusted.take()
    }

    /// As [`Session::distrusted`], when the person has not said so themselves.
    pub(crate) fn warning(&self) -> Option<String> {
        self.distrusted().filter(|_| !lock(&self.state).declined)
    }

    /// Whether the machine was trusted and is not any more, or is known by another key.
    pub(crate) fn is_forgotten(&self) -> bool {
        let Some(memory) = &self.memory else {
            return false;
        };
        let known = lock(&self.state).known.clone();
        let address = &memory.opening.address;
        let machine = known.as_ref().map_or(address, |(machine, _)| machine);
        let now = memory.trusted(machine);
        let now = now.map(|trusted| (machine.clone(), trusted.fingerprint));
        if known.is_none() {
            lock(&self.state).known = now;
            return false;
        }
        known != now
    }

    /// The end of a session whose machine is not the one that was meant.
    pub(crate) fn said_no(&self) -> Option<Over> {
        let words = self.distrusted()?;
        Some(Over::new(Ending::NotTrusted, words))
    }

    /// Tells that the session is open; `false` when this side has ended it.
    fn opened(&self, live: Live, node: Option<PeerId>) -> bool {
        let (controls, clipboard, resizes, breaks) = match &live {
            Live::Terminal { terminal, .. } => (true, false, false, terminal.breaks()),
            Live::Desktop { desktop, .. } => (
                desktop.controls(),
                desktop.clipboard(),
                desktop.resizes(),
                false,
            ),
        };
        let mut state = lock(&self.state);
        if state.closing {
            return false;
        }
        state.live = Some(live);
        state.opened = true;
        drop(state);
        // Before it is told: who hears of it may read the history at once.
        self.remember(|memory| memory.went("opened"));
        let state = lock(&self.state);
        if state.told {
            return false;
        }
        self.queue.push(Event::Opened {
            session: self.id,
            node: node.map(|node| node.to_string()),
            controls,
            clipboard,
            resizes,
            breaks,
            view_only: state.view_only,
        });
        if let (true, Some(Live::Desktop { commands, .. })) = (state.play_sound, &state.live) {
            // The queue is new, so there is room.
            let _ = commands.try_send(Command::Sound(true));
        }
        drop(state);
        self.let_in();
        true
    }

    fn tell_ended(&self, over: Over) {
        let mut state = lock(&self.state);
        state.live = None;
        if std::mem::replace(&mut state.told, true) {
            return;
        }
        let over = if state.closing {
            Over::new(Ending::Closed, "")
        } else {
            over
        };
        let opened = state.opened;
        drop(state);
        if let (false, Ok(ending)) = (opened, over.ending.to_value()) {
            self.remember(|memory| {
                memory.went(TryAsRef::<str>::try_as_ref(&ending).unwrap_or("failed"))
            });
        }
        self.queue.ended(Event::Ended {
            session: self.id,
            ending: over.ending,
            code: over.code,
            words: over.words,
        });
    }

    /// Tells what a search found, unless the end was told already.
    pub(crate) fn tell(&self, tell: impl FnOnce(&Queue)) {
        let state = lock(&self.state);
        if !state.told {
            tell(&self.queue);
        }
    }

    /// Tells what the desktop said, unless the end was told already.
    fn said(&self, said: Said) {
        let state = lock(&self.state);
        if !state.told {
            let session = self.id;
            match said {
                Said::Wrong(words) => self.queue.push(Event::Notice { session, words }),
                Said::Copied(clip) => self.queue.push(Event::Copied { session, clip }),
                Said::ClipboardChanged => self.queue.latest(Event::ClipboardChanged { session }),
                Said::Bell => self.queue.latest(Event::Bell { session }),
                Said::Sound(playing) => self.queue.latest(Event::Sound { session, playing }),
                Said::Screen(name, locks, sound) => self.queue.latest(Event::Screen {
                    session,
                    name,
                    sound,
                    locks: locks.map(|locks| Locks {
                        caps: locks.caps,
                        num: locks.num,
                        scroll: locks.scroll,
                    }),
                }),
                Said::Pointer(model, picture) => {
                    let side = |length: u64| u32::try_from(length).unwrap_or(0);
                    self.queue.latest(Event::Pointer {
                        session,
                        width: side(model.width),
                        height: side(model.height),
                        hot_x: side(model.hot_x),
                        hot_y: side(model.hot_y),
                        rgba: Bytes(picture),
                    });
                }
            }
        }
    }

    /// Opens what `job` says and stays with it to its end.
    fn run(self: &Arc<Self>, job: &Job) -> Result<(Over, Held), Over> {
        let to = match &job.way {
            Way::Here(target) => {
                let asker = bohio_api::Asker::into_object(Person(Arc::clone(self)));
                return match target.open(asker)? {
                    Here::Terminal(terminal) => {
                        let terminal = Arc::new(Tty::here(terminal));
                        let over = self.run_terminal(None, &terminal);
                        Ok((over, Held::Terminal(terminal)))
                    }
                    Here::Screen(desktop) => {
                        if let Some(words) = self.keyless() {
                            return Err(Over::new(Ending::NotTrusted, words));
                        }
                        let over = self.run_desktop(None, &desktop);
                        Ok((over, Held::Desktop(desktop)))
                    }
                };
            }
            Way::Node(to) => to,
        };
        match &to.show {
            Show::Terminal(what) => {
                let (connection, shell) = self.reach(to, what.needs(), |link, patience| {
                    what.open(link, patience.unwrap_or(terminal::START))
                })?;
                let node = connection.host();
                let terminal = Arc::new(Tty::node(node, shell));
                let over = self.run_terminal(Some(node), &terminal);
                Ok((over, Held::Node(connection)))
            }
            Show::Desktop(display) => {
                let (connection, gui) =
                    self.reach(to, desktop::NEEDS, |link, _| desktop::open(link))?;
                let node = connection.host();
                let display = desktop::display(&gui.state(), display.as_deref())
                    .map_err(|words| Over::new(Ending::Failed, words))?;
                let desktop =
                    Desktop::node(node, gui, display).map_err(|error| Over::lost(&node, &error))?;
                let over = self.run_desktop(Some(node), &Arc::new(desktop));
                Ok((over, Held::Node(connection)))
            }
        }
    }

    /// Reaches what `to` says and opens `first` there, which `needs` that much; it is given how long to wait when that
    /// is longer than usual.
    fn reach<T>(
        self: &Arc<Self>,
        to: &ToNode,
        needs: &'static str,
        first: impl Fn(&Connection, Option<Duration>) -> Result<T, bohio_client::Error>,
    ) -> Result<(Connection, T), Over> {
        let endpoint =
            address::endpoint(&to.dial).map_err(|words| Over::new(Ending::Unreachable, words))?;
        if self.closing() {
            return Err(Over::new(Ending::Closed, ""));
        }
        let reach = Reach {
            endpoint: &endpoint,
            address: &to.address,
            identity: &to.identity,
            expected: to.expected,
            needs,
        };
        let ask = {
            let (session, known_as) = (Arc::clone(self), to.known_as.clone());
            move |node| session.ask(node, &known_as)
        };
        let Some(machine) = &to.machine else {
            return link::open(&reach, ask, |link| first(link, None));
        };
        let link = machine.open(&reach, ask, |question| self.trusts(&question))?;
        let made = first(&link, Some(behind::PATIENCE))
            .map_err(|error| behind::refusal(&error, &machine.known_as, needs))?;
        Ok((link, made))
    }

    fn run_terminal(&self, node: Option<PeerId>, terminal: &Arc<Tty>) -> Over {
        let (input, given) = sync_channel(WAITING_INPUTS);
        let writer = spawn("app-terminal", {
            let terminal = Arc::clone(terminal);
            move || terminal.write(&given)
        });
        if let Err(error) = writer {
            return Over::new(Ending::Failed, error.to_string());
        }
        let live = Live::Terminal {
            terminal: Arc::clone(terminal),
            input,
        };
        let over = if self.opened(live, node) {
            terminal.read(
                |data| self.queue.output(self.id, data, || self.closing()),
                |words| self.said(Said::Wrong(words)),
            )
        } else {
            Over::new(Ending::Closed, "")
        };
        terminal.close();
        over
    }

    fn run_desktop(self: &Arc<Self>, node: Option<PeerId>, desktop: &Arc<Desktop>) -> Over {
        let (commands, given) = desktop::commands();
        let writer = spawn("app-desktop", {
            let (session, desktop) = (Arc::clone(self), Arc::clone(desktop));
            move || desktop.work(&given, &session.speakers, |said| session.said(said))
        });
        if let Err(error) = writer {
            return Over::new(Ending::Failed, error.to_string());
        }
        let live = Live::Desktop {
            desktop: Arc::clone(desktop),
            commands,
        };
        let over = if self.opened(live, node) {
            desktop.show(
                &self.videos,
                |size, area| self.queue.picture(self.id, size, area),
                |said| self.said(said),
            )
        } else {
            Over::new(Ending::Closed, "")
        };
        desktop.close();
        over
    }
}

/// Why `shown` is refused: the machine was trusted by another key.
fn another_key(shown: &Shown, known: &Trusted) -> String {
    format!(
        "{} is known by another key: it proved {} and not {}. Somebody may be in its place. If it was set up anew, \
         forget it among the trusted machines and open it again",
        shown.machine, shown.fingerprint, known.fingerprint
    )
}

impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Session")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}
