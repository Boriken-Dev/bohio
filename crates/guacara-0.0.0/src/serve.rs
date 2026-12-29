//! Sharing what this program holds: with programs of this user on this computer, with paired machines, and as an SSH agent.
//!
//! A program that shares gives a [`Keeper`]: the library and the grants as they are now, one way to change what is kept, and a
//! way to ask the person. [`Shares`] does the rest on the threads of who calls it: it says who asks from the key a link
//! proved, puts a program nobody knows to the person and keeps their answer, asks at each use where the grant says so, and
//! ends what waits once what allowed it is gone. [`Questions`] is a queue a [`Keeper`] may ask through.
//!
//! Nothing served opens a vault: what a locked one holds is not there.

use alloc::collections::BTreeMap;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;
use core::sync::atomic::{AtomicBool, Ordering};
use core::time::Duration;
use std::net::TcpListener;

use batey::rests::{RestLimits, Rests};
use coqui_transport_pipe::Listener;
use guacara_api::guatiao::{Map, TryAsRef, Value};
use guacara_api::{Caller, ItemInfo, Looking, Outcome};
use guacara_link::{Asking, Identity, PeerId, Protocol, Serving as Answers};

use crate::peers::{Memory, Peers, fields_in_question, reads_private_key, sites_in_question};
use crate::ssh_agent::{self, SshAgent};
use crate::{Access, Ask, Asked, Asker, Guacara, InstanceSettings, ProgramSettings, Settings};

mod questions;

pub use questions::{Questions, Shown};

/// What a program that shares its vaults gives [`Shares`]. Every call may come from any thread, and several at once.
pub trait Keeper: Send + Sync {
    /// The library and the settings as they are now, taken together: `instances`, `peers`, `programs` and `ssh_agent` are
    /// read. It is asked for every request and while one waits, so it should be quick.
    fn now(&self) -> (Guacara, Settings);

    /// Changes what is kept, whole or not at all.
    ///
    /// # Errors
    ///
    /// Why nothing was kept: what `change` said, or that it could not be written.
    fn change(
        &self,
        change: &mut dyn FnMut(&mut Settings) -> Result<(), String>,
    ) -> Result<(), String>;

    /// Puts `question` to the person and waits for the answer, holding no lock that [`now`](Self::now) needs. Once `stands`
    /// says no, nobody waits for it any more.
    fn ask(&self, question: Question, stands: &dyn Fn() -> bool) -> Verdict;
}

/// What a machine or a program asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wants {
    /// One signature by an SSH key.
    Sign,
    /// The value of a secret.
    Read,
    /// To add an item.
    Add,
    /// To change an item.
    Change,
    /// To remove an item.
    Remove,
    /// To be allowed at all: a program that is not known yet. [`Verdict::Allowed`] says yes, with what it may use.
    Allow,
}

/// A question for the person. Its texts are what a vault, a program or another machine wrote: show them as such.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Question {
    /// Its number among those that wait, given by [`Questions`]; `0` before.
    pub id: u32,
    /// What is asked for.
    pub wants: Wants,
    /// The paired machine that asks, by its name here.
    pub machine: Option<String>,
    /// That machine's id.
    pub machine_id: Option<PeerId>,
    /// The program of this computer that asks, as far as it is known: by its name here, or, of one that asks to be
    /// allowed, where it runs from.
    pub program: Option<String>,
    /// The id of a program that proved one.
    pub program_id: Option<PeerId>,
    /// Where that program runs from now, as the system says.
    pub program_path: Option<String>,
    /// Of a request that who asks passes on: the id of who asked first, as it was told.
    pub asked_first: Option<PeerId>,
    /// The instance.
    pub instance: String,
    /// The item's id; empty for one that has none yet.
    pub item: String,
    /// The item's title.
    pub title: Option<String>,
    /// Of a change: the title it would have.
    pub renamed: Option<String>,
    /// Of an addition or a change: the sites it would be filled in on, when it says them, those the item does not have
    /// first: at most ten of those.
    pub sites: Option<Vec<String>>,
    /// Of an addition or a change: the kind it gives the item, when that is another than it has.
    pub becomes: Option<String>,
    /// What the item is (`key`, `login`, ...), when it could be looked up.
    pub kind: Option<String>,
    /// The fields it reads or sets; none of a read is the main one.
    pub fields: Vec<String>,
    /// Of a change: the fields it removes.
    pub dropped: Vec<String>,
    /// Of a read: whether it hands over a private key.
    pub private_key: bool,
}

impl Question {
    fn of(wants: Wants) -> Self {
        Self {
            id: 0,
            wants,
            machine: None,
            machine_id: None,
            program: None,
            program_id: None,
            program_path: None,
            asked_first: None,
            instance: String::new(),
            item: String::new(),
            title: None,
            renamed: None,
            sites: None,
            becomes: None,
            kind: None,
            fields: Vec::new(),
            dropped: Vec::new(),
            private_key: false,
        }
    }
}

/// How a question ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Verdict {
    /// The person let it.
    Yes,
    /// To a program that asked to be allowed ([`Wants::Allow`]), with what it was given.
    Allowed(Given),
    /// The person refused it.
    No,
    /// The person said nothing in time.
    TimedOut,
    /// What it was asked under no longer stands, or it could not be asked.
    Withdrawn,
}

/// What a machine is given as it is paired, or a program as it is allowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Given {
    /// What it may do with every instance.
    pub access: Access,
    /// Whether the person is asked at every use.
    pub confirm: bool,
}

/// Attended, so that a use can be confirmed; what is served opens nothing all the same.
fn caller(name: &str) -> Caller {
    let mut caller = Caller::new(name);
    caller.attended = true;
    caller
}

/// The parts of a question that are known before the library asks.
#[derive(Clone)]
struct Asks {
    wants: Wants,
    machine: Option<(String, PeerId)>,
    program: Option<String>,
    program_id: Option<PeerId>,
    program_path: Option<String>,
    asked_first: Option<PeerId>,
    fields: Vec<String>,
    /// The fields a change removes.
    dropped: Vec<String>,
    /// The kind an addition or a change gives.
    kind: Option<String>,
    /// The title an addition or a change gives.
    title: Option<String>,
    /// The sites an addition or a change gives.
    sites: Option<Vec<String>>,
}

impl Asks {
    /// What asks for `wants` and names nothing.
    fn plain(wants: Wants) -> Self {
        Self {
            wants,
            machine: None,
            program: None,
            program_id: None,
            program_path: None,
            asked_first: None,
            fields: Vec::new(),
            dropped: Vec::new(),
            kind: None,
            title: None,
            sites: None,
        }
    }

    fn of(asking: &Asking) -> Self {
        let through = asking.came_through().unwrap_or_default();
        Self {
            asked_first: through.first().copied(),
            ..Self::parts(asking)
        }
    }

    fn parts(asking: &Asking) -> Self {
        if let Some(writing) = &asking.write {
            return Self {
                fields: writing.fields.iter().map(|f| f.name.clone()).collect(),
                dropped: writing.drop.clone(),
                kind: writing.kind.clone(),
                title: writing.title.clone(),
                sites: writing.hosts.clone(),
                ..Self::plain(Wants::Change)
            };
        }
        if asking.remove.is_some() {
            return Self::plain(Wants::Remove);
        }
        let read = asking.read.as_ref();
        Self {
            fields: read.map_or_else(Vec::new, |reading| reading.fields.clone()),
            ..Self::plain(Wants::Read)
        }
    }
}

/// Puts one served request to the person, when the library asks for their yes.
struct Person {
    keeper: Arc<dyn Keeper>,
    /// To look the item up: it has no asker, so looking asks nobody.
    looks: Guacara,
    caller: Caller,
    asks: Asks,
    /// The instances the request was made over.
    instances: BTreeMap<String, InstanceSettings>,
    /// Whether what allowed the request still does.
    allowed: Box<dyn Fn(&Settings) -> bool + Send + Sync>,
    stop: Arc<AtomicBool>,
}

fn is_yes_or_no(wants: &Value) -> bool {
    TryAsRef::<Map>::try_as_ref(wants)
        .and_then(|schema| schema.get("type"))
        .and_then(TryAsRef::<str>::try_as_ref)
        == Some("boolean")
}

impl Asker for Person {
    fn ask(&self, ask: Ask) -> Asked {
        // Only ever a yes or no: a password is typed in the window, never for a request.
        let Some(id) = ask.item.filter(|_| is_yes_or_no(&ask.wants)) else {
            return Asked::Nobody;
        };
        let mut looking = Looking::default();
        looking.item.clone_from(&id);
        looking.caller = self.caller.clone();
        let looked = match id.as_str() {
            "" => None,
            _ => self.looks.look(&ask.instance, looking).ok(),
        };
        let new = id.is_empty()
            || looked
                .as_ref()
                .is_some_and(|looked| looked.outcome == Outcome::Missing);
        let item = looked.and_then(|looked| looked.item);
        let unknown = ItemInfo::default();
        let private_key = self.asks.wants == Wants::Read
            && reads_private_key(item.as_ref().unwrap_or(&unknown), &self.asks.fields);
        let wants = match self.asks.wants {
            Wants::Change if new => Wants::Add,
            wants => wants,
        };
        let held = item.as_ref().and_then(|item| item.title.clone());
        let given = self.asks.title.clone();
        let (title, renamed) = match wants {
            Wants::Add => (given, None),
            _ => {
                let renamed = given.filter(|given| held.as_ref() != Some(given));
                (held, renamed)
            }
        };
        let fields =
            |names: &[String]| fields_in_question(item.as_ref().unwrap_or(&unknown), names);
        let dropped = fields(&self.asks.dropped);
        let fields = fields(&self.asks.fields);
        let becomes = self.asks.kind.clone();
        let becomes = becomes.filter(|kind| item.as_ref().is_none_or(|item| item.kind != *kind));
        let question = Question {
            machine: self.asks.machine.as_ref().map(|(name, _)| name.clone()),
            machine_id: self.asks.machine.as_ref().map(|(_, id)| *id),
            program: self.asks.program.clone(),
            program_id: self.asks.program_id,
            program_path: self.asks.program_path.clone(),
            asked_first: self.asks.asked_first,
            private_key,
            title,
            renamed,
            sites: self
                .asks
                .sites
                .as_ref()
                .map(|sites| sites_in_question(item.as_ref(), sites).0),
            becomes,
            kind: item.map(|item| item.kind),
            fields,
            dropped,
            instance: ask.instance,
            item: id,
            ..Question::of(wants)
        };
        let instance = question.instance.clone();
        let held = self.instances.get(&instance);
        let stands = || {
            if self.stop.load(Ordering::SeqCst) {
                return false;
            }
            let (_, now) = self.keeper.now();
            now.instances.get(&instance) == held && (self.allowed)(&now)
        };
        match self.keeper.ask(question, &stands) {
            Verdict::Yes => Asked::Answered(Value::from(true)),
            Verdict::No | Verdict::Allowed(_) => Asked::Declined,
            Verdict::TimedOut => Asked::TimedOut,
            Verdict::Withdrawn => Asked::Cancelled,
        }
    }
}

/// Shares what a [`Keeper`] holds. Clones share what is remembered from one request to the next: what was asked, how often a
/// person was, and where listings go on.
#[derive(Clone)]
pub struct Shares {
    keeper: Arc<dyn Keeper>,
    /// Who the library is asked for, of each of the three.
    keys: String,
    machines: String,
    programs: String,
    of_machines: Memory,
    of_programs: Memory,
    introductions: Introductions,
}

impl fmt::Debug for Shares {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Shares").finish_non_exhaustive()
    }
}

impl Shares {
    /// Shares what `keeper` holds. The library is asked as `<name>-ssh-agent`, `<name>-machines` and `<name>-programs`: the
    /// names its providers and its record see.
    #[must_use]
    pub fn new(name: &str, keeper: Arc<dyn Keeper>) -> Self {
        Self {
            keeper,
            keys: format!("{name}-ssh-agent"),
            machines: format!("{name}-machines"),
            programs: format!("{name}-programs"),
            of_machines: Memory::queueing(),
            of_programs: Memory::queueing(),
            introductions: introductions(),
        }
    }

    /// Answers the SSH agent's protocol on `listener` ([`ssh_agent::listen`]) for the keys `ssh_agent` in the settings
    /// names, until `stop` is raised. Blocks.
    pub fn serve_keys(&self, listener: &Listener, stop: &Arc<AtomicBool>) {
        ssh_agent::serve(listener, stop, &|from, message| {
            self.sign(stop, from, message)
        });
    }

    /// Answers paired machines on `listener` by what `peers` in the settings gives each, until `stop` is raised. Blocks.
    pub fn serve_machines(
        &self,
        listener: &guacara_link::Listener,
        identity: &Identity,
        stop: &Arc<AtomicBool>,
    ) {
        let machines: Arc<dyn Answers> = Arc::new(Machines {
            shares: self.clone(),
            stop: Arc::clone(stop),
        });
        guacara_link::serve(listener, identity, &machines, stop);
    }

    /// Answers the programs of this user that connect to `listener` ([`guacara_link::door`]) by what `programs` in the
    /// settings gives each, until `stop` is raised. Blocks. A program that is not there is put to the person when it first
    /// asks for something, and their answer is kept, a no as well; how often it may be asked about is limited by where it
    /// runs from.
    pub fn serve_programs(&self, listener: &Listener, identity: &Identity, stop: &Arc<AtomicBool>) {
        let answers = |process: Option<u32>| -> Arc<dyn Answers> {
            Arc::new(Programs {
                shares: self.clone(),
                stop: Arc::clone(stop),
                path: process.and_then(runs_from),
                process,
                by_key: false,
            })
        };
        guacara_link::serve_door(listener, identity, &answers, stop);
    }

    /// Answers over HTTP the programs in the settings that have a key ([`ProgramSettings::by_key`]), until `stop` is raised.
    /// Blocks. Nobody is asked about a key that is not there.
    ///
    /// # Errors
    ///
    /// As [`rest::serve`](crate::rest::serve).
    #[cfg(feature = "rest")]
    pub fn serve_http(
        &self,
        listener: TcpListener,
        stop: &Arc<AtomicBool>,
    ) -> Result<(), crate::Error> {
        let clients = Clients(Programs {
            shares: self.clone(),
            stop: Arc::clone(stop),
            path: None,
            process: None,
            by_key: true,
        });
        let reach = crate::rest::Reach::of(&self.keeper.now().1.serve);
        let keeper = Arc::clone(&self.keeper);
        let runs = Box::new(move |id: &PeerId| crate::rest::may_run(&keeper.now().1, id));
        crate::rest::serve(listener, Arc::new(clients), reach, runs, stop)
    }

    /// Forgets how the person answered about programs that run from `path`, so that they may be asked about at once.
    /// Call it once such a program was taken out of the settings.
    pub fn forget_program(&self, path: Option<&str>) {
        self.introductions.forget(&path.map(str::to_owned));
    }

    /// A handle that opens no vault, and the settings, as they are now.
    fn now(&self) -> (Guacara, Settings) {
        let (guacara, settings) = self.keeper.now();
        (guacara.without_unlocking(), settings)
    }

    /// Answers one message of a program that uses the SSH agent.
    fn sign(&self, stop: &Arc<AtomicBool>, from: &str, message: &[u8]) -> Vec<u8> {
        let (guacara, settings) = self.now();
        let offered = settings.ssh_agent.clone();
        let person = Person {
            keeper: Arc::clone(&self.keeper),
            looks: guacara.clone(),
            caller: caller(&self.keys),
            asks: Asks {
                program: Some(from.to_owned()),
                ..Asks::plain(Wants::Sign)
            },
            instances: settings.instances,
            allowed: Box::new({
                let offered = offered.clone();
                move |now| now.ssh_agent == offered
            }),
            stop: Arc::clone(stop),
        };
        let guacara = guacara.with_asker(person);
        SshAgent::new(&guacara, offered, caller(&self.keys)).answer(from, message)
    }
}

/// Answers paired machines, each request over a handle of its own.
struct Machines {
    shares: Shares,
    stop: Arc<AtomicBool>,
}

impl Machines {
    /// What answers a request of `peer` that asks for `wants`, asking the person through the keeper.
    fn answers(&self, peer: &PeerId, asks: Asks) -> Peers {
        let shares = &self.shares;
        let (guacara, settings) = shares.now();
        let now = {
            let keeper = Arc::clone(&shares.keeper);
            move || keeper.now().1.peers
        };
        let known = settings
            .peers
            .iter()
            .find(|(_, known)| known.id.parse::<PeerId>().is_ok_and(|id| id == *peer))
            .map(|(name, known)| (name.clone(), known.clone()));
        let guacara = match known {
            None => guacara,
            Some((name, known)) => {
                let person = Person {
                    keeper: Arc::clone(&shares.keeper),
                    looks: guacara.clone(),
                    caller: caller(&shares.machines),
                    asks: Asks {
                        machine: Some((name.clone(), *peer)),
                        ..asks
                    },
                    instances: settings.instances,
                    allowed: Box::new(move |now| now.peers.get(&name) == Some(&known)),
                    stop: Arc::clone(&self.stop),
                };
                guacara.with_asker(person)
            }
        };
        Peers::new(Arc::new(guacara), caller(&shares.machines), now)
            .remembering(&shares.of_machines)
    }
}

/// [`ServeSettings::most_through`](crate::ServeSettings::most_through), or the usual.
fn most_through(settings: &Settings) -> usize {
    let most = settings.serve.most_through;
    most.map_or(guacara_link::MOST_THROUGH, |most| {
        usize::try_from(most).unwrap_or(usize::MAX)
    })
}

impl Answers for Machines {
    fn most_through(&self) -> usize {
        most_through(&self.shares.now().1)
    }

    fn admits(&self, peer: &PeerId) -> bool {
        self.answers(peer, Asks::plain(Wants::Read)).admits(peer)
    }

    fn grants(&self, peer: &PeerId, protocol: Protocol) -> bool {
        self.answers(peer, Asks::plain(Wants::Read))
            .grants(peer, protocol)
    }

    fn ssh_agent(&self, peer: &PeerId, request: &[u8]) -> Vec<u8> {
        self.answers(peer, Asks::plain(Wants::Sign))
            .ssh_agent(peer, request)
    }

    fn secrets(&self, peer: &PeerId, asking: Asking) -> Option<Value> {
        self.answers(peer, Asks::of(&asking)).secrets(peer, asking)
    }
}

/// Where the process `id` runs from, as the system says.
fn runs_from(id: u32) -> Option<String> {
    let id = sysinfo::Pid::from_u32(id);
    let mut system = sysinfo::System::new();
    system.refresh_processes_specifics(
        sysinfo::ProcessesToUpdate::Some(&[id]),
        true,
        sysinfo::ProcessRefreshKind::nothing().with_exe(sysinfo::UpdateKind::Always),
    );
    Some(system.process(id)?.exe()?.display().to_string())
}

/// A name for a program that runs from `path`, one `settings` do not have yet.
fn name_for(settings: &Settings, path: Option<&str>) -> String {
    let stem = path
        .and_then(|path| std::path::Path::new(path).file_stem())
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    let plain: String = stem
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '-'
            }
        })
        .take(48)
        .collect();
    let plain = plain.trim_matches('-');
    let plain = if plain.is_empty() { "program" } else { plain };
    let taken = |name: &String| settings.programs.contains_key(name);
    core::iter::once(plain.to_owned())
        .chain((2_u32..).map(|number| format!("{plain}-{number}")))
        .find(|name| !taken(name))
        .unwrap_or_default()
}

/// The program `settings` know by `id`, of those that ask with a key over HTTP or of the others.
fn known(settings: &Settings, id: &PeerId, by_key: bool) -> Option<(String, ProgramSettings)> {
    settings
        .programs
        .iter()
        .filter(|(_, held)| held.by_key == by_key)
        .find(|(_, held)| held.id.parse::<PeerId>().is_ok_and(|held| held == *id))
        .map(|(name, held)| (name.clone(), held.clone()))
}

/// Answers one connection of another program of this user, each request over a handle of its own.
struct Programs {
    shares: Shares,
    stop: Arc<AtomicBool>,
    /// Where the program at the other end runs from, looked up as it connected.
    path: Option<String>,
    process: Option<u32>,
    /// Whether it asks over HTTP.
    by_key: bool,
}

/// When the person may be asked about a program, by where it runs from, when the system says: it makes itself another key whenever
/// it likes, and cannot move.
type Introductions = Rests<Option<String>>;

fn introductions() -> Introductions {
    let mut limits = RestLimits::default();
    limits.free = 0;
    limits.first = Duration::from_secs(60);
    limits.times = 5;
    limits.longest = Duration::from_secs(24 * 60 * 60);
    limits.at_once = 4;
    Rests::new(limits)
}

/// The most refused programs kept of one place they run from. One past that is refused all the same, and asks again once
/// [`Introductions`] lets it.
const MOST_REFUSED: usize = 8;

/// Whether as many programs that ran from `path` as are kept were refused.
fn refused_enough(settings: &Settings, path: Option<&str>) -> bool {
    let refused = settings.programs.values().filter(|held| {
        held.path.as_deref() == path
            && held.access == Access::None
            && held.secrets.is_empty()
            && held.write.is_empty()
            && held.rules.is_empty()
    });
    refused.count() >= MOST_REFUSED
}

impl Programs {
    fn settings(&self) -> Settings {
        self.shares.keeper.now().1
    }

    fn answers(&self, id: &PeerId, asks: Asks) -> Peers {
        let shares = &self.shares;
        let (guacara, settings) = shares.now();
        let now = {
            let (keeper, by_key) = (Arc::clone(&shares.keeper), self.by_key);
            move || {
                let mut programs = keeper.now().1.programs;
                programs.retain(|_, held| held.by_key == by_key);
                programs
            }
        };
        let guacara = match known(&settings, id, self.by_key) {
            None => guacara,
            Some((name, held)) => {
                let person = Person {
                    keeper: Arc::clone(&shares.keeper),
                    looks: guacara.clone(),
                    caller: caller(&shares.programs),
                    asks: Asks {
                        program: Some(name.clone()),
                        program_id: Some(*id),
                        program_path: self.path.clone(),
                        ..asks
                    },
                    instances: settings.instances,
                    allowed: Box::new(move |now| now.programs.get(&name) == Some(&held)),
                    stop: Arc::clone(&self.stop),
                };
                guacara.with_asker(person)
            }
        };
        Peers::programs(Arc::new(guacara), caller(&shares.programs), now)
            .remembering(&shares.of_programs)
    }

    /// Asks the person about a program nobody was asked about yet, and keeps what they say. Whether it is known now.
    fn introduce(&self, id: &PeerId) -> bool {
        let Ok(waits) = self.shares.introductions.ask(self.path.clone()) else {
            return false;
        };
        // It may have been answered on another connection since it was looked for.
        if known(&self.settings(), id, self.by_key).is_some() {
            return true;
        }
        let question = Question {
            program: self
                .path
                .clone()
                .or_else(|| self.process.map(|process| format!("process {process}"))),
            program_id: Some(*id),
            program_path: self.path.clone(),
            ..Question::of(Wants::Allow)
        };
        let stands = || {
            !self.stop.load(Ordering::SeqCst) && known(&self.settings(), id, self.by_key).is_none()
        };
        let given = match self.shares.keeper.ask(question, &stands) {
            Verdict::Allowed(given) => given,
            Verdict::No => Given {
                access: Access::None,
                confirm: true,
            },
            Verdict::TimedOut => {
                waits.answered(false);
                return false;
            }
            Verdict::Yes | Verdict::Withdrawn => return false,
        };
        if given.access == Access::None {
            waits.answered(false);
            if refused_enough(&self.settings(), self.path.as_deref()) {
                return false;
            }
        } else {
            waits.answered(true);
        }
        let program = ProgramSettings {
            id: id.to_string(),
            path: self.path.clone(),
            access: given.access,
            confirm: given.confirm,
            ..ProgramSettings::default()
        };
        let kept = self.shares.keeper.change(&mut |settings| {
            let name = name_for(settings, program.path.as_deref());
            settings.programs.insert(name, program.clone());
            Ok(())
        });
        if let Err(why) = kept {
            tracing::warn!("what a program may use was not kept, so it is refused: {why}");
            return false;
        }
        true
    }
}

impl Answers for Programs {
    fn most_through(&self) -> usize {
        most_through(&self.settings())
    }

    /// Every program of this user may connect: what it may ask is decided for each request, and the first one of a
    /// program nobody knows is put to the person.
    fn admits(&self, _: &PeerId) -> bool {
        true
    }

    fn knows(&self, id: &PeerId) -> bool {
        known(&self.settings(), id, self.by_key).is_some()
    }

    fn grants(&self, id: &PeerId, protocol: Protocol) -> bool {
        if known(&self.settings(), id, self.by_key).is_none() {
            return protocol == Protocol::Secrets;
        }
        self.answers(id, Asks::plain(Wants::Read))
            .grants(id, protocol)
    }

    fn ssh_agent(&self, id: &PeerId, request: &[u8]) -> Vec<u8> {
        self.answers(id, Asks::plain(Wants::Sign))
            .ssh_agent(id, request)
    }

    fn secrets(&self, id: &PeerId, asking: Asking) -> Option<Value> {
        let unknown = known(&self.settings(), id, self.by_key).is_none();
        if unknown && !self.introduce(id) {
            return None;
        }
        let answers = self.answers(id, Asks::of(&asking));
        // One that was refused just now gets no answer, as it gets none from here on.
        answers
            .grants(id, Protocol::Secrets)
            .then(|| answers.secrets(id, asking))?
    }
}

/// Answers the programs that have a key: one that is not in the settings is nobody, and is not asked about.
#[cfg(feature = "rest")]
struct Clients(Programs);

#[cfg(feature = "rest")]
impl Answers for Clients {
    fn admits(&self, id: &PeerId) -> bool {
        self.0.knows(id)
    }

    fn grants(&self, id: &PeerId, protocol: Protocol) -> bool {
        self.0.knows(id) && self.0.grants(id, protocol)
    }

    fn ssh_agent(&self, _: &PeerId, _: &[u8]) -> Vec<u8> {
        Vec::new()
    }

    fn secrets(&self, id: &PeerId, asking: Asking) -> Option<Value> {
        self.0.answers(id, Asks::of(&asking)).secrets(id, asking)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_waits_after_the_first_no_and_few_are_asked_about_at_once() {
        let all = introductions();
        let place = |name: &str| Some(name.to_owned());
        all.ask(place("/a")).unwrap().answered(false);
        let left = all.ask(place("/a")).unwrap_err().0.unwrap();
        assert!(left <= Duration::from_secs(60) && left > Duration::from_secs(30));
        let _asked: Vec<_> = ["/b", "/c", "/d", "/e"]
            .map(|name| all.ask(place(name)).unwrap())
            .into();
        assert!(all.ask(None).is_err());
    }
}
