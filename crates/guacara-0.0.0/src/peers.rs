//! What this machine lets paired machines use, and other programs of this user: the SSH agent and reads of secrets over a
//! proven link.
//!
//! Pairing says who may connect and nothing else. What a peer may use is its [`PeerSettings`], looked up from the key
//! its link proved for every request, never from a name in a message; empty settings give nothing. Nothing is relayed:
//! an instance whose items are another machine's is not served, and neither is an item of kind `session`.
//!
//! A change is made once a person said yes, where they are asked, and what was granted still stands.

use alloc::collections::{BTreeMap, BTreeSet, VecDeque};
use alloc::sync::Arc;
use core::time::Duration;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use batey::acts::Acts;
use batey::rests::{RestLimits, Rests};
use guacara_api::guatiao::{Alloc, Map, ToValue as _, TryAsRef, Value};
use guacara_api::hold::MOST_WATCHED;
use guacara_api::model::PRIVATE_KEY;
use guacara_api::question::{MAX_LISTED, MAX_TEXT, first_few, plain, site};
use guacara_api::{
    Caller, Field, Held, HoldAct, HoldPurpose, Holding, ItemInfo, Known, Listed, Listing,
    LockState, Looked, Looking, News, Outcome, Place, Read, Reading, Removing, VaultInfo, Vaulted,
    Watched, Watching, Writing, Written,
};
use guacara_link::{Asking, PeerId, Protocol, Serving, WATCHED_AT_ONCE};

use crate::ask::{Ask, Asked as Said, Asker};
use crate::confirm::Confirmed;
use crate::may::{
    self, ADD, CHANGE, KEY_READ, LEASE, May, OPTIONS, PLACE, READ, REMOVE, SEE, SESSION_USE, Spot,
};
use crate::settings::{Access, PeerSettings, ProgramSettings, SshAgentSettings};
use crate::ssh_agent::{SERVED, SshAgent, failure};
use crate::view::without_username;
use crate::{Error, Guacara};

/// The most seconds a value may be kept by the peer it was given to. One a person was asked about may not be kept.
pub const KEPT_FOR: u64 = 300;
/// The most items in one page of a listing.
const PAGE: u32 = 100;
/// The most pages of an instance walked to fill one page of what a peer may see.
const WALKED: usize = 32;

/// The most fields one read names, and the longest name of an item or a field: a peer writes them, and they are shown to
/// a person and recorded.
const FIELDS: usize = 32;
const NAME: usize = 1024;
/// The most characters of a field's name in a question.
const MAX_FIELD: usize = 40;
/// The most characters of a site in a question.
const MAX_SITE: usize = 80;
/// The most sites a question names, and so the most new ones a change may bring when a person is asked about it.
pub const MAX_SITES: usize = 10;
/// The most places in listings kept for one peer; the oldest is forgotten first.
const PLACES: usize = 32;

/// The peers as the settings name them now.
type Now = Box<dyn Fn() -> BTreeMap<String, PeerSettings> + Send + Sync>;

/// Who the peers are, as a person reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Who {
    Machines,
    Programs,
}

impl Who {
    const fn called(self) -> &'static str {
        match self {
            Self::Machines => "the paired machine",
            Self::Programs => "the program",
        }
    }

    const fn asks(self) -> &'static str {
        match self {
            Self::Machines => "asked over the network by",
            Self::Programs => "asked on this computer by",
        }
    }
}

/// Answers paired machines, or other programs of this user, from a library's instances. It is what
/// [`guacara_link::serve`] and [`guacara_link::serve_door`] are given.
pub struct Peers {
    who: Who,
    guacara: Arc<Guacara>,
    caller: Caller,
    now: Now,
    memory: Memory,
    most_through: usize,
    /// The acts a grant names; without them nothing is allowed.
    acts: Option<Acts>,
}

/// Where the listings of one peer go on, by the number it was given.
#[derive(Default)]
struct Places {
    last: u64,
    kept: VecDeque<(u64, Goes)>,
}

/// An instance, and that instance's own cursor.
#[derive(Clone)]
struct Goes {
    instance: String,
    after: Option<String>,
}

/// What [`Peers`] remembers from one request to the next: the questions that wait, how the last ones were answered, and where
/// listings go on. A host that makes a [`Peers`] for each request gives them all the same one ([`Peers::remembering`]).
#[derive(Clone)]
pub struct Memory {
    rests: Rests<PeerId>,
    /// A provider's own cursor may be the id of an item the peer may not see, so a peer gets a number instead.
    places: Arc<Mutex<BTreeMap<PeerId, Places>>>,
}

impl Default for Memory {
    fn default() -> Self {
        Self::with(RestLimits::default())
    }
}

impl Memory {
    fn with(limits: RestLimits) -> Self {
        Self {
            rests: Rests::new(limits),
            places: Arc::default(),
        }
    }

    /// For a host whose [`Asker`] keeps the questions that wait, says how many there are and has an end to them: several of
    /// one peer reach it. Without this a peer has one question at a time, and another is refused unasked.
    #[must_use]
    pub fn queueing() -> Self {
        let mut limits = RestLimits::default();
        limits.together = true;
        Self::with(limits)
    }
}

impl core::fmt::Debug for Memory {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Memory").finish_non_exhaustive()
    }
}

impl core::fmt::Debug for Peers {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Peers").finish_non_exhaustive()
    }
}

/// How a request ends that is not answered with what it asked for.
struct Not {
    outcome: Outcome,
    why: String,
    needs_person: bool,
}

fn refused(why: &str) -> Not {
    Not {
        outcome: Outcome::Refused,
        why: why.to_owned(),
        needs_person: false,
    }
}

/// The one refusal for what is not granted, whether or not it is there.
fn not_granted() -> Not {
    refused("nothing of that name is granted to who asks")
}

fn stopped(instance: &str, error: &Error) -> Not {
    tracing::warn!(instance, "a peer's request failed: {error}");
    Not {
        outcome: Outcome::Unavailable,
        why: "it could not be answered".to_owned(),
        needs_person: false,
    }
}

/// [`stopped`], or that the vault does not do this at all.
fn cannot(instance: &str, error: &Error) -> Not {
    match error {
        Error::Fault {
            unsupported: true, ..
        } => Not {
            outcome: Outcome::Unsupported,
            why: "that vault cannot do this".to_owned(),
            needs_person: false,
        },
        error => stopped(instance, error),
    }
}

/// `<instance>/<item>`, as a peer names an item.
fn parts(name: &str) -> Option<(&str, &str)> {
    name.split_once('/')
        .filter(|_| name.len() <= NAME)
        .filter(|(instance, item)| !instance.is_empty() && !item.is_empty())
}

/// An item as a peer sees it: named with its instance, with no action, since none is served, and no value: a read is what
/// a person is asked about.
fn shown(instance: &str, mut item: ItemInfo) -> ItemInfo {
    item.id = format!("{instance}/{}", item.id);
    item.actions.clear();
    item.username = None;
    item
}

const SESSION: &str = "session";

/// Whether an item of this kind is a session, or may be one: its vault does not say.
fn may_be_session(kind: &str) -> bool {
    kind.is_empty() || kind == SESSION
}

const CHANGED: &str = "what is granted changed meanwhile";
const NOT_ANSWERED: &str = "that is not something this machine answers";
/// How often the vaults of a watch over several are looked at in turn.
const TURNS_EVERY: Duration = Duration::from_secs(1);

/// Whether reading `fields` of `item` hands over a private key. A field of kind `key` is one, also when its vault calls it
/// public: it is what a signature is made with.
#[must_use]
pub fn reads_private_key(item: &ItemInfo, fields: &[String]) -> bool {
    let secret = |name: &str| {
        name == PRIVATE_KEY
            || item
                .fields
                .iter()
                .any(|field| field.name == name && field.kind == "key")
    };
    if fields.is_empty() {
        let main = item.fields.iter().find(|field| field.main);
        // A key's item whose main field is not known may hand over the key.
        return main.map_or(item.kind == "key", |field| secret(&field.name));
    }
    fields.iter().any(|name| secret(name))
}

/// The fields a request reads, each once, as a question about it names them: the secret ones `item` holds first, then
/// those it does not say it has, then the public ones. Whoever asks chooses the names and their order, and a question
/// shows only the first few.
#[must_use]
pub fn fields_in_question(item: &ItemInfo, fields: &[String]) -> Vec<String> {
    let mut named: Vec<String> = Vec::new();
    for field in fields {
        if !named.contains(field) {
            named.push(field.clone());
        }
    }
    named.sort_by_key(
        |name| match item.fields.iter().find(|held| held.name == *name) {
            Some(held) if !held.public => 0,
            None => 1,
            Some(_) => 2,
        },
    );
    named
}

/// The sites a change would give a login, each once, as a question about it names them
/// ([`site`]), and how many of them `item` does not have: those are the first. One with
/// nothing to read in it is left out, since no page matches it.
#[must_use]
pub fn sites_in_question(item: Option<&ItemInfo>, sites: &[String]) -> (Vec<String>, usize) {
    let held: Vec<String> = item.map_or_else(Vec::new, |item| {
        item.hosts.iter().map(|host| site(host, MAX_SITE)).collect()
    });
    let mut named: Vec<String> = Vec::new();
    for saved in sites {
        let saved = site(saved, MAX_SITE);
        if !saved.is_empty() && !named.contains(&saved) {
            named.push(saved);
        }
    }
    named.sort_by_key(|site| held.contains(site));
    let new = named.iter().filter(|site| !held.contains(site)).count();
    (named, new)
}

/// Whether `now` is still the item a person was asked about.
fn is_same(now: &ItemInfo, then: &ItemInfo) -> bool {
    now.id == then.id
        && now.kind == then.kind
        && now.title == then.title
        && now.fields == then.fields
        && now.hosts == then.hosts
        && now.places == then.places
        && now.revision == then.revision
}

fn changed_meanwhile() -> Not {
    refused("the item changed meanwhile")
}

/// How a question names an item: by its title, and by its id where the title says less.
fn named(item: &ItemInfo) -> String {
    let id = plain(&item.id, MAX_TEXT);
    match item.title.as_deref().map(|title| plain(title, MAX_TEXT)) {
        Some(title) if title != id && !title.is_empty() => format!("{title:?} (stored as {id:?})"),
        _ => format!("{id:?}"),
    }
}

/// Whether a question that names the first few of `fields` would leave out one that may be secret because of names
/// `item` does not have.
fn hides(item: &ItemInfo, fields: &[String]) -> bool {
    let held = |name: &String| item.fields.iter().find(|held| held.name == *name);
    let public = fields
        .iter()
        .filter(|name| held(name).is_some_and(|field| field.public))
        .count();
    fields.iter().any(|name| held(name).is_none()) && fields.len() - public > MAX_LISTED
}

/// A peer as it is asked about: its name here, its key and what it is granted now.
struct Asked<'a> {
    who: Who,
    name: &'a str,
    id: &'a PeerId,
    settings: &'a PeerSettings,
    may: May<'a>,
    /// The library, asking a person for this peer.
    library: Guacara,
    /// Who the request came through, who asked first at the front and the peer itself at the end.
    through: Vec<String>,
}

impl Asked<'_> {
    /// Who asks, in a question for a person.
    fn called(&self) -> String {
        let peer = format!("{} {:?}", self.who.called(), self.name);
        match self.through.as_slice() {
            [first, _, ..] => format!("{peer}, which passes on what {first} asks"),
            _ => peer,
        }
    }
}

/// Asks a person for one peer, one question at a time unless the host queues them, and none for a while after some were
/// refused: a machine that asks again and again wears nobody out.
struct OneQuestion {
    asker: Arc<dyn Asker>,
    peer: PeerId,
    memory: Memory,
}

impl Asker for OneQuestion {
    fn ask(&self, ask: Ask) -> Said {
        let Ok(question) = self.memory.rests.ask(self.peer) else {
            return Said::Busy;
        };
        let said = self.asker.ask(ask);
        // One that was taken back, or that nobody could be asked, counts for nothing.
        if let Some(yes) = yes(&said) {
            question.answered(yes);
        }
        said
    }
}

/// Whether a person let it, a no when they said nothing in time; `None` when no person decided.
fn yes(said: &Said) -> Option<bool> {
    match said {
        Said::Answered(value) => Some(TryAsRef::<bool>::try_as_ref(value) != Some(&false)),
        Said::Declined | Said::TimedOut => Some(false),
        _ => None,
    }
}

impl Peers {
    /// Answers from `guacara`, asking its providers as `caller`: a person is asked only when it is attended. `now` says
    /// what the peers may use and is called for every request, so a grant taken away counts at once.
    #[must_use]
    pub fn new(
        guacara: Arc<Guacara>,
        caller: Caller,
        now: impl Fn() -> BTreeMap<String, PeerSettings> + Send + Sync + 'static,
    ) -> Self {
        // What the app gave this program is not this program's to give.
        let guacara = Arc::new((*guacara).clone().without_sharing());
        Self {
            who: Who::Machines,
            guacara,
            caller,
            now: Box::new(now),
            memory: Memory::default(),
            most_through: guacara_link::MOST_THROUGH,
            acts: may::acts().ok(),
        }
    }

    /// The same for programs of this user on this computer, by [`ProgramSettings`]. One that may do
    /// everything signs with the keys too.
    #[must_use]
    pub fn programs(
        guacara: Arc<Guacara>,
        caller: Caller,
        now: impl Fn() -> BTreeMap<String, ProgramSettings> + Send + Sync + 'static,
    ) -> Self {
        let as_peers = move || {
            now()
                .into_iter()
                .map(|(name, program)| (name, program.as_peer()))
                .collect()
        };
        Self {
            who: Who::Programs,
            ..Self::new(guacara, caller, as_peers)
        }
    }

    /// Goes on from what `memory` holds, which other [`Peers`] of the same host share.
    #[must_use]
    pub fn remembering(mut self, memory: &Memory) -> Self {
        self.memory = memory.clone();
        self
    }

    /// How many machines and programs a request that is passed on may have come through before the one that asks:
    /// [`guacara_link::MOST_THROUGH`] unless this says otherwise.
    #[must_use]
    pub const fn through_at_most(mut self, most: usize) -> Self {
        self.most_through = most;
        self
    }

    fn places(&self) -> MutexGuard<'_, BTreeMap<PeerId, Places>> {
        self.memory
            .places
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Where a listing of `peer` goes on, as the text it is given for it.
    fn keep(&self, peer: &PeerId, goes: Goes) -> String {
        let mut places = self.places();
        let places = places.entry(*peer).or_default();
        places.last += 1;
        if places.kept.len() == PLACES {
            places.kept.pop_front();
        }
        places.kept.push_back((places.last, goes));
        places.last.to_string()
    }

    fn kept(&self, peer: &PeerId, cursor: &str) -> Option<Goes> {
        let number: u64 = cursor.parse().ok()?;
        let places = self.places();
        let mut kept = places.get(peer)?.kept.iter();
        kept.find_map(|(at, goes)| (*at == number).then(|| goes.clone()))
    }

    /// The one peer configured with this key. A key under two names is refused: which grants hold would be a guess.
    fn peer(&self, id: &PeerId) -> Option<(String, PeerSettings)> {
        let mut found = (self.now)()
            .into_iter()
            .filter(|(_, peer)| peer.id.parse::<PeerId>().is_ok_and(|named| named == *id));
        let peer = found.next()?;
        if found.next().is_some() {
            tracing::warn!(peer = %id, "refused: two peers are configured with this id");
            return None;
        }
        Some(peer)
    }

    /// Whether what a request was decided on still holds once it is answered: a person may have been asked meanwhile, for
    /// a yes or to unlock.
    fn stands(&self, id: &PeerId, name: &str, settings: &PeerSettings) -> bool {
        self.peer(id)
            .is_some_and(|(now, held)| now == name && held == *settings)
    }

    /// The library as `peer`'s requests use it.
    fn library(&self, peer: &PeerId) -> Guacara {
        let library = Guacara::clone(&self.guacara);
        match library.asker.clone() {
            Some(asker) => library.with_asker(OneQuestion {
                asker,
                peer: *peer,
                memory: self.memory.clone(),
            }),
            None => library,
        }
    }

    fn caller(&self, peer: &str) -> Caller {
        let mut caller = self.caller.clone();
        caller.on_behalf = Some(format!("{} {peer}", self.who.called()));
        caller
    }

    /// [`Self::caller`] of one request, with who it came through.
    fn caller_of(&self, asked: &Asked<'_>) -> Caller {
        let mut caller = self.caller(asked.name);
        caller.through.clone_from(&asked.through);
        caller
    }

    /// [`Self::caller`] for what gives no value: nobody is asked for it, a vault's password included.
    fn asking_nobody(&self, asked: &Asked<'_>) -> Caller {
        let mut caller = self.caller_of(asked);
        caller.attended = false;
        caller
    }

    /// The item a request names, once the peer may do `act` with it. Where that depends on the place it sits in, one that is kept from
    /// the peer answers as one that is not there.
    fn item<'n>(
        asked: &Asked<'_>,
        name: &'n str,
        caller: &Caller,
        act: &str,
    ) -> Result<(&'n str, ItemInfo), Not> {
        let missing = || Not {
            outcome: Outcome::Missing,
            why: "no such item".to_owned(),
            needs_person: false,
        };
        let (instance, item) = parts(name).ok_or_else(not_granted)?;
        if !asked.may.lets(instance, item, act) && !asked.may.by_place(instance, item, None, act) {
            return Err(not_granted());
        }
        if asked.library.is_held_back(instance, caller) {
            return Err(refused("what it holds is another machine's"));
        }
        let looked = asked
            .library
            .find(instance, item, caller)
            .map_err(|error| stopped(instance, &error))?;
        let Some(found) = looked.item.filter(|_| looked.outcome.is_done()) else {
            return Err(match looked.outcome {
                // The same words whether nothing is there or an item has that title: it may be one that is kept from the peer.
                Outcome::Done | Outcome::Missing => missing(),
                outcome => Not {
                    outcome,
                    why: looked.why.unwrap_or_default(),
                    needs_person: looked.needs_person,
                },
            });
        };
        if !asked.may.lets(instance, &found, act) {
            return Err(match asked.may.lets(instance, &found, SEE) {
                true => not_granted(),
                false => missing(),
            });
        }
        if may_be_session(&found.kind) && !asked.may.lets(instance, &found, SESSION_USE) {
            return Err(refused(
                "a session, or an item whose vault does not say its kind, is given only where a rule allows session.use",
            ));
        }
        Ok((instance, found))
    }

    fn look(&self, asked: &Asked<'_>, looking: &Looking) -> Looked {
        match Self::item(asked, &looking.item, &self.asking_nobody(asked), SEE) {
            Ok((instance, item)) => Looked::of(shown(instance, item)),
            Err(not) => {
                let mut looked = Looked::not(not.outcome, not.why);
                looked.needs_person = not.needs_person;
                looked
            }
        }
    }

    fn read(&self, asked: &Asked<'_>, reading: Reading) -> Read {
        match self.read_granted(asked, reading) {
            Ok(read) => read,
            Err(not) => {
                let mut read = Read::not(not.outcome, not.why);
                read.needs_person = not.needs_person;
                read
            }
        }
    }

    fn read_granted(&self, asked: &Asked<'_>, mut reading: Reading) -> Result<Read, Not> {
        if reading.fields.len() > FIELDS || reading.fields.iter().any(|field| field.len() > NAME) {
            return Err(refused("too many fields, or a name too long"));
        }
        let named = core::mem::take(&mut reading.item);
        let caller = self.caller_of(asked);
        let (instance, item) = Self::item(asked, &named, &caller, READ)?;
        let leases = asked.may.lets(instance, &item, LEASE);
        if reading.lease.is_some() && !leases {
            return Err(refused(
                "a lease is taken only where a rule allows item.lease",
            ));
        }
        let keys = asked.may.lets(instance, &item, KEY_READ);
        let no_key = || refused("a private key is not given to who asks");
        if !keys && reads_private_key(&item, &reading.fields) {
            return Err(no_key());
        }
        if asked.settings.confirm {
            let what = match fields_in_question(&item, &reading.fields).as_slice() {
                [] => "the main field".to_owned(),
                fields => {
                    if hides(&item, fields) {
                        return Err(refused("too many fields the item does not say it has"));
                    }
                    let (few, more) = first_few(fields, MAX_LISTED, MAX_FIELD);
                    let rest = if more == 0 {
                        String::new()
                    } else {
                        format!(" and {more} more")
                    };
                    format!("{few:?}{rest}")
                }
            };
            let title = plain(item.title.as_deref().unwrap_or(&item.id), MAX_TEXT);
            let answer = asked.library.confirm(
                &caller,
                format!(
                    "Give {what} of {title:?} in {instance:?} to {}?",
                    asked.called()
                ),
                instance,
                &item.id,
                format!("{} {}", asked.who.asks(), asked.id),
            );
            if answer != Confirmed::Yes {
                return Err(refused(answer.why()));
            }
        }
        let found = item;
        reading.item.clone_from(&found.id);
        let reading_again = caller.clone();
        reading.caller = caller;
        let mut read = asked
            .library
            .read(instance, reading)
            .map_err(|error| stopped(instance, &error))?;
        // The value may be another item's than the one decided on: one that took its id while a person was asked.
        if read.outcome.is_done() {
            let (_, now) = Self::item(asked, &named, &reading_again, READ)?;
            if now.id != found.id || now.kind != found.kind || now.title != found.title {
                return Err(changed_meanwhile());
            }
        }
        // A provider may find a field by another spelling than the item lists.
        let is_key = |field: &Field| {
            field.kind.as_deref() == Some("key")
                || field.name.eq_ignore_ascii_case(PRIVATE_KEY)
                || reads_private_key(&found, core::slice::from_ref(&field.name))
        };
        if !keys && read.fields.iter().any(is_key) {
            return Err(no_key());
        }
        read.lease = read.lease.filter(|_| leases);
        if read.outcome.is_done() {
            let most = if asked.settings.confirm { 0 } else { KEPT_FOR };
            read.expires_in = Some(read.expires_in.map_or(most, |ends| ends.min(most)));
            read.ask_again_in = read.ask_again_in.map(|again| again.min(most));
        }
        Ok(read)
    }

    /// The vault a new item goes to when the request names none: the one the peer may add to, when there is one.
    fn only_vault(asked: &Asked<'_>, caller: &Caller, places: &[Place]) -> Result<String, Not> {
        let mut open = vaults(&asked.library).filter(|name| {
            asked.may.add(name, "", places) && !asked.library.is_relay(name, caller)
        });
        match (open.next(), open.next()) {
            (Some(one), None) => Ok(one),
            (None, _) => Err(not_granted()),
            _ => Err(refused(
                "name the vault it goes to: the item is <vault>/<item>, or <vault>/ to have it named there",
            )),
        }
    }

    /// Asks the person about a change, where they are asked, and then looks again whether it is still granted and
    /// `found` still the item it was: nothing is changed after a grant was taken away, and nothing they did not see.
    fn agreed(
        &self,
        asked: &Asked<'_>,
        caller: &Caller,
        (instance, item, found): (&str, &str, Option<&ItemInfo>),
        question: String,
    ) -> Result<(), Not> {
        if asked.settings.confirm {
            let why = format!("{} {}", asked.who.asks(), asked.id);
            let answer = asked.library.confirm(caller, question, instance, item, why);
            if answer != Confirmed::Yes {
                return Err(refused(answer.why()));
            }
            if let Some(found) = found {
                let looked = asked
                    .library
                    .find(instance, item, caller)
                    .map_err(|error| stopped(instance, &error))?;
                if !looked.item.is_some_and(|now| is_same(&now, found)) {
                    return Err(changed_meanwhile());
                }
            }
        }
        if self.stands(asked.id, asked.name, asked.settings) {
            Ok(())
        } else {
            Err(refused(CHANGED))
        }
    }

    fn write(&self, asked: &Asked<'_>, mut writing: Writing) -> Result<Written, Not> {
        let hosts = writing.hosts.as_deref().unwrap_or_default();
        if hosts.len() > FIELDS || hosts.iter().any(|host| host.len() > NAME) {
            return Err(refused("too many sites, or one too long"));
        }
        let set: Vec<String> = writing.fields.iter().map(|f| f.name.clone()).collect();
        let mut changed = set.iter().chain(&writing.drop);
        if set.len() + writing.drop.len() > FIELDS || changed.any(|field| field.len() > NAME) {
            return Err(refused("too many fields, or a name too long"));
        }
        let caller = self.caller_of(asked);
        writing.places = writing.places.map(Place::tidy);
        let places = writing.places.clone().unwrap_or_default();
        let name = match writing.item.take() {
            Some(name) => name,
            None => format!("{}/", Self::only_vault(asked, &caller, &places)?),
        };
        let (instance, item) = name
            .split_once('/')
            .filter(|(instance, _)| name.len() <= NAME && !instance.is_empty())
            .ok_or_else(not_granted)?;
        // `<vault>/` of another machine's leaves the naming to that vault, as an empty item does here.
        let unnamed = match item.split_once('/') {
            Some((_, "")) => asked.library.is_relay(instance, &caller),
            _ => item.is_empty(),
        };
        let found = if unnamed {
            None
        } else {
            match Self::item(asked, &name, &caller, CHANGE) {
                Ok((_, found)) => Some(found),
                Err(not) if not.outcome == Outcome::Missing => None,
                Err(not) => return Err(not),
            }
        };
        if found.is_none() {
            if !asked.may.add(instance, item, &places) {
                return Err(not_granted());
            }
            if asked.library.is_held_back(instance, &caller) {
                return Err(refused("what it holds is another machine's"));
            }
        }
        let id = found.as_ref().map_or(item, |found| found.id.as_str());
        Self::beyond(asked, instance, (id, found.as_ref()), &writing)?;
        let what = match &found {
            Some(found) => format!("change {}", named(found)),
            None => {
                let title = writing.title.as_deref().unwrap_or(id);
                format!("add {:?}", plain(title, MAX_TEXT))
            }
        };
        let does = Self::changes(asked, found.as_ref(), &writing, &set)?;
        let question = format!("Let {} {what} in {instance:?} ({does})?", asked.called());
        self.agreed(asked, &caller, (instance, id, found.as_ref()), question)?;
        // What was agreed to is a new item, or this one as it is: one that came or changed meanwhile stays as it is.
        writing.create_only |= found.is_none() && !unnamed;
        if let Some(held) = found.as_ref().and_then(|found| found.revision.as_ref())
            && writing.expect.get_or_insert_with(|| held.clone()) != held
        {
            return Ok(conflict(held));
        }
        writing.item = Some(id.to_owned()).filter(|id| !id.is_empty());
        writing.caller = caller;
        let written = asked
            .library
            .write(instance, writing)
            .map_err(|error| stopped(instance, &error))?;
        Ok(theirs(instance, written))
    }

    /// Refuses what no level includes unless rules allow it: a session, the vault's own options, and saying where the item is kept. A
    /// new item is judged by where it goes, and a change by where the item is and by each place it comes to.
    fn beyond(
        asked: &Asked<'_>,
        instance: &str,
        (id, found): (&str, Option<&ItemInfo>),
        writing: &Writing,
    ) -> Result<(), Not> {
        let places = writing.places.as_deref().unwrap_or_default();
        let holds = |act: &str| match found {
            Some(found) => asked.may.lets(instance, found, act),
            None => asked.may.everywhere(instance, id, places, act),
        };
        if writing.kind.as_deref().is_some_and(may_be_session) && !holds(SESSION_USE) {
            return Err(refused(
                "a session, or an item with an empty kind, is taken only where a rule allows session.use",
            ));
        }
        if writing.options.is_some() && !holds(OPTIONS) {
            return Err(refused(
                "a vault's own options are taken only where a rule allows item.options",
            ));
        }
        if writing.places.is_none() {
            return Ok(());
        }
        let placed = match found {
            Some(found) => {
                let new: Vec<Place> = places
                    .iter()
                    .filter(|place| !found.places.contains(place))
                    .cloned()
                    .collect();
                let joins =
                    |act: &str| new.is_empty() || asked.may.everywhere(instance, id, &new, act);
                holds(PLACE) && joins(PLACE) && joins(CHANGE)
            }
            // Whoever a rule lets add items to a place says it by naming it.
            None => {
                let given = |place| asked.may.by_place(instance, id, Some(place), ADD);
                holds(PLACE) || (!places.is_empty() && places.iter().all(given))
            }
        };
        match placed {
            true => Ok(()),
            false => Err(refused(
                "where an item is kept is taken only where a rule allows item.place",
            )),
        }
    }

    /// What a change does, for the question about it: every field it sets and removes, the kind, the title and the
    /// sites it gives. Refused when it brings more new sites than a question names.
    fn changes(
        asked: &Asked<'_>,
        found: Option<&ItemInfo>,
        writing: &Writing,
        set: &[String],
    ) -> Result<String, Not> {
        let list = |all: &[String], most: usize, length: usize| match first_few(all, most, length) {
            (few, 0) => format!("{few:?}"),
            (few, more) => format!("{few:?} and {more} more"),
        };
        let unknown = ItemInfo::default();
        let fields = |names: &[String]| {
            let names = fields_in_question(found.unwrap_or(&unknown), names);
            list(&names, FIELDS, MAX_FIELD)
        };
        let mut does = Vec::new();
        if !set.is_empty() {
            does.push(format!("sets {}", fields(set)));
        }
        if !writing.drop.is_empty() {
            does.push(format!("removes {}", fields(&writing.drop)));
        }
        if let Some(kind) = &writing.kind
            && found.is_none_or(|found| found.kind != *kind)
        {
            does.push(format!("makes it a {:?}", plain(kind, MAX_FIELD)));
        }
        if let Some(title) = &writing.title
            && found.is_some_and(|found| found.title.as_ref() != Some(title))
        {
            does.push(format!("calls it {:?}", plain(title, MAX_TEXT)));
        }
        if let Some(hosts) = &writing.hosts {
            let (sites, new) = sites_in_question(found, hosts);
            if asked.settings.confirm && new > MAX_SITES {
                return Err(refused("too many new sites for a person to be asked about"));
            }
            does.push(match sites.as_slice() {
                [] => "is for no site from now on".to_owned(),
                sites => format!("is for the sites {}", list(sites, MAX_SITES, MAX_TEXT)),
            });
        }
        if let Some(places) = &writing.places {
            let places: Vec<String> = places.iter().map(ToString::to_string).collect();
            does.push(match places.as_slice() {
                [] => "moves it to the top".to_owned(),
                places => format!("keeps it in {}", list(places, MAX_LISTED, MAX_TEXT)),
            });
        }
        if let Some(options) = &writing.options {
            let named = TryAsRef::<Map>::try_as_ref(options).map(|options| {
                options
                    .iter()
                    .map(|entry| entry.key().to_string())
                    .collect::<Vec<_>>()
            });
            let named = named.unwrap_or_default();
            does.push(format!(
                "sets the vault's own options {}",
                list(&named, MAX_LISTED, MAX_FIELD)
            ));
        }
        if does.is_empty() {
            does.push("changes nothing it says".to_owned());
        }
        Ok(does.join(", "))
    }

    fn remove(&self, asked: &Asked<'_>, mut removing: Removing) -> Result<Written, Not> {
        let caller = self.caller_of(asked);
        let name = core::mem::take(&mut removing.item);
        let (instance, item) = Self::item(asked, &name, &caller, REMOVE)?;
        let question = format!(
            "Let {} remove {} from {instance:?}?",
            asked.called(),
            named(&item)
        );
        self.agreed(asked, &caller, (instance, &item.id, Some(&item)), question)?;
        if let Some(held) = &item.revision
            && removing.expect.get_or_insert_with(|| held.clone()) != held
        {
            return Ok(conflict(held));
        }
        removing.item = item.id;
        removing.caller = caller;
        let removed = asked
            .library
            .remove(instance, removing)
            .map_err(|error| stopped(instance, &error))?;
        Ok(theirs(instance, removed))
    }

    /// A page of what the peer may see.
    /// Does what a peer asks with the holds on an item it may use: whoever may read it holds it to use, whoever may change it
    /// holds it to renew, and whoever may remove it ends another's hold. A hold is shown with the name this machine knows the
    /// peer by.
    fn hold(&self, asked: &Asked<'_>, mut holding: Holding) -> Result<Held, Not> {
        let caller = self.caller_of(asked);
        let named = core::mem::take(&mut holding.item);
        let act = match (&holding.act, &holding.purpose) {
            (HoldAct::Free, _) => REMOVE,
            (HoldAct::Take, HoldPurpose::Renew) => CHANGE,
            _ => READ,
        };
        let (instance, item) = Self::item(asked, &named, &caller, act)?;
        holding.holder = Some(match holding.holder.take() {
            Some(holder) => format!("{} on {}", plain(&holder, MAX_TEXT), asked.name),
            None => asked.name.to_owned(),
        });
        holding.item = item.id;
        holding.caller = caller;
        // The one who asks does the waiting: a request kept here would hold one of the few its link carries at once.
        asked
            .library
            .hold(instance, &holding, Duration::ZERO)
            .map_err(|error| cannot(instance, &error))
    }

    /// Waits for a change of items the peer may see, at most [`WATCHED_AT_ONCE`].
    fn watch(&self, asked: &Asked<'_>, watching: Watching) -> Result<Watched, Not> {
        if watching.items.len() > MOST_WATCHED {
            return Err(refused("too many items to watch at once"));
        }
        let caller = self.asking_nobody(asked);
        let mut vaults: BTreeMap<&str, Vec<Known>> = BTreeMap::new();
        let mut gone = Vec::new();
        for known in &watching.items {
            match Self::item(asked, &known.item, &caller, SEE) {
                Ok((instance, found)) => {
                    let known = Known::new(found.id, known.revision.clone());
                    vaults.entry(instance).or_default().push(known);
                }
                // One that is gone is news, and so is one that went to where the peer does not see it.
                Err(not) if not.outcome == Outcome::Missing => {
                    gone.push(News::gone(&known.item));
                }
                Err(not) => return Err(not),
            }
        }
        let wait = match gone.is_empty() {
            true => Duration::from_millis(watching.wait_ms.unwrap_or(0)).min(WATCHED_AT_ONCE),
            false => Duration::ZERO,
        };
        let until = Instant::now() + wait;
        let alone = vaults.len() == 1;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            let mut news = gone.clone();
            for (instance, items) in &vaults {
                let mut watching = Watching::default();
                watching.items.clone_from(items);
                watching.caller = caller.clone();
                watching.wait_ms = alone.then(|| u64::try_from(left.as_millis()).unwrap_or(0));
                let watched = asked
                    .library
                    .watch(instance, watching)
                    .map_err(|error| cannot(instance, &error))?;
                if !watched.outcome.is_done() {
                    return Ok(watched);
                }
                news.extend(watched.news.into_iter().map(|mut news| {
                    news.item = format!("{instance}/{}", news.item);
                    news
                }));
            }
            if alone || !news.is_empty() || left.is_zero() {
                return Ok(Watched::of(news));
            }
            std::thread::sleep(left.min(TURNS_EVERY));
        }
    }

    /// The vaults the peer may know of, named as its items name them, each with what it may do there. A vault that is another
    /// machine's is left out, unless it is passed on. One that cannot be asked is listed as unavailable.
    fn vaults(&self, asked: &Asked<'_>) -> Vaulted {
        let caller = self.asking_nobody(asked);
        let told = vaults(&asked.library)
            .filter(|name| asked.may.know(name, ""))
            .filter(|name| !asked.library.is_held_back(name, &caller))
            .flat_map(|name| {
                let mut told = match asked.library.vaults(&name, &caller) {
                    Ok(told) => told.vaults,
                    Err(_) => Vec::new(),
                };
                if told.is_empty() {
                    told.push(VaultInfo::new("", LockState::Unavailable));
                }
                told.retain(|vault| asked.may.know(&name, &vault.name));
                for vault in &mut told {
                    asked.may.limit(&name, vault);
                    vault.name = match vault.name.as_str() {
                        "" => name.clone(),
                        within => format!("{name}/{within}"),
                    };
                }
                told
            });
        Vaulted::of(told.collect())
    }

    fn list(&self, asked: &Asked<'_>, mut listing: Listing) -> Listed {
        let own: Vec<String> = if asked.settings.access >= Access::Read {
            vaults(&asked.library).collect()
        } else {
            Vec::new()
        };
        let instances: BTreeSet<&str> = asked
            .may
            .named()
            .map(|entry| entry.split_once('/').map_or(entry, |(name, _)| name))
            .chain(own.iter().map(String::as_str))
            .filter(|name| !name.is_empty() && asked.may.know(name, ""))
            .collect();
        let (mut at, mut after) = match listing.after.take() {
            None => (0, None),
            Some(cursor) => match self.kept(asked.id, &cursor) {
                Some(goes) => {
                    let before = instances.iter().take_while(|name| ***name < *goes.instance);
                    let at = before.count();
                    let same = instances.contains(goes.instance.as_str());
                    (at, goes.after.filter(|_| same))
                }
                None => return Listed::not(Outcome::Refused, "that is no place in this listing"),
            },
        };
        let next = |at: usize, after: Option<String>| {
            let instance = (*instances.iter().nth(at)?).to_owned();
            Some(self.keep(asked.id, Goes { instance, after }))
        };
        listing.limit = Some(listing.limit.unwrap_or(PAGE).clamp(1, PAGE));
        listing.caller = self.asking_nobody(asked);
        let mut shut: Option<Not> = None;
        for _ in 0..WALKED {
            let Some(instance) = instances.iter().nth(at).copied() else {
                return match shut {
                    Some(not) => {
                        let mut listed = Listed::not(not.outcome, not.why);
                        listed.needs_person = not.needs_person;
                        listed
                    }
                    None => Listed::of(Vec::new(), None),
                };
            };
            listing.after = after.take();
            let page = if asked.library.is_held_back(instance, &listing.caller) {
                Err(refused("what it holds is another machine's"))
            } else {
                match asked.library.list(instance, listing.clone()) {
                    Ok(listed) if listed.outcome.is_done() => Ok(listed),
                    Ok(listed) => Err(Not {
                        outcome: listed.outcome,
                        why: format!("{instance}: {}", listed.why.unwrap_or_default()),
                        needs_person: listed.needs_person,
                    }),
                    Err(error) => Err(stopped(instance, &error)),
                }
            };
            let mut items = Vec::new();
            match page {
                Ok(listed) => {
                    items.extend(
                        listed
                            .items
                            .into_iter()
                            .filter(|item| {
                                asked.may.lets(instance, item, SEE)
                                    && (!may_be_session(&item.kind)
                                        || asked.may.lets(instance, item, SESSION_USE))
                            })
                            .filter_map(|item| without_username(&listing, item))
                            .map(|item| shown(instance, item)),
                    );
                    after = listed.next;
                }
                Err(not) => shut = Some(not),
            }
            if after.is_none() {
                at += 1;
            }
            if !items.is_empty() {
                return Listed::of(items, next(at, after));
            }
        }
        Listed::of(Vec::new(), next(at, after))
    }
}

/// The instances a peer can name: `<instance>/<item>` is split at the first `/`, so one with a `/` in its own name would be
/// taken for another.
fn vaults(library: &Guacara) -> impl Iterator<Item = String> + use<> {
    let names = library.names().into_iter();
    names.filter(|name| !name.contains('/'))
}

/// The item is at `held`, and the peer named another revision.
fn conflict(held: &str) -> Written {
    let why = "the item is not at that revision";
    Written::not(Outcome::Conflict, why, Some(held.to_owned()))
}

/// An answer to a change as a peer sees it: the item named with its instance.
fn theirs(instance: &str, mut written: Written) -> Written {
    written.item = written.item.map(|item| format!("{instance}/{item}"));
    written
}

fn done(changed: Result<Written, Not>) -> Written {
    changed.unwrap_or_else(|not| {
        let mut written = Written::not(not.outcome, not.why, None);
        written.needs_person = not.needs_person;
        written
    })
}

fn record(asked: &Asked<'_>, request: &str, item: &str, outcome: &Outcome, why: Option<&str>) {
    tracing::info!(
        target: SERVED,
        peer = asked.name,
        request,
        item = item.get(..NAME.min(item.len())).unwrap_or("a long name"),
        first = asked.through.first().filter(|_| asked.through.len() > 1),
        ?outcome,
        why = why.unwrap_or_default(),
        "a peer's request"
    );
}

impl Serving for Peers {
    fn most_through(&self) -> usize {
        self.most_through
    }

    fn admits(&self, peer: &PeerId) -> bool {
        self.peer(peer).is_some()
    }

    fn grants(&self, peer: &PeerId, protocol: Protocol) -> bool {
        self.peer(peer).is_some_and(|(_, peer)| {
            let may = May::new(self.acts.as_ref(), &peer);
            match protocol {
                Protocol::SshAgent => may.signatures(),
                Protocol::Secrets => may.secrets(),
                _ => false,
            }
        })
    }

    fn ssh_agent(&self, peer: &PeerId, request: &[u8]) -> Vec<u8> {
        let Some((name, settings)) = self.peer(peer) else {
            return failure();
        };
        let may = May::new(self.acts.as_ref(), &settings);
        let offered = SshAgentSettings {
            keys: may.keys(vaults(&self.guacara)),
            ..SshAgentSettings::default()
        };
        let answer = SshAgent::new(&self.library(peer), offered, self.caller(&name))
            .without_relaying()
            .only(|entry, key| may.sign(entry, &key.instance, Spot::new(&key.item, &key.places)))
            .confirming_every_use(settings.confirm)
            .answer(&format!("{} {name:?}, {peer}", self.who.called()), request);
        if self.stands(peer, &name, &settings) {
            answer
        } else {
            tracing::info!(target: SERVED, peer = name, outcome = "refused", "its grant changed meanwhile");
            failure()
        }
    }

    fn secrets(&self, peer: &PeerId, asking: Asking) -> Option<Value> {
        let (name, settings) = self.peer(peer)?;
        let mut through = asking.came_through().ok()?;
        through.push(*peer);
        let asked = Asked {
            who: self.who,
            name: &name,
            id: peer,
            settings: &settings,
            may: May::new(self.acts.as_ref(), &settings),
            library: self.library(peer),
            through: through.iter().map(ToString::to_string).collect(),
        };
        let answer = match asking {
            asking if !asking.is_one() => {
                record(&asked, "unknown", "", &Outcome::Refused, None);
                Looked::not(Outcome::Refused, NOT_ANSWERED).to_value_in(Alloc::wiping())
            }
            Asking {
                list: Some(listing),
                ..
            } => {
                let mut listed = self.list(&asked, listing);
                if !self.stands(peer, &name, &settings) {
                    listed = Listed::not(Outcome::Refused, CHANGED);
                }
                record(&asked, "list", "", &listed.outcome, listed.why.as_deref());
                listed.to_value_in(Alloc::wiping())
            }
            Asking {
                look: Some(looking),
                ..
            } => {
                let mut looked = self.look(&asked, &looking);
                if !self.stands(peer, &name, &settings) {
                    looked = Looked::not(Outcome::Refused, CHANGED);
                }
                let why = looked.why.as_deref();
                record(&asked, "look", &looking.item, &looked.outcome, why);
                looked.to_value_in(Alloc::wiping())
            }
            Asking {
                write: Some(writing),
                ..
            } => {
                let item = writing.item.clone().unwrap_or_default();
                let written = done(self.write(&asked, writing));
                let why = written.why.as_deref();
                record(&asked, "write", &item, &written.outcome, why);
                written.to_value_in(Alloc::wiping())
            }
            Asking {
                remove: Some(removing),
                ..
            } => {
                let item = removing.item.clone();
                let removed = done(self.remove(&asked, removing));
                let why = removed.why.as_deref();
                record(&asked, "remove", &item, &removed.outcome, why);
                removed.to_value_in(Alloc::wiping())
            }
            Asking {
                read: Some(reading),
                ..
            } => {
                let item = reading.item.clone();
                let mut read = self.read(&asked, reading);
                if !self.stands(peer, &name, &settings) {
                    read = Read::not(Outcome::Refused, CHANGED);
                }
                record(&asked, "read", &item, &read.outcome, read.why.as_deref());
                read.to_value_in(Alloc::wiping())
            }
            Asking {
                vaults: Some(_), ..
            } => {
                let mut told = self.vaults(&asked);
                if !self.stands(peer, &name, &settings) {
                    told = Vaulted::not(Outcome::Refused, CHANGED);
                }
                record(&asked, "vaults", "", &told.outcome, told.why.as_deref());
                told.to_value_in(Alloc::wiping())
            }
            Asking {
                hold: Some(holding),
                ..
            } => {
                let item = holding.item.clone();
                let mut held = self.hold(&asked, holding).unwrap_or_else(|not| {
                    let mut held = Held::not(not.outcome, not.why);
                    held.needs_person = not.needs_person;
                    held
                });
                if !self.stands(peer, &name, &settings) {
                    held = Held::not(Outcome::Refused, CHANGED);
                }
                record(&asked, "hold", &item, &held.outcome, held.why.as_deref());
                held.to_value_in(Alloc::wiping())
            }
            Asking {
                watch: Some(watching),
                ..
            } => {
                let mut watched = self.watch(&asked, watching).unwrap_or_else(|not| {
                    let mut watched = Watched::not(not.outcome, not.why);
                    watched.needs_person = not.needs_person;
                    watched
                });
                if !self.stands(peer, &name, &settings) {
                    watched = Watched::not(Outcome::Refused, CHANGED);
                }
                let why = watched.why.as_deref();
                record(&asked, "watch", "", &watched.outcome, why);
                watched.to_value_in(Alloc::wiping())
            }
            _ => Looked::not(Outcome::Refused, NOT_ANSWERED).to_value_in(Alloc::wiping()),
        };
        answer.ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_a_person_decided_counts() {
        let answered = |value: bool| Said::Answered(Value::from(value));
        assert_eq!(yes(&answered(true)), Some(true));
        assert_eq!(yes(&answered(false)), Some(false));
        assert_eq!(yes(&Said::Declined), Some(false));
        assert_eq!(yes(&Said::TimedOut), Some(false));
        assert_eq!(yes(&Said::Cancelled), None);
        assert_eq!(yes(&Said::Busy), None);
    }
}
