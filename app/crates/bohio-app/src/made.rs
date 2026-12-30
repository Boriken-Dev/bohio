//! A node for one machine that runs no Bohío, whose sources open the machine as this program would.
//!
//! What the machine wants to know is asked of the person here, never of the app that opened it, and no answer leaves this
//! program.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use bohio::Permission;
use bohio::access::{Capability, Sources};
use bohio_api::ask::Question;
use bohio_api::model::{DesktopOpen, ExecStart, SourceInfo, TerminalOpen};
use bohio_api::vocab::ask as word;
use bohio_api::{
    Asked, Asker, DesktopSession, DesktopSource, Directory, ExecSource, FilesSource, Process,
    Terminal, TerminalSource, vocab,
};
use bohio_nt::{Nt, NtSettings};
use bohio_ssh::{Ssh, SshSettings};
use guatiao::library::{Instance, Object, ProviderError};
use guatiao::{FromValue, Map, Status, Value};

use crate::app::Session;
use crate::here::{Target, What};
use crate::questions::{Person, Put};

/// How long the person has for a question an app's visit brings up. They may not be there.
const TIME_TO_ANSWER: Duration = Duration::from_secs(120);
/// How long nothing more is asked for a machine after the person said no or did not answer.
const LEFT_ALONE: Duration = Duration::from_secs(60);
/// What an app hears of a machine that does not open. The rest is for the person here: it names accounts, addresses and keys.
const NOT_OPENED: &str = "the machine cannot be opened now";
/// What an app hears when the account may not do what it asked for.
const NOT_ALLOWED: &str = "the machine does not allow it";
/// The name of the one source of each kind.
const SOURCE: &str = "machine";

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The person here, asked for one machine whatever app uses it.
pub(crate) struct Asks {
    session: Arc<Session>,
    unanswered: Mutex<Option<Instant>>,
    /// What the person was last told, until the machine opens again.
    told: Mutex<Option<String>>,
}

impl Asks {
    pub(crate) fn new(session: Arc<Session>) -> Arc<Self> {
        Arc::new(Self {
            session,
            unanswered: Mutex::default(),
            told: Mutex::default(),
        })
    }

    fn asker(self: &Arc<Self>) -> Object<dyn Asker> {
        Asker::into_object(Attending(Arc::clone(self)))
    }

    /// Whether what this machine opens with may be kept, or refused, now that it is open.
    fn opened(&self) -> Result<(), ProviderError> {
        if let Some(words) = self.session.keyless() {
            return Err(self.not_opened(Status::GUATIAO_ERR_REFUSED, words));
        }
        *lock(&self.told) = None;
        self.session.let_in_again();
        Ok(())
    }

    fn left_alone(&self) -> bool {
        lock(&self.unanswered).is_some_and(|at| at.elapsed() < LEFT_ALONE)
    }

    /// Tells the person `why` the machine did not open, and answers what the app hears of it.
    fn not_opened(&self, status: Status, why: String) -> ProviderError {
        tracing::info!(session = self.session.id(), %why, "a machine did not open for an app");
        let warning = self.session.warning();
        // Who said no knows why.
        if warning.is_some() || !self.left_alone() {
            let words = warning.unwrap_or(why);
            if lock(&self.told).replace(words.clone()).as_ref() != Some(&words) {
                self.session.notice(words);
            }
        }
        ProviderError::new(status, NOT_OPENED)
    }
}

/// [`Asks`], as a provider has it.
struct Attending(Arc<Asks>);

impl Asker for Attending {
    fn who(&self) -> Result<String, ProviderError> {
        Person(Arc::clone(&self.0.session)).who()
    }

    fn answered_by(&self) -> Result<String, ProviderError> {
        Ok(word::PERSON.to_owned())
    }

    fn ask(&self, mut question: Question) -> Result<Object<dyn Asked>, ProviderError> {
        if question.identity.is_some() {
            // It comes first at every connection, and ends what an earlier one led to.
            self.0.session.anew();
        }
        let time = u64::try_from(TIME_TO_ANSWER.as_millis()).unwrap_or(u64::MAX);
        question.time_ms = Some(question.time_ms.unwrap_or(time).min(time));
        let put = (!self.0.left_alone()).then(|| Person(Arc::clone(&self.0.session)).put(question));
        let answer = Answer {
            put,
            asks: Arc::clone(&self.0),
            is_over: AtomicBool::new(false),
        };
        Ok(answer.into_object())
    }
}

/// A question that was put to the person, or was not since they are left alone for now.
struct Answer {
    put: Option<Put>,
    asks: Arc<Asks>,
    /// How it ended was told.
    is_over: AtomicBool,
}

impl Drop for Answer {
    fn drop(&mut self) {
        // The machine did not wait for the answer. It would ask the same at the next try.
        if self.put.is_some() && !self.is_over.load(Ordering::SeqCst) {
            *lock(&self.asks.unanswered) = Some(Instant::now());
        }
    }
}

impl Asked for Answer {
    fn outcome(&self, wait_ms: u64) -> Result<Option<String>, ProviderError> {
        let Some(put) = &self.put else {
            return Ok(Some(word::DECLINED.to_owned()));
        };
        let outcome = put.outcome(wait_ms)?;
        if outcome.is_some() {
            self.is_over.store(true, Ordering::SeqCst);
        }
        if let Some(word::DECLINED | word::TIMED_OUT) = outcome.as_deref() {
            *lock(&self.asks.unanswered) = Some(Instant::now());
        }
        Ok(outcome)
    }

    fn values(&self) -> Result<Map, ProviderError> {
        self.put
            .as_ref()
            .map_or_else(|| Ok(Map::new()), Put::values)
    }
}

/// What an app hears of a source: that it asks is nothing to the app, and why it is not there is for the person.
fn told(mut info: SourceInfo) -> SourceInfo {
    info.offers.retain(|word| word != vocab::terminal::ASKS);
    if let Some(reason) = &mut info.reason {
        *reason = NOT_OPENED.to_owned();
    }
    info
}

/// A source of a provider, opened with the person's answers.
struct Opened<S> {
    source: S,
    asks: Arc<Asks>,
    /// One is opened at a time, since what a machine showed of itself belongs to one opening.
    one: Mutex<()>,
}

impl<S> Opened<S> {
    fn new(source: S, asks: &Arc<Asks>) -> Self {
        Self {
            source,
            asks: Arc::clone(asks),
            one: Mutex::default(),
        }
    }

    fn open<T>(
        &self,
        open: impl FnOnce(&S, Object<dyn Asker>) -> Result<T, ProviderError>,
    ) -> Result<T, ProviderError> {
        let _one = lock(&self.one);
        self.asks.session.anew();
        let opened = open(&self.source, self.asks.asker())
            .map_err(|why| self.asks.not_opened(why.status, why.message().to_string()))?;
        self.asks.opened()?;
        Ok(opened)
    }
}

impl TerminalSource for Opened<Instance<dyn TerminalSource>> {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        self.source.describe().map(told)
    }

    fn open(&self, request: TerminalOpen) -> Result<Object<dyn Terminal>, ProviderError> {
        self.open(|source, asker| source.open_asking(request, asker))
    }

    fn open_asking(
        &self,
        request: TerminalOpen,
        _: Object<dyn Asker>,
    ) -> Result<Object<dyn Terminal>, ProviderError> {
        TerminalSource::open(self, request)
    }
}

impl DesktopSource for Opened<Instance<dyn DesktopSource>> {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        self.source.describe().map(told)
    }

    fn open(&self) -> Result<Object<dyn DesktopSession>, ProviderError> {
        self.open(|source, asker| source.open_with(DesktopOpen::default(), asker))
    }

    fn open_with(
        &self,
        request: DesktopOpen,
        _: Object<dyn Asker>,
    ) -> Result<Object<dyn DesktopSession>, ProviderError> {
        self.open(|source, asker| source.open_with(request, asker))
    }
}

/// A machine reached with ssh: one connection for its terminals, its commands and its files, which asks by itself.
struct Shells {
    ssh: Ssh,
    asks: Arc<Asks>,
    /// The system's own client opens it, whose words name addresses and files.
    is_outside: bool,
}

impl Shells {
    fn used<T>(&self, done: Result<T, ProviderError>) -> Result<T, ProviderError> {
        let done = done.map_err(|why| match self.ssh.trouble() {
            Some(trouble) => self.asks.not_opened(why.status, trouble),
            None if self.is_outside => self.asks.not_opened(why.status, why.message().to_string()),
            // What the machine said to what the app asked for.
            None => why,
        })?;
        self.asks.opened()?;
        Ok(done)
    }
}

impl TerminalSource for Shells {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        TerminalSource::describe(&self.ssh).map(told)
    }

    fn open(&self, request: TerminalOpen) -> Result<Object<dyn Terminal>, ProviderError> {
        self.used(TerminalSource::open(&self.ssh, request))
    }
}

impl ExecSource for Shells {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        ExecSource::describe(&self.ssh).map(told)
    }

    fn start(&self, request: ExecStart) -> Result<Object<dyn Process>, ProviderError> {
        self.used(self.ssh.start(request))
    }
}

impl FilesSource for Shells {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        FilesSource::describe(&self.ssh).map(told)
    }

    fn open_dir(&self, path: &str) -> Result<Object<dyn Directory>, ProviderError> {
        self.used(self.ssh.open_dir(path))
    }

    fn rename_across(
        &self,
        from_root: &str,
        from: &str,
        to_root: &str,
        to: &str,
        overwrite: bool,
    ) -> Result<(), ProviderError> {
        self.used(
            self.ssh
                .rename_across(from_root, from, to_root, to, overwrite),
        )
    }
}

/// A Windows machine: one password for its desktop, its prompt, its commands and its files, asked for by itself.
struct Windows {
    settings: NtSettings,
    nt: Mutex<Arc<Nt>>,
    asks: Arc<Asks>,
}

impl Windows {
    fn new(settings: NtSettings, asks: &Arc<Asks>) -> Result<Self, ProviderError> {
        let nt = Nt::attended(settings.clone(), asks.asker())?;
        Ok(Self {
            settings,
            nt: Mutex::new(Arc::new(nt)),
            asks: Arc::clone(asks),
        })
    }

    /// The machine; anew after it turned a password down, so that the person is asked for another one.
    fn nt(&self) -> Result<Arc<Nt>, ProviderError> {
        let mut nt = lock(&self.nt);
        if nt.refusal().is_some() {
            *nt = Arc::new(Nt::attended(self.settings.clone(), self.asks.asker())?);
        }
        Ok(Arc::clone(&nt))
    }

    fn used<T>(
        &self,
        does: impl FnOnce(&Nt) -> Result<T, ProviderError>,
    ) -> Result<T, ProviderError> {
        let nt = self.nt()?;
        let done = does(&nt).map_err(|why| {
            let refused = why.status == Status::GUATIAO_ERR_REFUSED;
            match nt.refusal() {
                Some(words) => self.asks.not_opened(why.status, words.to_owned()),
                None if why.status == Status::GUATIAO_ERR_GONE
                    || (refused && self.asks.left_alone()) =>
                {
                    self.asks.not_opened(why.status, why.message().to_string())
                }
                // Its words name the account.
                None if refused => ProviderError::new(why.status, NOT_ALLOWED),
                None => why,
            }
        })?;
        self.asks.opened()?;
        Ok(done)
    }
}

impl DesktopSource for Windows {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        DesktopSource::describe(&*self.nt()?).map(told)
    }

    fn open(&self) -> Result<Object<dyn DesktopSession>, ProviderError> {
        self.open_with(DesktopOpen::default(), self.asks.asker())
    }

    fn open_with(
        &self,
        request: DesktopOpen,
        _: Object<dyn Asker>,
    ) -> Result<Object<dyn DesktopSession>, ProviderError> {
        let session = self
            .nt()?
            .open_with(request, self.asks.asker())
            .map_err(|why| self.asks.not_opened(why.status, why.message().to_string()))?;
        self.asks.opened()?;
        Ok(session)
    }
}

impl TerminalSource for Windows {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        TerminalSource::describe(&*self.nt()?).map(told)
    }

    fn open(&self, request: TerminalOpen) -> Result<Object<dyn Terminal>, ProviderError> {
        self.used(|nt| TerminalSource::open(nt, request))
    }
}

impl ExecSource for Windows {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        ExecSource::describe(&*self.nt()?).map(told)
    }

    fn start(&self, request: ExecStart) -> Result<Object<dyn Process>, ProviderError> {
        self.used(|nt| nt.start(request))
    }
}

impl FilesSource for Windows {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        FilesSource::describe(&*self.nt()?).map(told)
    }

    fn open_dir(&self, path: &str) -> Result<Object<dyn Directory>, ProviderError> {
        self.used(|nt| nt.open_dir(path))
    }

    fn rename_across(
        &self,
        from_root: &str,
        from: &str,
        to_root: &str,
        to: &str,
        overwrite: bool,
    ) -> Result<(), ProviderError> {
        self.used(|nt| nt.rename_across(from_root, from, to_root, to, overwrite))
    }
}

/// What a machine opened with `scheme` can give anybody.
pub(crate) fn acts(scheme: &str) -> &'static [Permission] {
    if scheme == "nt" {
        &[
            Permission::Info,
            Permission::GuiView,
            Permission::GuiSound,
            Permission::GuiInput,
            Permission::GuiClipboard,
            Permission::Shell,
            Permission::Exec,
            Permission::FsRead,
            Permission::FsWrite,
        ]
    } else if scheme == "ssh" {
        &[
            Permission::Info,
            Permission::Shell,
            Permission::Exec,
            Permission::FsRead,
            Permission::FsWrite,
        ]
    } else if crate::here::shows_a_screen(scheme) {
        &[
            Permission::Info,
            Permission::GuiView,
            Permission::GuiSound,
            Permission::GuiInput,
            Permission::GuiClipboard,
        ]
    } else {
        &[Permission::Info, Permission::Shell]
    }
}

/// The sources that reach `target`, and nothing of this computer.
///
/// # Errors
///
/// Why the provider takes none of its settings, for a person.
pub(crate) fn sources(target: Target, asks: &Arc<Asks>) -> Result<Sources, String> {
    let sources = Sources::unconfigured();
    let Target {
        scheme,
        settings,
        what,
    } = target;
    if scheme == "ssh" {
        let ssh = shells(&settings, asks)?;
        return Ok(sources
            .with_terminal(SOURCE, Arc::clone(&ssh) as Arc<dyn TerminalSource>)
            .with_exec(SOURCE, Arc::clone(&ssh) as Arc<dyn ExecSource>)
            .with_files(SOURCE, ssh)
            .with_access(Capability::Terminal, [SOURCE])
            .with_access(Capability::Exec, [SOURCE])
            .with_access(Capability::Files, [SOURCE]));
    }
    if scheme == "nt" {
        let settings = NtSettings::from_value(&settings).map_err(|why| why.to_string())?;
        let machine = Windows::new(settings, asks).map_err(|why| why.message().to_string())?;
        let machine = Arc::new(machine);
        return Ok(sources
            .with_desktop(SOURCE, Arc::clone(&machine) as Arc<dyn DesktopSource>)
            .with_terminal(SOURCE, Arc::clone(&machine) as Arc<dyn TerminalSource>)
            .with_exec(SOURCE, Arc::clone(&machine) as Arc<dyn ExecSource>)
            .with_files(SOURCE, machine)
            .with_access(Capability::Desktop, [SOURCE])
            .with_access(Capability::Terminal, [SOURCE])
            .with_access(Capability::Exec, [SOURCE])
            .with_access(Capability::Files, [SOURCE]));
    }
    Ok(match what {
        What::Terminal(offer, _) => {
            let source = offer.instantiate(&settings).map_err(not_made)?;
            sources
                .with_terminal(SOURCE, Arc::new(Opened::new(source, asks)))
                .with_access(Capability::Terminal, [SOURCE])
        }
        What::Screen(offer, _) => {
            let source = offer.instantiate(&settings).map_err(not_made)?;
            sources
                .with_desktop(SOURCE, Arc::new(Opened::new(source, asks)))
                .with_access(Capability::Desktop, [SOURCE])
        }
    })
}

fn not_made(why: guatiao::library::InstantiateError) -> String {
    crate::here::not_made(why).words
}

fn shells(settings: &Value, asks: &Arc<Asks>) -> Result<Arc<Shells>, String> {
    let settings = SshSettings::from_value(settings).map_err(|why| why.to_string())?;
    let is_outside = settings.client != "russh";
    let ssh = Ssh::attended(settings, asks.asker()).map_err(|why| why.message().to_string())?;
    Ok(Arc::new(Shells {
        ssh,
        asks: Arc::clone(asks),
        is_outside,
    }))
}
