// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The discovery kind: what can be reached, looked for on a network, in a hypervisor, among the phones on a cable.
//!
//! A search answers as it finds. What it finds is an address and not a session: whoever searched decides what to open. A
//! machine that cannot be opened now is found too, and says what would help.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use guatiao::library::{Object, ProviderError};
use guatiao::{FromValue, Schema, ToValue, Value};

use crate::ask::Asker;
use crate::model::{Ending, Notice, SourceInfo};
use crate::vocab::ending;

/// What is looked for.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Default, PartialEq, Eq)]
#[map(crate = ::guatiao)]
#[non_exhaustive]
pub struct SearchWanted {
    /// The search goes on after everything was found once, and tells what comes, changes and goes. A source that lacks
    /// [`crate::vocab::discovery::WATCH`] ends all the same.
    #[map(default)]
    pub watch: bool,
    /// How long to look, in milliseconds, where only time tells that there is no more; the source's own choice when absent.
    pub for_ms: Option<u64>,
}

impl SearchWanted {
    /// A search that goes on.
    #[must_use]
    pub fn watching() -> Self {
        Self {
            watch: true,
            ..Self::default()
        }
    }

    /// The same, looking for `for_ms` milliseconds.
    #[must_use]
    pub fn lasting(mut self, for_ms: u64) -> Self {
        self.for_ms = Some(for_ms);
        self
    }
}

/// One way to open what was found.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Default, PartialEq, Eq)]
#[map(crate = ::guatiao)]
pub struct Reachable {
    /// Its address, with a scheme and without a password: `vnc://attic:5900`.
    pub address: String,
    /// What is there ([`crate::vocab::discovery`]): a terminal or a desktop.
    pub shows: Option<String>,
    /// A name for this way, where there are several.
    pub name: Option<String>,
    /// What else the source knows of opening it, by the names of the settings of what opens such an address: a key file, a
    /// timeout. No secret, and nothing that decides who is trusted. What opens it takes the ones it knows.
    #[map(default)]
    pub settings: BTreeMap<String, Value>,
}

/// Something that was found.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Default, PartialEq, Eq)]
#[map(crate = ::guatiao)]
#[non_exhaustive]
pub struct Found {
    /// The same each time it is found, also in another search: a serial number, never a place in a list.
    pub id: String,
    /// What it calls itself, for a person.
    pub name: String,
    /// What it is part of: a cluster's node, a network.
    pub group: Option<String>,
    /// More of it, for a person: its model, its address.
    pub detail: Option<String>,
    /// How it is, in the source's own word: `running`, `offline`.
    pub state: Option<String>,
    /// What else is known of it, as `name:value` or one word: `model:R440`, `wireless`.
    #[map(default)]
    pub tags: Vec<String>,
    /// How it can be opened, the usual way first. None when it cannot be opened now.
    #[map(default)]
    pub ways: Vec<Reachable>,
    /// What a person can do so that it can be opened.
    pub advice: Option<String>,
}

impl Found {
    /// Something known by `id` and called `name`, that cannot be opened.
    #[must_use]
    pub fn new(id: &str, name: &str) -> Self {
        Self {
            id: id.to_owned(),
            name: name.to_owned(),
            ..Self::default()
        }
    }

    /// The same, with `address` as one more way to open what `shows` says ([`crate::vocab::discovery`]).
    #[must_use]
    pub fn way(mut self, address: &str, shows: &str) -> Self {
        self.ways.push(Reachable {
            address: address.to_owned(),
            shows: Some(shows.to_owned()),
            ..Reachable::default()
        });
        self
    }
}

/// What a search came to since it was last asked.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Default, PartialEq, Eq)]
#[map(crate = ::guatiao)]
#[non_exhaustive]
pub struct SearchNews {
    /// What was found. One with an id that was told before takes its place.
    #[map(default)]
    pub found: Vec<Found>,
    /// The ids of what is not there any more.
    #[map(default)]
    pub gone: Vec<String>,
    /// What went wrong beside what was found: one of several machines did not answer.
    #[map(default)]
    pub notices: Vec<Notice>,
    /// Everything there is was told once. A search that watches goes on.
    #[map(default)]
    pub complete: bool,
    /// The search is over, and why: `exited` when it came to its end, anything else when it could not go on.
    pub ended: Option<Ending>,
}

impl SearchNews {
    /// Whether nothing happened.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// A source that finds what can be reached.
#[guatiao::kind(name = "bohio_discovery")]
pub trait DiscoverySource: Send + Sync {
    /// What this source is and can do now.
    ///
    /// # Errors
    ///
    /// Only a source that cannot even describe itself.
    fn describe(&self) -> Result<SourceInfo, ProviderError>;

    /// Begins to look, and answers before anything is found. `asker` is asked what the source needs to know, such as a
    /// password it was not configured with; a source that asks offers [`crate::vocab::discovery::ASKS`].
    ///
    /// # Errors
    ///
    /// `GONE` when it cannot look at all (the reason is the message): that is no empty search.
    fn search(
        &self,
        wanted: SearchWanted,
        asker: Object<dyn Asker>,
    ) -> Result<Object<dyn Search>, ProviderError>;
}

/// One search. Letting go of it ends it.
#[guatiao::kind(object, name = "bohio_search")]
pub trait Search: Send + Sync {
    /// What it came to since the last call, waiting up to `wait_ms` for something. Once it is over every call says so at
    /// once.
    ///
    /// # Errors
    ///
    /// `INTERNAL`.
    fn next(&self, wait_ms: u64) -> Result<SearchNews, ProviderError>;
}

/// The finding end of a search made with [`finds`]. What is found while nobody asks is joined by its id, so a search nobody
/// reads holds each thing once.
#[derive(Debug, Clone)]
pub struct Finder {
    shared: Arc<Shared>,
}

/// A search for a source to answer with, and the end its own thread tells what it finds.
///
/// ```
/// use bohio_api::discovery::{Found, finds};
///
/// let (finder, search) = finds();
/// std::thread::spawn(move || {
///     finder.found(Found::new("attic", "Attic").way("vnc://attic:5900", "desktop"));
///     finder.finish();
/// });
/// # drop(search);
/// ```
#[must_use]
pub fn finds() -> (Finder, Object<dyn Search>) {
    let shared = Arc::new(Shared::default());
    let finder = Finder {
        shared: Arc::clone(&shared),
    };
    (finder, Finds { shared }.into_object())
}

#[derive(Debug, Default)]
struct Shared {
    news: Mutex<SearchNews>,
    happened: Condvar,
    let_go: AtomicBool,
}

impl Shared {
    fn news(&self) -> MutexGuard<'_, SearchNews> {
        self.news.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn tell(&self, act: impl FnOnce(&mut SearchNews)) {
        act(&mut self.news());
        self.happened.notify_all();
    }
}

impl Finder {
    /// Tells something that was found, or how it is now.
    pub fn found(&self, found: Found) {
        self.shared.tell(|news| {
            news.gone.retain(|id| *id != found.id);
            match news.found.iter_mut().find(|known| known.id == found.id) {
                Some(known) => *known = found,
                None => news.found.push(found),
            }
        });
    }

    /// Tells that `id` is not there any more.
    pub fn gone(&self, id: &str) {
        self.shared.tell(|news| {
            news.found.retain(|found| found.id != id);
            if !news.gone.iter().any(|gone| gone == id) {
                news.gone.push(id.to_owned());
            }
        });
    }

    /// Tells something that went wrong while the search goes on.
    pub fn notice(&self, notice: Notice) {
        self.shared.tell(|news| {
            if !news.notices.contains(&notice) {
                news.notices.push(notice);
            }
        });
    }

    /// Tells that everything there is was told, in a search that goes on.
    pub fn complete(&self) {
        self.shared.tell(|news| news.complete = true);
    }

    /// The search came to its end.
    pub fn finish(&self) {
        self.shared.tell(|news| {
            news.complete = true;
            news.ended.get_or_insert(Ending {
                why: ending::EXITED.to_owned(),
                text: None,
            });
        });
    }

    /// The search cannot go on, and why.
    pub fn end(&self, ending: Ending) {
        self.shared.tell(|news| {
            news.ended.get_or_insert(ending);
        });
    }

    /// Waits for `time`, and answers whether anybody still wants to know: a thread that looks again and again ends when not.
    #[must_use]
    pub fn wanted_after(&self, time: Duration) -> bool {
        let let_go = || self.shared.let_go.load(Ordering::Acquire);
        let end = Instant::now().checked_add(time);
        let mut news = self.shared.news();
        while !let_go() {
            let left = end.map_or(time, |end| end.saturating_duration_since(Instant::now()));
            if left.is_zero() {
                return true;
            }
            (news, _) = self
                .shared
                .happened
                .wait_timeout(news, left)
                .unwrap_or_else(PoisonError::into_inner);
        }
        false
    }
}

struct Finds {
    shared: Arc<Shared>,
}

impl Search for Finds {
    fn next(&self, wait_ms: u64) -> Result<SearchNews, ProviderError> {
        let (mut news, _) = self
            .shared
            .happened
            .wait_timeout_while(self.shared.news(), Duration::from_millis(wait_ms), |news| {
                news.is_empty()
            })
            .unwrap_or_else(PoisonError::into_inner);
        let ended = news.ended.clone();
        let told = std::mem::take(&mut *news);
        news.ended = ended;
        Ok(told)
    }
}

impl Drop for Finds {
    fn drop(&mut self) {
        // Under the lock, so that one who is about to wait is not missed.
        let news = self.shared.news();
        self.shared.let_go.store(true, Ordering::Release);
        drop(news);
        self.shared.happened.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_found_while_nobody_asks_is_joined() {
        let (finder, search) = finds();
        finder.found(Found::new("a", "Attic"));
        finder.found(Found::new("b", "Barn"));
        finder.gone("b");
        finder.found(Found::new("a", "Attic").way("vnc://attic", "desktop"));
        let news = search.next(0).unwrap();
        assert_eq!(news.found.len(), 1);
        assert_eq!(news.found[0].ways[0].address, "vnc://attic");
        assert_eq!(news.gone, ["b"]);
        assert!(!news.complete && news.ended.is_none());
        assert!(search.next(0).unwrap().is_empty());
        finder.found(Found::new("b", "Barn"));
        finder.finish();
        let last = search.next(0).unwrap();
        assert!(last.complete && last.ended.is_some() && last.found.len() == 1);
        let after = search.next(60_000).unwrap();
        assert_eq!((after.found.len(), after.ended), (0, last.ended));
    }

    #[test]
    fn whoever_looks_learns_that_nobody_wants_to_know() {
        let (finder, search) = finds();
        assert!(finder.wanted_after(Duration::ZERO));
        let looking = std::thread::spawn(move || finder.wanted_after(Duration::from_secs(60)));
        drop(search);
        assert!(!looking.join().unwrap());
    }
}
