//! What crosses the kinds: plain data, the same in every language, so a provider can be written in any of them.
//!
//! A value is always a [`Secret`]: it prints as nothing and its schema is marked sensitive. Every model grows by
//! fields that default. No answer defaults the word that says how it ended: an answer without an `outcome` (a
//! lock without a `state`) is refused when it is read, so a half-built answer is never taken for a success.

use alloc::string::String;
use alloc::vec::Vec;

use guatiao::{Buffer, FromValue, Schema, Secret, ToValue, Value};

/// How a call ended, when it did not fail.
///
/// A word this build does not know reads as [`Outcome::Unknown`], which is not done: a host older than its provider
/// treats a new outcome as a call that did not work, never as one that did.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[map(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Outcome {
    /// It was done: the fields were read, the item was kept, the action took effect.
    Done,
    /// No such item.
    Missing,
    /// The provider holds it and will answer once it is unlocked.
    Locked,
    /// The provider is not on this system and unlocking would not change that: no store is there, a program it
    /// needs is missing.
    Unavailable,
    /// The provider cannot be reached just now (a server that does not answer, nobody logged in): worth another
    /// try later.
    Unreachable,
    /// It was asked and somebody else must act first (an approval, a check out by another): ask again later.
    Waiting,
    /// The provider's own rules say no to this caller, or a secret it was given is not the right one.
    Refused,
    /// The item changed since the revision the caller named, or it is there and the caller said it must not be.
    Conflict,
    /// The action needs more from the caller first: its answer holds a form and a token to go on with.
    NeedsInput,
    /// Several items answer the name given: the ids are in `matches`.
    Ambiguous,
    /// The vault at the other end of a link cannot do this at all.
    Unsupported,
    /// The vault keeps the item under a key it does not hold, so unlocking it does not help: whoever holds the key, as
    /// [`ItemInfo::sealed_for`] names them, can read it.
    Sealed,
    /// A word an older build does not know; the word is kept. It is not done.
    #[map(other)]
    Unknown(String),
}

impl Outcome {
    /// Whether the call did what was asked. Every other outcome, a word this build does not know included, is not.
    #[must_use]
    pub fn is_done(&self) -> bool {
        matches!(self, Self::Done)
    }
}

/// Who asks, for what, and for how long: what a provider's own rules and a record of use are given. All of it is
/// the host's claim: a provider that trusts it trusts its host.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq, Default)]
#[map(default)]
#[non_exhaustive]
pub struct Caller {
    /// Who asks: a program, a service, a person's session. Empty when the host does not say.
    pub who: String,
    /// The person or the job the program acts for, apart from the program in `who`.
    pub on_behalf: Option<String>,
    /// What it is for, in the host's words.
    pub purpose: Option<String>,
    /// How many seconds the caller means to use what it gets.
    pub seconds: Option<u64>,
    /// The latest moment the answer is any use, in milliseconds from now; a provider that cannot answer by then
    /// says so instead of working on.
    pub deadline_ms: Option<u64>,
    /// Whether a person is there to be asked. A provider never waits for one inside a call; it uses this to say
    /// whether its own window may be shown (see `unlock`).
    pub attended: bool,
    /// Of a request that came over a link: the ids of the machines and programs it came through, who asked first at the front.
    /// Only the last was proven to this host; the others are what it told. A provider that asks another machine passes them on.
    pub through: Vec<String>,
}

impl Caller {
    /// A caller called `who`, with nobody at the screen.
    #[must_use]
    pub fn new(who: impl Into<String>) -> Self {
        Self {
            who: who.into(),
            ..Self::default()
        }
    }
}

/// What a provider is and can do, from [`SecretProvider::describe`](crate::SecretProvider::describe). A flag that
/// is false means the slot answers unsupported, and one that is true means it does not.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Default)]
#[map(default)]
#[non_exhaustive]
pub struct ProviderInfo {
    /// Its name for people.
    pub title: String,
    /// One line on what it is.
    pub description: Option<String>,
    /// Whether `list` answers.
    pub can_list: bool,
    /// Whether `look` answers.
    pub can_look: bool,
    /// Whether `write` and `remove` work.
    pub can_write: bool,
    /// Whether it can be locked, so a host shows its state and an unlock.
    pub can_lock: bool,
    /// Whether `act` answers: its items offer actions, or the provider itself does.
    pub can_act: bool,
    /// The schema of [`Writing::options`], for a provider that takes options when it makes an item.
    pub write_options: Option<Value>,
    /// Whether its items sit in places (folders, collections) and `places` answers.
    pub can_place: bool,
    /// Whether a write may say where an item sits ([`Writing::places`]).
    pub can_write_places: bool,
    /// Whether `sign` answers: its key items sign where they are kept. Such an item says its public key in a public
    /// field called [`PUBLIC_KEY`].
    pub can_sign: bool,
    /// Whether what it answers is another machine's, asked for in the name of this one. A host that serves other
    /// machines never passes such a provider's items on.
    pub relays: bool,
    /// Whether `vaults` answers.
    pub can_tell_vaults: bool,
    /// Whether `hold` answers.
    pub can_hold: bool,
    /// Whether `watch` answers.
    pub can_watch: bool,
}

impl ProviderInfo {
    /// A provider called `title` that only reads.
    #[must_use]
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            ..Self::default()
        }
    }
}

/// Whether a provider can be read now.
///
/// A word this build does not know reads as [`LockState::Unknown`], which does not answer now: a host older than
/// its provider never takes a new state for an open one.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[map(rename_all = "snake_case")]
#[non_exhaustive]
pub enum LockState {
    /// It answers.
    Unlocked,
    /// It holds secrets and will answer once it is unlocked.
    Locked,
    /// It cannot answer on this host, and unlocking would not change that: no store is there, a program it needs
    /// is missing, nobody is logged in to it.
    Unavailable,
    /// A word an older build does not know; the word is kept. It does not answer now.
    #[map(other)]
    Unknown(String),
}

impl LockState {
    /// Whether it answers now. Every other state, a word this build does not know included, does not.
    #[must_use]
    pub fn is_unlocked(&self) -> bool {
        matches!(self, Self::Unlocked)
    }
}

/// What `state` is asked.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq, Default)]
#[map(default)]
#[non_exhaustive]
pub struct Stating {
    /// Who asks.
    pub caller: Caller,
}

impl Stating {
    /// A question of `caller`.
    #[must_use]
    pub fn new(caller: Caller) -> Self {
        Self { caller }
    }
}

/// What `lock` is asked.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq, Default)]
#[map(default)]
#[non_exhaustive]
pub struct Locking {
    /// Who asks.
    pub caller: Caller,
}

impl Locking {
    /// A request of `caller`.
    #[must_use]
    pub fn new(caller: Caller) -> Self {
        Self { caller }
    }
}

/// A provider's lock state.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Lock {
    /// Whether it answers.
    pub state: LockState,
    /// Why it does not, in words that hold no value.
    pub why: Option<String>,
    /// Whether `unlock` takes a secret (a password) from the host. A locked provider that takes none is opened
    /// outside the host (a daemon's own window), which the host can only wait for.
    #[map(default)]
    pub takes_secret: bool,
    /// How many seconds from now it locks itself again, when it does.
    pub locks_in: Option<u64>,
    /// What can be done to the provider itself now (set it up, change its passphrase), by `act` with no item.
    #[map(default)]
    pub actions: Vec<ActionInfo>,
}

impl Lock {
    fn of(state: LockState) -> Self {
        Self {
            state,
            why: None,
            takes_secret: false,
            locks_in: None,
            actions: Vec::new(),
        }
    }

    /// It answers.
    #[must_use]
    pub fn unlocked() -> Self {
        Self::of(LockState::Unlocked)
    }

    /// It is locked, for `why`; `takes_secret` says whether the host can give it what unlocks it.
    #[must_use]
    pub fn locked(why: impl Into<String>, takes_secret: bool) -> Self {
        Self {
            why: Some(why.into()),
            takes_secret,
            ..Self::of(LockState::Locked)
        }
    }

    /// It cannot answer on this host, for `why`.
    #[must_use]
    pub fn unavailable(why: impl Into<String>) -> Self {
        Self {
            why: Some(why.into()),
            ..Self::of(LockState::Unavailable)
        }
    }

    /// This, offering `actions` on the provider itself.
    #[must_use]
    pub fn with_actions(mut self, actions: Vec<ActionInfo>) -> Self {
        self.actions = actions;
        self
    }
}

/// What `unlock` is given.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Default)]
#[map(default)]
#[non_exhaustive]
pub struct Unlocking {
    /// What unlocks it (a password); absent for a provider that takes none.
    pub secret: Option<Secret<String>>,
    /// What a form an earlier answer gave asked for (a second factor, a choice of account).
    #[schema(sensitive)]
    pub input: Option<Value>,
    /// The token of an answer that needed input, to go on from there.
    pub token: Option<Secret<String>>,
    /// Who asks.
    pub caller: Caller,
}

/// What `unlock` answered. A secret that does not unlock it is [`Outcome::Refused`], not a fault.
#[derive(ToValue, FromValue, Schema, Debug, Clone)]
#[non_exhaustive]
pub struct Unlocked {
    /// How the call ended: done once it is open, refused for a secret that is not the right one, needs input when
    /// it asks for more.
    pub outcome: Outcome,
    /// Why it was not done, in words that hold no value.
    pub why: Option<String>,
    /// How it stands after, when it answers.
    pub lock: Option<Lock>,
    /// When it needs input: the schema of what to give.
    pub form: Option<Value>,
    /// When it needs input: what to pass back with it.
    pub token: Option<Secret<String>>,
    /// Whether only a person can do this: nothing the host could give would do. A locked provider that takes a
    /// secret (`Lock::takes_secret`) does not set it, because the host can supply the secret.
    #[map(default)]
    pub needs_person: bool,
}

impl Unlocked {
    /// It is open, and stands as `lock` says.
    #[must_use]
    pub fn done(lock: Lock) -> Self {
        Self {
            outcome: Outcome::Done,
            why: None,
            lock: Some(lock),
            form: None,
            token: None,
            needs_person: false,
        }
    }

    /// Not done, for `why`.
    #[must_use]
    pub fn not(outcome: Outcome, why: impl Into<String>) -> Self {
        Self {
            outcome,
            why: Some(why.into()),
            lock: None,
            form: None,
            token: None,
            needs_person: false,
        }
    }
}

/// One field of an item, with its value.
#[derive(ToValue, FromValue, Schema, Debug, Clone)]
#[non_exhaustive]
pub struct Field {
    /// Its name within the item (`password`, `username`, `totp`, a custom name).
    pub name: String,
    /// Its value, as text; bytes travel encoded, and `encoding` says how.
    pub value: Secret<String>,
    /// What it holds, as an open word (see [`FieldInfo::kind`]); absent leaves it to the provider.
    pub kind: Option<String>,
    /// Whether the value is not a secret (a user name, an address): a host may show it. A field is secret unless it
    /// says so.
    #[map(default)]
    pub public: bool,
    /// How the value is spelled when it is not text: `base64` for bytes; absent is text.
    pub encoding: Option<String>,
    /// How many seconds from now this value stops being good (a code's end); apart from the whole read's.
    pub expires_in: Option<u64>,
}

impl Field {
    /// The secret field `name` holding `value`.
    #[must_use]
    pub fn new(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            value: Secret::new(value.into()),
            kind: None,
            public: false,
            encoding: None,
            expires_in: None,
        }
    }
}

/// What a field is, without its value.
///
/// The words of `kind`: `text`, `password`, `url`, `totp` (the current code, read with `expires_in` as its
/// seconds left), `totp_seed` (the seed that makes codes, read only when asked for by name), `key` (a private key),
/// `file`; a provider may use others.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq, Default)]
#[map(default)]
#[non_exhaustive]
pub struct FieldInfo {
    /// Its name within the item.
    pub name: String,
    /// What it holds, as an open word.
    pub kind: String,
    /// Whether its value is not a secret. A user name or an address is public; a host may show those. A field that
    /// does not say is secret.
    pub public: bool,
    /// Whether a read that names no field reads this one: the one field a reference without a field means. Never a
    /// seed or a private key.
    pub main: bool,
    /// How its value is spelled when it is not text: `base64` for bytes; absent is text.
    pub encoding: Option<String>,
}

impl FieldInfo {
    /// A secret field called `name` of `kind`.
    #[must_use]
    pub fn new(name: impl Into<String>, kind: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            kind: kind.into(),
            ..Self::default()
        }
    }
}

/// Something that can be done to an item, or to the provider, now, as data a host builds a button and a form from.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Default)]
#[map(default)]
#[non_exhaustive]
pub struct ActionInfo {
    /// Its name, what `act` takes: `check_out`, `check_in`, `request`, or a word of the provider's.
    pub name: String,
    /// Its name for people.
    pub title: Option<String>,
    /// The schema of what it takes (a reason, a ticket, how long); absent when it takes nothing.
    pub form: Option<Value>,
    /// Whether somebody else must act before it takes effect, so its answer is waiting.
    pub needs_approval: bool,
}

/// Where something sits inside a provider: a folder, an organisation and its collection, a path, as names from the
/// top. No segments is the top itself.
///
/// Segments are compared whole and exactly, case as stored. A segment may hold any character, `/` included, so the
/// segments are never joined into one text and split again; [`Place::parse`] and `Display` are for people only.
#[derive(
    ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Default,
)]
#[map(default)]
#[non_exhaustive]
pub struct Place {
    /// The names from the top, as the provider shows them; never an empty one.
    pub segments: Vec<String>,
}

impl Place {
    /// The place named by `segments` from the top; an empty segment is left out.
    #[must_use]
    pub fn new<S: Into<String>>(segments: impl IntoIterator<Item = S>) -> Self {
        Self {
            segments: segments
                .into_iter()
                .map(Into::into)
                .filter(|segment| !segment.is_empty())
                .collect(),
        }
    }

    /// The top: no segments.
    #[must_use]
    pub fn top() -> Self {
        Self::default()
    }

    /// The place a person wrote, segments split on `/`. `\/` is a slash inside a segment and `\\` a backslash; any
    /// other backslash stays as it is. Empty segments are left out, so `""` and `"/"` are the top.
    #[must_use]
    pub fn parse(text: &str) -> Self {
        let mut segments = Vec::new();
        let mut segment = String::new();
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\\' if matches!(chars.peek(), Some('/' | '\\')) => {
                    segment.extend(chars.next());
                }
                '/' => segments.push(core::mem::take(&mut segment)),
                c => segment.push(c),
            }
        }
        segments.push(segment);
        Self::new(segments)
    }

    /// Whether this is the top.
    #[must_use]
    pub fn is_top(&self) -> bool {
        self.segments.is_empty()
    }

    /// The place that holds this one; the top for a place one segment deep, and none for the top.
    #[must_use]
    pub fn parent(&self) -> Option<Self> {
        let (_, rest) = self.segments.split_last()?;
        Some(Self {
            segments: rest.to_vec(),
        })
    }

    /// The last segment: the place's own name. None for the top.
    #[must_use]
    pub fn name(&self) -> Option<&str> {
        self.segments.last().map(String::as_str)
    }

    /// Whether `inner` is this place or sits anywhere beneath it, segment by whole segment.
    #[must_use]
    pub fn holds(&self, inner: &Place) -> bool {
        inner.segments.starts_with(&self.segments)
    }

    /// Whether something at `inner` is in this place: exactly here, or anywhere beneath when `deep`.
    #[must_use]
    pub fn admits(&self, inner: &Place, deep: bool) -> bool {
        if deep {
            self.holds(inner)
        } else {
            *self == *inner
        }
    }

    /// `places` with no empty segment, no repeat and no top among several: what a provider keeps for an item. A
    /// list that held only the top is empty, which is the top.
    #[must_use]
    pub fn tidy(places: Vec<Place>) -> Vec<Place> {
        let mut kept: Vec<Place> = Vec::new();
        for place in places {
            let place = Place::new(place.segments);
            if !place.is_top() && !kept.contains(&place) {
                kept.push(place);
            }
        }
        kept
    }
}

impl core::fmt::Display for Place {
    /// The segments joined by `/`, a `/` or `\` inside a segment written with a backslash before it, so
    /// [`Place::parse`] reads it back.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        for (at, segment) in self.segments.iter().enumerate() {
            if at > 0 {
                f.write_str("/")?;
            }
            for c in segment.chars() {
                if matches!(c, '/' | '\\') {
                    f.write_str("\\")?;
                }
                core::fmt::Write::write_char(f, c)?;
            }
        }
        Ok(())
    }
}

/// One place a provider knows, from [`SecretProvider::places`](crate::SecretProvider::places): enough to draw a
/// tree, an empty folder included, without listing every item.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq, Default)]
#[map(default)]
#[non_exhaustive]
pub struct PlaceInfo {
    /// Where it is.
    pub place: Place,
    /// Its name for people, when it is not the last segment.
    pub title: Option<String>,
    /// What it is, as an open word: `folder`, `organisation`, `collection`, or the provider's own.
    pub kind: Option<String>,
    /// Whether an item may be written into it.
    pub writable: bool,
    /// How many items sit directly in it, when that is cheap to say.
    pub items: Option<u64>,
}

impl PlaceInfo {
    /// The place `place`, with nothing more said of it.
    #[must_use]
    pub fn new(place: Place) -> Self {
        Self {
            place,
            ..Self::default()
        }
    }
}

/// What an item is and how it stands, without any value.
///
/// The words of `kind`: `login`, `token`, `key`, `note`, `file`, and `session`: a logon that is good on the computer that made
/// it alone, such as that of the process that uses it, and is never passed on to another machine unless a person allowed it.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Default)]
#[map(default)]
#[non_exhaustive]
pub struct ItemInfo {
    /// What the provider calls it: what a reference and every request name. Strictly an id, never a title. Stable
    /// for as long as the item is.
    pub id: String,
    /// Its name for people.
    pub title: Option<String>,
    /// What it is, as an open word.
    pub kind: String,
    /// Its fields.
    pub fields: Vec<FieldInfo>,
    /// The hosts or addresses it is for, as the provider holds them.
    pub hosts: Vec<String>,
    /// The provider's revision of it, when it keeps one: what a write's `expect` names. Never a digest of its
    /// value.
    pub revision: Option<String>,
    /// How it stands, in the provider's own word (`checked_out`, `requested`, `expired`); absent when it only is.
    pub status: Option<String>,
    /// How many seconds from now that standing ends (a check out that runs out).
    pub status_ends_in: Option<u64>,
    /// What can be done to it now.
    pub actions: Vec<ActionInfo>,
    /// Whether another program made it: an entry of a store this provider shares.
    pub foreign: bool,
    /// Where it sits: none is the top, the first is its main place, and several mean it sits in each (as an item
    /// shared with several collections does).
    pub places: Vec<Place>,
    /// The user name it signs in as, for telling items apart: the value of a public field of it, and absent when the
    /// provider holds the user name as a secret or not at all.
    pub username: Option<String>,
    /// When what it holds stops being good, as RFC 3339 in UTC: the value of its public field [`EXPIRES_AT`]; absent when it has
    /// none.
    pub expires_at: Option<String>,
    /// Who can open it, by name, when this vault cannot: it keeps the item under a key it does not hold, and a read of it is
    /// [`Outcome::Sealed`]. Empty when the vault reads it.
    pub sealed_for: Vec<String>,
}

impl ItemInfo {
    /// An item called `id` of `kind`.
    #[must_use]
    pub fn new(id: impl Into<String>, kind: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            kind: kind.into(),
            ..Self::default()
        }
    }

    /// Whether this is the item `asked` names, letter for letter. A provider may find an item by its title or by another
    /// spelling of its id: what was granted, confirmed or refused for `asked` then says nothing of the item it found.
    #[must_use]
    pub fn has_id(&self, asked: &str) -> bool {
        self.id == asked
    }

    /// This, with the name `title` for people.
    #[must_use]
    pub fn with_title(mut self, title: Option<String>) -> Self {
        self.title = title;
        self
    }

    /// This, signing in as `username`, which a public field of it holds.
    #[must_use]
    pub fn with_username(mut self, username: Option<String>) -> Self {
        self.username = username;
        self
    }

    /// This, good until `expires_at`, which a public field of it holds.
    #[must_use]
    pub fn with_expires_at(mut self, expires_at: Option<String>) -> Self {
        self.expires_at = expires_at;
        self
    }

    /// This, which only those named can open.
    #[must_use]
    pub fn sealed_for(mut self, names: Vec<String>) -> Self {
        self.sealed_for = names;
        self
    }

    /// This, with its fields and the hosts it is for.
    #[must_use]
    pub fn with_fields(mut self, fields: Vec<FieldInfo>, hosts: Vec<String>) -> Self {
        self.fields = fields;
        self.hosts = hosts;
        self
    }

    /// This, at `revision`.
    #[must_use]
    pub fn with_revision(mut self, revision: impl Into<String>) -> Self {
        self.revision = Some(revision.into());
        self
    }

    /// This, standing as `status`, for `ends_in` more seconds, with `actions` open on it.
    #[must_use]
    pub fn with_status(
        mut self,
        status: Option<String>,
        ends_in: Option<u64>,
        actions: Vec<ActionInfo>,
    ) -> Self {
        self.status = status;
        self.status_ends_in = ends_in;
        self.actions = actions;
        self
    }

    /// This, sitting in `places`.
    #[must_use]
    pub fn with_places(mut self, places: Vec<Place>) -> Self {
        self.places = places;
        self
    }

    /// Whether it sits in `under`: in it exactly, or anywhere beneath when `deep`. An item with no place sits at
    /// the top.
    #[must_use]
    pub fn is_in(&self, under: &Place, deep: bool) -> bool {
        if self.places.is_empty() {
            return under.admits(&Place::top(), deep);
        }
        self.places.iter().any(|place| under.admits(place, deep))
    }
}

/// What `list` is asked.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq, Default)]
#[map(default)]
#[non_exhaustive]
pub struct Listing {
    /// Text an item's id, title, host or public user name should hold, loosely matched; absent for every item.
    pub query: Option<String>,
    /// A host name: only items one of whose `hosts` equals it, compared as host names without regard to case. Never
    /// a substring match; apart from `query`.
    pub host: Option<String>,
    /// Where the page before ended, from [`Listed::next`].
    pub after: Option<String>,
    /// The most items wanted; absent leaves it to the provider. A provider may answer everything on one page.
    pub limit: Option<u32>,
    /// Who asks.
    pub caller: Caller,
    /// Only the items in this place, matched by whole segments; absent for items wherever they sit.
    pub under: Option<Place>,
    /// With `under`: the items anywhere beneath it too, not only those directly in it.
    pub deep: bool,
}

impl Listing {
    /// Whether `item` is one this asks for: its id, title, user name or a host holds `query` and a host of it is `host`,
    /// both without regard to case, and it sits in `under`; what is absent asks for nothing.
    #[must_use]
    pub fn admits(&self, item: &ItemInfo) -> bool {
        self.query.as_deref().is_none_or(|query| {
            let query = query.to_lowercase();
            [Some(&item.id), item.title.as_ref(), item.username.as_ref()]
                .into_iter()
                .flatten()
                .chain(&item.hosts)
                .any(|text| text.to_lowercase().contains(&query))
        }) && self.host.as_deref().is_none_or(|host| {
            item.hosts
                .iter()
                .any(|name| name.eq_ignore_ascii_case(host))
        }) && self
            .under
            .as_ref()
            .is_none_or(|under| item.is_in(under, self.deep))
    }
}

/// A page of items.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Listed {
    /// How the call ended: done, locked, unavailable, unreachable or refused.
    pub outcome: Outcome,
    /// Why it was not done, in words that hold no value.
    pub why: Option<String>,
    /// The items.
    #[map(default)]
    pub items: Vec<ItemInfo>,
    /// What to pass as `after` for the next page; absent at the end.
    pub next: Option<String>,
    /// Whether only a person can do this: nothing the host could give would do. A locked provider that takes a
    /// secret (`Lock::takes_secret`) does not set it, because the host can supply the secret.
    #[map(default)]
    pub needs_person: bool,
}

impl Listed {
    /// These items, with `next` when more follow.
    #[must_use]
    pub fn of(items: Vec<ItemInfo>, next: Option<String>) -> Self {
        Self {
            outcome: Outcome::Done,
            why: None,
            items,
            next,
            needs_person: false,
        }
    }

    /// The page `request` asks for of `items`, which come in the order of their ids and start after `request.after`: those
    /// it admits, as many as it takes, at most 1000 and 100 when it names no limit. The first error met ends it.
    ///
    /// # Errors
    ///
    /// The error an item came as.
    pub fn page<E>(
        request: &Listing,
        items: impl IntoIterator<Item = Result<ItemInfo, E>>,
    ) -> Result<Self, E> {
        let limit = request.limit.unwrap_or(100).clamp(1, 1000) as usize;
        let mut page: Vec<ItemInfo> = Vec::new();
        for item in items {
            let item = item?;
            if !request.admits(&item) {
                continue;
            }
            if page.len() == limit {
                let next = page.last().map(|last| last.id.clone());
                return Ok(Self::of(page, next));
            }
            page.push(item);
        }
        Ok(Self::of(page, None))
    }

    /// Not done, for `why`.
    #[must_use]
    pub fn not(outcome: Outcome, why: impl Into<String>) -> Self {
        Self {
            outcome,
            why: Some(why.into()),
            items: Vec::new(),
            next: None,
            needs_person: false,
        }
    }
}

/// What `look` is asked.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq, Default)]
#[map(default)]
#[non_exhaustive]
pub struct Looking {
    /// The item, by its id.
    pub item: String,
    /// Who asks.
    pub caller: Caller,
}

/// What `look` answered: one item as it stands, without any value.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Looked {
    /// How the call ended: done, missing, ambiguous, locked, unavailable, unreachable or refused.
    pub outcome: Outcome,
    /// Why it was not done, in words that hold no value.
    pub why: Option<String>,
    /// The item, when done.
    pub item: Option<ItemInfo>,
    /// When ambiguous: the ids of the items that answer the name.
    #[map(default)]
    pub matches: Vec<String>,
    /// Whether only a person can do this: nothing the host could give would do. A locked provider that takes a
    /// secret (`Lock::takes_secret`) does not set it, because the host can supply the secret.
    #[map(default)]
    pub needs_person: bool,
}

impl Looked {
    /// This item.
    #[must_use]
    pub fn of(item: ItemInfo) -> Self {
        Self {
            outcome: Outcome::Done,
            why: None,
            item: Some(item),
            matches: Vec::new(),
            needs_person: false,
        }
    }

    /// Not done, for `why`.
    #[must_use]
    pub fn not(outcome: Outcome, why: impl Into<String>) -> Self {
        Self {
            outcome,
            why: Some(why.into()),
            item: None,
            matches: Vec::new(),
            needs_person: false,
        }
    }
}

/// What `places` is asked.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq, Default)]
#[map(default)]
#[non_exhaustive]
pub struct Placing {
    /// The place whose places are wanted; absent is the top.
    pub under: Option<Place>,
    /// Every place beneath it, not only those directly in it.
    pub deep: bool,
    /// Who asks.
    pub caller: Caller,
}

impl Placing {
    /// The places directly at the top, asked by `caller`.
    #[must_use]
    pub fn new(caller: Caller) -> Self {
        Self {
            caller,
            ..Self::default()
        }
    }

    /// Whether `place` is one this asks for: beneath `under` (never `under` itself), directly or, when `deep`, at
    /// any depth.
    #[must_use]
    pub fn admits(&self, place: &Place) -> bool {
        let under = self.under.clone().unwrap_or_default();
        if place.segments.len() <= under.segments.len() || !under.holds(place) {
            return false;
        }
        self.deep || place.segments.len() == under.segments.len() + 1
    }
}

/// The places a provider knows, as `places` answered.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Placed {
    /// How the call ended: done, locked, unavailable, unreachable or refused.
    pub outcome: Outcome,
    /// Why it was not done, in words that hold no value.
    pub why: Option<String>,
    /// The places, each once, parents before what they hold.
    #[map(default)]
    pub places: Vec<PlaceInfo>,
    /// Whether only a person can do this: nothing the host could give would do. A locked provider that takes a
    /// secret (`Lock::takes_secret`) does not set it, because the host can supply the secret.
    #[map(default)]
    pub needs_person: bool,
}

impl Placed {
    /// These places.
    #[must_use]
    pub fn of(places: Vec<PlaceInfo>) -> Self {
        Self {
            outcome: Outcome::Done,
            why: None,
            places,
            needs_person: false,
        }
    }

    /// Not done, for `why`.
    #[must_use]
    pub fn not(outcome: Outcome, why: impl Into<String>) -> Self {
        Self {
            outcome,
            why: Some(why.into()),
            places: Vec::new(),
            needs_person: false,
        }
    }

    /// The places that hold `items` (each item's places) or are `known` as they are (an empty folder), with every
    /// parent, as `request` asks: each a `folder`, `writable` as given, with the count of items directly in it.
    /// Sorted by segments, so a parent comes before what it holds.
    #[must_use]
    pub fn gathered<'a>(
        request: &Placing,
        items: impl IntoIterator<Item = &'a [Place]>,
        known: impl IntoIterator<Item = Place>,
        writable: bool,
    ) -> Self {
        let mut counts: alloc::collections::BTreeMap<Place, u64> =
            alloc::collections::BTreeMap::new();
        let mut note = |place: Place, count: u64| {
            let mut at = Some(place);
            let mut first = true;
            while let Some(place) = at {
                if place.is_top() {
                    break;
                }
                at = place.parent();
                let entry = counts.entry(place).or_insert(0);
                if first {
                    *entry += count;
                    first = false;
                }
            }
        };
        for places in items {
            for place in Place::tidy(places.to_vec()) {
                note(place, 1);
            }
        }
        for place in known {
            note(Place::new(place.segments), 0);
        }
        Self::of(
            counts
                .into_iter()
                .filter(|(place, _)| request.admits(place))
                .map(|(place, count)| PlaceInfo {
                    kind: Some("folder".into()),
                    writable,
                    items: Some(count),
                    ..PlaceInfo::new(place)
                })
                .collect(),
        )
    }
}

/// What `vaults` is asked.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq, Default)]
#[map(default)]
#[non_exhaustive]
pub struct Vaulting {
    /// Who asks.
    pub caller: Caller,
}

impl Vaulting {
    /// The vaults, asked by `caller`.
    #[must_use]
    pub fn new(caller: Caller) -> Self {
        Self { caller }
    }
}

/// One vault a provider reaches, from [`SecretProvider::vaults`](crate::SecretProvider::vaults): what a host shows a person,
/// and what tells it that two ways lead to the same vault.
///
/// `id` and `revision` are what the provider says, which another machine may have told it. They join rows for showing; a
/// secret is read and written only over the way a person chose.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct VaultInfo {
    /// How the provider's item ids begin for what it holds, before a `/`; empty for a provider that is one vault.
    #[map(default)]
    pub name: String,
    /// Its name for people, when it has another.
    pub title: Option<String>,
    /// Whether it can be read now.
    pub state: LockState,
    /// What the caller may do there, as open words: [`READ`](Self::READ), [`USE`](Self::USE), [`ADD`](Self::ADD),
    /// [`CHANGE`](Self::CHANGE), [`REMOVE`](Self::REMOVE). A word that is not known allows nothing. It is told for a form to
    /// draw by; each request is decided where the vault is.
    #[map(default)]
    pub may: Vec<String>,
    /// What stays the same for this vault wherever it is kept and whoever reaches it, opaque. Absent when the provider
    /// cannot be sure: two rows are better than one that stands for two vaults.
    pub id: Option<String>,
    /// Which content it holds, opaque, and another one after every change: the same `id` with another revision is a copy
    /// that differs. A vault every way to it reads at one server answers one fixed word.
    pub revision: Option<String>,
    /// When it last changed, in seconds since 1970 UTC, when that is known.
    pub changed_at: Option<u64>,
}

impl VaultInfo {
    /// Read the values of what it holds.
    pub const READ: &'static str = "read";
    /// Use a secret without seeing it: sign with a key, or be asked for one field at a time.
    pub const USE: &'static str = "use";
    /// Add items.
    pub const ADD: &'static str = "add";
    /// Change the items there.
    pub const CHANGE: &'static str = "change";
    /// Remove items.
    pub const REMOVE: &'static str = "remove";

    /// The vault items name with `name`, standing as `state` says, where nothing is allowed.
    #[must_use]
    pub fn new(name: impl Into<String>, state: LockState) -> Self {
        Self {
            name: name.into(),
            title: None,
            state,
            may: Vec::new(),
            id: None,
            revision: None,
            changed_at: None,
        }
    }

    /// This, where the caller may do `acts`.
    #[must_use]
    pub fn allowing<'a>(mut self, acts: impl IntoIterator<Item = &'a str>) -> Self {
        self.may = acts.into_iter().map(Into::into).collect();
        self
    }

    /// Whether the caller may do `act`, as far as is told.
    #[must_use]
    pub fn allows(&self, act: &str) -> bool {
        self.may.iter().any(|held| held == act)
    }

    /// Whether this and `other` are ways to one vault with one content. Two that do not both say an `id` and a `revision`
    /// are not.
    #[must_use]
    pub fn is_same(&self, other: &Self) -> bool {
        self.id.is_some()
            && self.revision.is_some()
            && (&self.id, &self.revision) == (&other.id, &other.revision)
    }
}

/// The vaults a provider reaches, as `vaults` answered.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Vaulted {
    /// How the call ended: done, unavailable, unreachable or refused. A vault that is locked is listed as such.
    pub outcome: Outcome,
    /// Why it was not done, in words that hold no value.
    pub why: Option<String>,
    /// The vaults the caller may know of, each name once.
    #[map(default)]
    pub vaults: Vec<VaultInfo>,
}

impl Vaulted {
    /// These vaults.
    #[must_use]
    pub fn of(vaults: Vec<VaultInfo>) -> Self {
        Self {
            outcome: Outcome::Done,
            why: None,
            vaults,
        }
    }

    /// Not done, for `why`.
    #[must_use]
    pub fn not(outcome: Outcome, why: impl Into<String>) -> Self {
        Self {
            outcome,
            why: Some(why.into()),
            vaults: Vec::new(),
        }
    }
}

/// What `read` is asked.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq, Default)]
#[map(default)]
#[non_exhaustive]
pub struct Reading {
    /// The item, by its id.
    pub item: String,
    /// The fields wanted; none asks for the item's main field.
    pub fields: Vec<String>,
    /// The lease an earlier check out answered, to read under it.
    pub lease: Option<Secret<String>>,
    /// A revision the caller already holds: when the item is still at it, the answer is `unchanged` and holds no
    /// fields.
    pub unless_revision: Option<String>,
    /// Who asks.
    pub caller: Caller,
}

/// What a read answered.
///
/// A read of several fields is done with the fields there are, in the order asked; [`Outcome::Missing`] is for an
/// item that is not there. An empty value is a field that is there; an absent one is a field that is not.
#[derive(ToValue, FromValue, Schema, Debug, Clone)]
#[non_exhaustive]
pub struct Read {
    /// How the call ended. Fields are present only when it is done.
    pub outcome: Outcome,
    /// Why it was not done, in words that hold no value.
    pub why: Option<String>,
    /// The fields, in the order asked.
    #[map(default)]
    pub fields: Vec<Field>,
    /// The provider's revision of the item, when it keeps one.
    pub revision: Option<String>,
    /// The lease the read was made under, when it was.
    pub lease: Option<Secret<String>>,
    /// Done, with no fields: the item is still at the revision the caller named in `unless_revision`.
    #[map(default)]
    pub unchanged: bool,
    /// How many seconds from now the values stop being good (a token's end, a check out's): a host keeps them no
    /// longer.
    pub expires_in: Option<u64>,
    /// How many seconds from now it is worth asking again, as a hint: the values may have changed by then.
    pub ask_again_in: Option<u64>,
    /// Whether only a person can do this: nothing the host could give would do. A locked provider that takes a
    /// secret (`Lock::takes_secret`) does not set it, because the host can supply the secret.
    #[map(default)]
    pub needs_person: bool,
}

impl Read {
    /// These fields, read.
    #[must_use]
    pub fn of(fields: Vec<Field>) -> Self {
        Self {
            outcome: Outcome::Done,
            why: None,
            fields,
            revision: None,
            lease: None,
            unchanged: false,
            expires_in: None,
            ask_again_in: None,
            needs_person: false,
        }
    }

    /// Not done, for `why`.
    #[must_use]
    pub fn not(outcome: Outcome, why: impl Into<String>) -> Self {
        Self {
            outcome,
            why: Some(why.into()),
            fields: Vec::new(),
            revision: None,
            lease: None,
            unchanged: false,
            expires_in: None,
            ask_again_in: None,
            needs_person: false,
        }
    }

    /// The item is still at the revision the caller holds.
    #[must_use]
    pub fn unchanged(revision: impl Into<String>) -> Self {
        let mut read = Self::of(Vec::new());
        read.unchanged = true;
        read.revision = Some(revision.into());
        read
    }

    /// This, at `revision`, made under `lease`, good for `expires_in` more seconds.
    #[must_use]
    pub fn with_revision(
        mut self,
        revision: impl Into<String>,
        lease: Option<Secret<String>>,
        expires_in: Option<u64>,
    ) -> Self {
        self.revision = Some(revision.into());
        self.lease = lease;
        self.expires_in = expires_in;
        self
    }

    /// This, saying a person must act first.
    #[must_use]
    pub fn needing_a_person(mut self) -> Self {
        self.needs_person = true;
        self
    }
}

/// What `write` is asked.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Default)]
#[map(default)]
#[non_exhaustive]
pub struct Writing {
    /// The item, by its id; absent makes a new one, which the provider names.
    pub item: Option<String>,
    /// Its name for people, when it is made or changed.
    pub title: Option<String>,
    /// What it is, when it is made or changed (`login`, `note`).
    pub kind: Option<String>,
    /// The hosts it is for: absent leaves the ones it has, a list replaces them, and an empty list clears them.
    pub hosts: Option<Vec<String>>,
    /// What the provider takes beyond this, under the schema `describe` gives in `write_options`.
    #[schema(sensitive)]
    pub options: Option<Value>,
    /// The fields to keep. A field of the item that is not named stays as it is.
    pub fields: Vec<Field>,
    /// The names of fields to take away.
    pub drop: Vec<String>,
    /// Whether the item must not be there already: when it is, the answer is conflict.
    pub create_only: bool,
    /// The hold it is done under, as [`Held::hold`](crate::Held::hold) gave it: needed while the item is held to be renewed. One
    /// that has ended is a conflict.
    pub hold: Option<Secret<String>>,
    /// The revision this replaces, as a read answered it: a provider holding another answers conflict, so an older
    /// value never replaces a newer one. Absent writes without a check. The check and the write are one step that
    /// holds a lock between processes sharing the store.
    pub expect: Option<String>,
    /// Who asks.
    pub caller: Caller,
    /// Where the item sits: absent leaves its places, a list moves it there (the first its main place), and an
    /// empty list moves it to the top. Taken by a provider whose `describe` says `can_write_places`.
    pub places: Option<Vec<Place>>,
}

/// What `remove` is asked.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq, Default)]
#[map(default)]
#[non_exhaustive]
pub struct Removing {
    /// The item, by its id.
    pub item: String,
    /// The hold it is done under, as a write's.
    pub hold: Option<Secret<String>>,
    /// The revision to remove, checked as a write's is.
    pub expect: Option<String>,
    /// Who asks.
    pub caller: Caller,
}

/// What a write or a removal left.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Written {
    /// How the call ended.
    pub outcome: Outcome,
    /// Why it was not done, in words that hold no value.
    pub why: Option<String>,
    /// The revision the provider now holds, when it keeps one. Never a digest of the value.
    pub revision: Option<String>,
    /// The id of the item written; always present when a write is done.
    pub item: Option<String>,
    /// Whether only a person can do this: nothing the host could give would do. A locked provider that takes a
    /// secret (`Lock::takes_secret`) does not set it, because the host can supply the secret.
    #[map(default)]
    pub needs_person: bool,
}

impl Written {
    /// Done: the item `item`, at `revision` when the provider keeps one.
    #[must_use]
    pub fn done(item: Option<String>, revision: Option<String>) -> Self {
        Self {
            outcome: Outcome::Done,
            why: None,
            revision,
            item,
            needs_person: false,
        }
    }

    /// Not done, for `why`; `revision` is what the provider holds, for a conflict.
    #[must_use]
    pub fn not(outcome: Outcome, why: impl Into<String>, revision: Option<String>) -> Self {
        Self {
            outcome,
            why: Some(why.into()),
            revision,
            item: None,
            needs_person: false,
        }
    }
}

/// What `act` is asked.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Default)]
#[map(default)]
#[non_exhaustive]
pub struct Acting {
    /// The item, by its id; absent is an action of the provider itself.
    pub item: Option<String>,
    /// The action, by the name its listing gave.
    pub action: String,
    /// What the action's form asked for.
    #[schema(sensitive)]
    pub input: Option<Value>,
    /// The token of an answer that needed input, to go on with.
    pub token: Option<Secret<String>>,
    /// The lease an earlier answer gave: checking in names it, and one already gone is done.
    pub lease: Option<Secret<String>>,
    /// Who asks.
    pub caller: Caller,
}

/// What an action left.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Acted {
    /// How the call ended: waiting when somebody else must act first.
    pub outcome: Outcome,
    /// Why it was not done, in words that hold no value.
    pub why: Option<String>,
    /// The item as it stands after, with the actions open on it now.
    pub item: Option<ItemInfo>,
    /// When it needs input: the schema of what to give.
    pub form: Option<Value>,
    /// When it needs input: what to pass back with it.
    pub token: Option<Secret<String>>,
    /// The lease a check out made: what to read under and to check in with.
    pub lease: Option<Secret<String>>,
    /// How many seconds from now the lease ends by itself.
    pub lease_ends_in: Option<u64>,
    /// Whether only a person can do this: nothing the host could give would do. A locked provider that takes a
    /// secret (`Lock::takes_secret`) does not set it, because the host can supply the secret.
    #[map(default)]
    pub needs_person: bool,
}

impl Acted {
    /// Done: the item as it stands after, when there is one.
    #[must_use]
    pub fn done(item: Option<ItemInfo>) -> Self {
        Self {
            outcome: Outcome::Done,
            why: None,
            item,
            form: None,
            token: None,
            lease: None,
            lease_ends_in: None,
            needs_person: false,
        }
    }

    /// Not done, for `why`; `item` is how it stands, when that helps.
    #[must_use]
    pub fn not(outcome: Outcome, why: impl Into<String>, item: Option<ItemInfo>) -> Self {
        Self {
            outcome,
            why: Some(why.into()),
            ..Self::done(item)
        }
    }

    /// This, made under `lease`, which ends by itself in `ends_in` seconds.
    #[must_use]
    pub fn with_lease(mut self, lease: Option<Secret<String>>, ends_in: Option<u64>) -> Self {
        self.lease = lease;
        self.lease_ends_in = ends_in;
        self
    }
}

/// The field of a `key` item that holds its private key, as OpenSSH writes one (`BEGIN OPENSSH PRIVATE KEY`): its
/// kind is `key`.
pub const PRIVATE_KEY: &str = "private_key";

/// The field of a `key` item that holds its public key, public, as OpenSSH writes one on a line
/// (`ssh-ed25519 AAAA... comment`).
pub const PUBLIC_KEY: &str = "public_key";

/// The field of a `login` item that holds its user name; one that is public is the item's `username` in a listing.
pub const USERNAME: &str = "username";

/// The public field that says when what an item holds stops being good, as RFC 3339 in UTC (`2027-01-31T08:00:00Z`): the item's
/// `expires_at` in a listing.
pub const EXPIRES_AT: &str = "expires_at";

/// The public field that says how many may use an item at once, as a whole number: what a hold to use it goes by. Without it
/// there is no limit.
pub const USES_AT_ONCE: &str = "uses_at_once";

/// What `sign` is asked.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq, Default)]
#[map(default)]
#[non_exhaustive]
pub struct Signing {
    /// The item that holds the key, by its id.
    pub item: String,
    /// What to sign, whole: the signer hashes it.
    pub data: Buffer,
    /// The signature algorithm, by its SSH name (`ssh-ed25519`, `ecdsa-sha2-nistp256`, `rsa-sha2-256`,
    /// `rsa-sha2-512`). Absent is the key's own, which for RSA is `rsa-sha2-512`.
    pub algorithm: Option<String>,
    /// The lease an earlier check out answered, to sign under it.
    pub lease: Option<Secret<String>>,
    /// Who asks.
    pub caller: Caller,
}

impl Signing {
    /// `data` signed with the key of `item`, in the key's own algorithm, asked by `caller`.
    #[must_use]
    pub fn new(item: impl Into<String>, data: &[u8], caller: Caller) -> Self {
        Self {
            item: item.into(),
            data: Buffer::new(data),
            caller,
            ..Self::default()
        }
    }

    /// This, in the signature algorithm `algorithm`.
    #[must_use]
    pub fn with_algorithm(mut self, algorithm: impl Into<String>) -> Self {
        self.algorithm = Some(algorithm.into());
        self
    }
}

/// What a signing left. A signature is not a secret; the key is never in the answer.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Signed {
    /// How the call ended: refused for an algorithm the key does not have or one that uses SHA-1.
    pub outcome: Outcome,
    /// Why it was not done, in words that hold no value.
    pub why: Option<String>,
    /// When done: the algorithm it was signed with, by its SSH name.
    pub algorithm: Option<String>,
    /// When done: the signature, as SSH encodes that algorithm's (the second part of an SSH signature, after the
    /// algorithm's name).
    pub signature: Option<Buffer>,
    /// Whether only a person can do this: nothing the host could give would do. A locked provider that takes a
    /// secret (`Lock::takes_secret`) does not set it, because the host can supply the secret.
    #[map(default)]
    pub needs_person: bool,
}

impl Signed {
    /// Done: `signature`, made with `algorithm`.
    #[must_use]
    pub fn of(algorithm: impl Into<String>, signature: &[u8]) -> Self {
        Self {
            outcome: Outcome::Done,
            why: None,
            algorithm: Some(algorithm.into()),
            signature: Some(Buffer::new(signature)),
            needs_person: false,
        }
    }

    /// Not done, for `why`.
    #[must_use]
    pub fn not(outcome: Outcome, why: impl Into<String>) -> Self {
        Self {
            outcome,
            why: Some(why.into()),
            algorithm: None,
            signature: None,
            needs_person: false,
        }
    }
}

/// A variable of a program's environment.
#[derive(ToValue, FromValue, Schema, Debug, Clone)]
#[non_exhaustive]
pub struct EnvVar {
    /// Its name.
    pub name: String,
    /// Its value, which may be a secret (a session's key).
    pub value: Secret<String>,
}

impl EnvVar {
    /// The variable `name` set to `value`.
    #[must_use]
    pub fn new(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            value: Secret::new(value.into()),
        }
    }
}

/// A program for [`Host::run`](crate::Host::run).
///
/// **The environment.** The host chooses the base environment the program starts from: a person's for a person's
/// program, a minimal one for a service. A provider may rely on nothing but what it names in `env`, and names in
/// `remove_env` what must not be there whatever the base holds.
///
/// Its time limit ends the whole process tree, not only the program. Output past `output_limit` is a fault of its
/// own, never a truncated answer.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Default)]
#[map(default)]
#[non_exhaustive]
pub struct Run {
    /// The program: a name the host looks for, or a path.
    pub program: String,
    /// Its arguments, as words. Never a secret: every local user can read a command line.
    pub args: Vec<String>,
    /// Variables the program is given: all it may rely on.
    pub env: Vec<EnvVar>,
    /// Names of variables that must not be there, whatever the host's base environment holds.
    pub remove_env: Vec<String>,
    /// What it reads on its standard input.
    pub input: Option<Secret<String>>,
    /// The longest it may run, in milliseconds; absent leaves it to the host.
    pub timeout_ms: Option<u64>,
    /// The most bytes of output it may write, each stream counted apart; absent leaves it to the host.
    pub output_limit: Option<u64>,
}

impl Run {
    /// `program` with `args` and nothing else.
    #[must_use]
    pub fn new(program: impl Into<String>, args: Vec<String>) -> Self {
        Self {
            program: program.into(),
            args,
            ..Self::default()
        }
    }
}

/// What a program left.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Default)]
#[map(default)]
#[non_exhaustive]
pub struct Ran {
    /// Its exit status; absent when it was stopped (a signal, the time limit).
    pub status: Option<i32>,
    /// What it wrote on its standard output, which may hold secrets.
    pub output: Secret<String>,
    /// What it wrote on its standard error, which may hold secrets too. No `why` of any answer quotes it.
    pub error: Secret<String>,
}

/// A header of an HTTP request or answer. Its value may be a credential (a bearer token), so it is a secret.
#[derive(ToValue, FromValue, Schema, Debug, Clone)]
#[non_exhaustive]
pub struct Header {
    /// Its name, as sent; compared without regard to case.
    pub name: String,
    /// Its value.
    pub value: Secret<String>,
}

impl Header {
    /// The header `name` set to `value`.
    #[must_use]
    pub fn new(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            value: Secret::new(value.into()),
        }
    }
}

/// An HTTP exchange for [`Host::fetch`](crate::Host::fetch).
///
/// **The contract.** The URL is `https`; an `http` one is sent only when `allow_http` says the provider's own
/// settings allow it for that server and the host agrees, and is refused otherwise. The host chooses the route (its
/// proxy) and the certificates it trusts. A redirect to another origin is not followed: its answer comes back as it
/// is. Passing `timeout_ms` and passing `max_response_bytes` are faults of their own, never a short answer.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Default)]
#[map(default)]
#[non_exhaustive]
pub struct Fetch {
    /// The method, such as `GET` or `POST`.
    pub method: String,
    /// The address, with its query.
    pub url: String,
    /// The request's headers.
    pub headers: Vec<Header>,
    /// The request's body; absent sends none.
    pub body: Option<Secret<Buffer>>,
    /// The longest the whole exchange may take, in milliseconds; absent leaves it to the host.
    pub timeout_ms: Option<u64>,
    /// The most bytes the answer's body may hold; absent leaves it to the host.
    pub max_response_bytes: Option<u64>,
    /// Whether the provider's settings allow `http` for this server. The host may still refuse it.
    pub allow_http: bool,
}

impl Fetch {
    /// `method` on `url`, with no header, body or limit of its own.
    #[must_use]
    pub fn new(method: impl Into<String>, url: impl Into<String>) -> Self {
        Self {
            method: method.into(),
            url: url.into(),
            ..Self::default()
        }
    }
}

/// What a server answered an HTTP exchange. Any status is an answer, `4xx` and `5xx` included.
#[derive(ToValue, FromValue, Schema, Debug, Clone)]
#[non_exhaustive]
pub struct Fetched {
    /// The status code.
    pub status: u16,
    /// The answer's headers.
    #[map(default)]
    pub headers: Vec<Header>,
    /// The answer's body, which may hold secrets. No `why` of any answer quotes it.
    #[map(default)]
    pub body: Secret<Buffer>,
}

impl Fetched {
    /// An answer with `status` and `body`, and no header.
    #[must_use]
    pub fn new(status: u16, body: &[u8]) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: Secret::new(Buffer::new(body)),
        }
    }

    /// The value of the first header named `name`, without regard to case.
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|header| header.name.eq_ignore_ascii_case(name))
            .map(|header| header.value.expose().as_str())
    }
}

/// One message to another machine, for [`Host::carry`](crate::Host::carry).
///
/// **The contract.** The host connects as itself, by its own key, which it never tells. It sends the message only once the
/// other end proved the key `peer` names, over a connection sealed with both keys, and once: a message whose answer did not
/// come may have been acted on. Who asks is the host's key, so nothing here says it.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Default)]
#[map(default)]
#[non_exhaustive]
pub struct Carry {
    /// Where the machine listens, such as `wss://HOST/PATH`. An address the host has no way to is a wrong value.
    pub address: String,
    /// The id of its key, `sha256:...`.
    pub peer: String,
    /// The hash of the certificate it has there, `sha256:...`; absent, the authorities the host trusts say.
    pub certificate: Option<String>,
    /// The protocol the message is of, by the name both ends know it.
    pub protocol: String,
    /// The message.
    pub message: Secret<Buffer>,
    /// The longest the answer may take, in milliseconds; absent leaves it to the host.
    pub timeout_ms: Option<u64>,
}

impl Carry {
    /// `message` of `protocol` to the machine with the key `peer` at `address`.
    #[must_use]
    pub fn new(
        address: impl Into<String>,
        peer: impl Into<String>,
        protocol: impl Into<String>,
        message: &[u8],
    ) -> Self {
        Self {
            address: address.into(),
            peer: peer.into(),
            protocol: protocol.into(),
            message: Secret::new(Buffer::new(message)),
            ..Self::default()
        }
    }
}

/// What came back of a [`Carry`].
#[derive(ToValue, FromValue, Schema, Debug, Clone)]
#[non_exhaustive]
pub struct Carried {
    /// `done` with the answer; `refused` when the machine takes nothing of that protocol from this one, or proved another
    /// key.
    pub outcome: Outcome,
    /// The answer.
    #[map(default)]
    pub message: Secret<Buffer>,
    /// Why there is none, in words for a person.
    pub why: Option<String>,
}

impl Carried {
    /// An answer.
    #[must_use]
    pub fn back(message: &[u8]) -> Self {
        Self {
            outcome: Outcome::Done,
            message: Secret::new(Buffer::new(message)),
            why: None,
        }
    }

    /// No answer, and why.
    #[must_use]
    pub fn not(outcome: Outcome, why: impl Into<String>) -> Self {
        Self {
            outcome,
            message: Secret::default(),
            why: Some(why.into()),
        }
    }
}

/// One use of a file the host keeps, for [`Host::file`](crate::Host::file).
///
/// **The contract.** The host keeps the bytes as they are and in no other place, for the program it runs in alone. A
/// replacement is whole: what is read after a fault is what was there before.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Default)]
#[map(default)]
#[non_exhaustive]
pub struct Filing {
    /// The file's name, as the provider's settings give it.
    pub name: String,
    /// What to put in its place, making it when it is not there. Absent, it is read.
    pub content: Option<Secret<Buffer>>,
}

impl Filing {
    /// Reads the file `name`.
    #[must_use]
    pub fn read(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            content: None,
        }
    }

    /// Puts `content` in the place of the file `name`.
    #[must_use]
    pub fn write(name: impl Into<String>, content: &[u8]) -> Self {
        Self {
            name: name.into(),
            content: Some(Secret::new(Buffer::new(content))),
        }
    }
}

/// What came of a [`Filing`].
#[derive(ToValue, FromValue, Schema, Debug, Clone, Default)]
#[map(default)]
#[non_exhaustive]
pub struct Filed {
    /// The file that was read. Absent when it is not there, and after a replacement.
    pub content: Option<Secret<Buffer>>,
}

impl Filed {
    /// What a file that was read holds, or that it is not there.
    #[must_use]
    pub fn holding(content: Option<&[u8]>) -> Self {
        Self {
            content: content.map(|bytes| Secret::new(Buffer::new(bytes))),
        }
    }
}
