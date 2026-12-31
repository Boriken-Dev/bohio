//! Asking the desktop app of this user, when it is open, for what an instance that is locked here holds: a vault unlocked
//! there is not unlocked again in every program.
//!
//! The settings say whether the app answers programs, where and by which key ([`ServeSettings`]); nothing is asked
//! otherwise. The app decides what this program may use, and an answer that is not done counts as none.

use alloc::sync::Arc;
use core::time::Duration;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use guacara_api::{Caller, Listed, Listing, Looked, Looking, Read, Reading};
use guacara_link::{Asks as _, Identity, Link, PeerId, door};

use crate::settings::ServeSettings;

/// How long an app that did not answer is left alone.
const RESTS: Duration = Duration::from_secs(5);
/// What the page after one of the app's begins with, so that it is never asked of the instance itself.
const PAGE: &str = "app:";

enum Kept {
    Nothing,
    Up(Arc<Link>),
    /// It did not answer then.
    Down(Instant),
}

/// The desktop app of this user, as the settings name it.
pub(crate) struct Share {
    /// The file with this program's own key, made on first use.
    identity: PathBuf,
    /// The door, as in the settings.
    door: Option<String>,
    app: PeerId,
    kept: Mutex<Kept>,
}

impl Share {
    /// `None` where the settings do not have the app answer programs.
    pub(crate) fn new(identity: PathBuf, serve: &ServeSettings) -> Option<Self> {
        let id = serve
            .programs_id
            .as_deref()
            .filter(|_| serve.programs_in_app)?;
        let app = id.parse().ok()?;
        Some(Self {
            identity,
            door: serve.door.clone(),
            app,
            kept: Mutex::new(Kept::Nothing),
        })
    }

    fn knock(&self) -> Result<Link, String> {
        let door = match &self.door {
            Some(named) => door::named(named),
            None => door::name("programs"),
        };
        let door = door.map_err(|error| error.to_string())?;
        let identity =
            Identity::open_or_create(&self.identity).map_err(|error| error.to_string())?;
        Link::knock(&door, &identity, self.app).map_err(|error| error.to_string())
    }

    /// The link to the app, a new one where there is none that stands.
    fn link(&self) -> Option<Arc<Link>> {
        // Held while it knocks: the calls of one program wait for one answer.
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        match &*kept {
            Kept::Up(link) if link.is_up() => return Some(Arc::clone(link)),
            Kept::Down(since) if since.elapsed() < RESTS => return None,
            _ => {}
        }
        match self.knock() {
            Ok(link) => {
                let link = Arc::new(link);
                *kept = Kept::Up(Arc::clone(&link));
                Some(link)
            }
            Err(why) => {
                tracing::debug!("the app was not asked: {why}");
                *kept = Kept::Down(Instant::now());
                None
            }
        }
    }

    /// What `ask` answers over the link, where this may be asked for `caller` and `instance`.
    fn ask<T>(
        &self,
        instance: &str,
        caller: &Caller,
        ask: impl Fn(&Link, Option<Duration>) -> Result<T, guacara_link::Error>,
    ) -> Option<T> {
        // A service has no person whose app this is, and a name with a `/` cannot be told from an item's.
        if !caller.attended || instance.contains('/') {
            return None;
        }
        let within = caller.deadline_ms.map(Duration::from_millis);
        let mut link = self.link()?;
        let mut answer = ask(&link, within);
        // The app ends a link that stood unused: the call that finds it ended begins another.
        if answer.is_err() && !link.is_up() {
            link = self.link()?;
            answer = ask(&link, within);
        }
        answer
            .inspect_err(|why| tracing::debug!(instance, "the app did not answer: {why}"))
            .ok()
    }

    /// The app's answer is for this call alone: kept here, it would outlast the vault being locked there and what this
    /// program may use being taken away.
    pub(crate) fn read(&self, instance: &str, reading: &Reading) -> Option<Read> {
        // A lease is the provider's with this program: the app has none to give.
        if reading.lease.is_some() {
            return None;
        }
        let mut asked = reading.clone();
        asked.item = format!("{instance}/{}", reading.item);
        // It is this program's kept copy that has a revision, and the app's answer does not renew it.
        asked.unless_revision = None;
        let mut read = self.ask(instance, &reading.caller, |link, within| {
            link.read(asked.clone(), within)
        })?;
        read.expires_in = Some(0);
        read.ask_again_in = None;
        read.outcome.is_done().then_some(read)
    }

    pub(crate) fn look(&self, instance: &str, looking: &Looking) -> Option<Looked> {
        let mut asked = looking.clone();
        asked.item = format!("{instance}/{}", looking.item);
        let mut looked = self.ask(instance, &looking.caller, |link, within| {
            link.look(asked.clone(), within)
        })?;
        if !looked.outcome.is_done() {
            return None;
        }
        let item = looked.item.as_mut()?;
        item.id = own(instance, &item.id)?;
        Some(looked)
    }

    /// A page of the app's items, those of other instances left out: it may be short, or empty with more to follow.
    pub(crate) fn list(&self, instance: &str, listing: &Listing) -> Option<Listed> {
        let after = match &listing.after {
            Some(after) => Some(after.strip_prefix(PAGE)?.to_owned()),
            None => None,
        };
        let mut asked = listing.clone();
        asked.after = after;
        let mut listed = self.ask(instance, &listing.caller, |link, within| {
            link.list(asked.clone(), within)
        })?;
        if !listed.outcome.is_done() {
            return None;
        }
        listed
            .items
            .retain_mut(|item| match own(instance, &item.id) {
                Some(id) => {
                    item.id = id;
                    true
                }
                None => false,
            });
        listed.next = listed.next.map(|next| format!("{PAGE}{next}"));
        // The app granted nothing of this instance as far as can be seen: it is asked for here instead.
        (!listed.items.is_empty() || listed.next.is_some() || listing.after.is_some())
            .then_some(listed)
    }
}

/// Whether `listing` goes on with a page of the app's.
pub(crate) fn goes_on(listing: &Listing) -> bool {
    let after = listing.after.as_deref();
    after.is_some_and(|after| after.starts_with(PAGE))
}

/// The id within `instance` of what the app calls `INSTANCE/ITEM`.
fn own(instance: &str, id: &str) -> Option<String> {
    let id = id.strip_prefix(instance)?.strip_prefix('/')?;
    Some(id.to_owned())
}
