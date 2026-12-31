//! Holding items and watching them for a change: the library does the waiting, whatever the provider can.

use core::time::Duration;

use guacara_api::hold::MOST_WATCHED;
use guacara_api::{Answer, Held, Holding, Known, News, Outcome, Watched, Watching};

use crate::error::Error;
use crate::guacara::Guacara;

/// How often a held item is asked about again.
const ASKS_EVERY: Duration = Duration::from_millis(500);
/// How often the items of a provider that does not hear of changes are looked at.
const LOOKS_EVERY: Duration = Duration::from_secs(3);
/// How often a watch sees whether this library itself wrote something, which is looked at right away.
const NOTICES_EVERY: Duration = Duration::from_millis(100);
/// The most one question to a provider that waits by itself waits.
const WAITS_AT_ONCE: Duration = Duration::from_secs(20);

/// Whether this program can wait: a page of a browser cannot.
const CAN_WAIT: bool = cfg!(not(target_family = "wasm"));

fn millis(time: Duration) -> u64 {
    u64::try_from(time.as_millis()).unwrap_or(u64::MAX)
}

impl Guacara {
    /// Takes, extends, gives back or tells the holds on one item. While others hold it, asks again for as long as `wait`; the
    /// answer is `waiting`, with who holds it and for how long, when the time was up. In a browser it does not wait.
    ///
    /// # Errors
    ///
    /// As [`Guacara::list`]; `unsupported` when the items of the provider cannot be held.
    pub fn hold(&self, instance: &str, holding: &Holding, wait: Duration) -> Result<Held, Error> {
        let started = self.now();
        loop {
            let held = self.guarded(
                instance,
                &holding.caller,
                &mut Vec::new(),
                |provider, host| Held::from_answer(&provider.hold(holding.clone(), host)?),
            )?;
            let left = wait.saturating_sub(self.now().saturating_duration_since(started));
            if held.outcome != Outcome::Waiting || left.is_zero() || !CAN_WAIT {
                return Ok(held);
            }
            std::thread::sleep(left.min(ASKS_EVERY));
        }
    }

    /// Waits until an item named is at another revision than the one known, or `wait_ms` is over, and tells which, without a
    /// value. What the cache held of those is dropped, so the next read is of the provider. Nobody is asked to unlock for it: a
    /// locked instance is answered `locked` at once. A provider that does not hear of changes is looked at every few seconds.
    /// In a browser it does not wait.
    ///
    /// # Errors
    ///
    /// As [`Guacara::list`]; `unsupported` when the provider neither tells of changes, nor looks, nor lists.
    pub fn watch(&self, instance: &str, mut watching: Watching) -> Result<Watched, Error> {
        if watching.items.len() > MOST_WATCHED {
            let why = format!("at most {MOST_WATCHED} items are watched at once");
            return Ok(Watched::not(Outcome::Refused, why));
        }
        watching.caller.attended = false;
        let wait = Duration::from_millis(watching.wait_ms.unwrap_or(0));
        let tells = self.describe(instance, &watching.caller)?.can_watch;
        let started = self.now();
        loop {
            let left = wait.saturating_sub(self.now().saturating_duration_since(started));
            let wrote = self.changes.count();
            let watched = if tells {
                watching.wait_ms = Some(millis(left.min(WAITS_AT_ONCE)));
                self.guarded(
                    instance,
                    &watching.caller,
                    &mut Vec::new(),
                    |provider, host| provider.watch(watching.clone(), host),
                )?
            } else {
                self.look_for_news(instance, &watching)?
            };
            for news in &watched.news {
                self.cache.forget_item(instance, &news.item, self.now());
            }
            if !watched.outcome.is_done() || !watched.news.is_empty() || !CAN_WAIT {
                return Ok(watched);
            }
            // Also after a provider that waits by itself: one that answered at once would be asked without end.
            let pause = if tells { NOTICES_EVERY } else { LOOKS_EVERY };
            let asked = self.now();
            loop {
                let now = self.now();
                let left = wait.saturating_sub(now.saturating_duration_since(started));
                if left.is_zero() {
                    return Ok(watched);
                }
                let paused = now.saturating_duration_since(asked);
                if paused >= pause || self.changes.count() != wrote {
                    break;
                }
                std::thread::sleep(left.min(NOTICES_EVERY));
            }
        }
    }

    /// The items of `watching` that are not at the revision known, by looking at each.
    fn look_for_news(&self, instance: &str, watching: &Watching) -> Result<Watched, Error> {
        let mut news = Vec::new();
        for Known { item, revision, .. } in &watching.items {
            let looked = self.find(instance, item, &watching.caller)?;
            match (looked.outcome, looked.item) {
                (Outcome::Done, Some(now)) => {
                    if revision.is_none() || now.revision != *revision {
                        news.push(News::new(item, now.revision, now.expires_at));
                    }
                }
                (Outcome::Done | Outcome::Missing, _) => news.push(News::gone(item)),
                (outcome, _) => {
                    let mut watched = Watched::not(outcome, looked.why.unwrap_or_default());
                    watched.needs_person = looked.needs_person;
                    return Ok(watched);
                }
            }
        }
        Ok(Watched::of(news))
    }
}
