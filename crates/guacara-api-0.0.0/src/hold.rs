//! Holding an item, so that one program at a time renews it and a limited number use it, and watching items for a change.
//!
//! A hold is for a time. One that ran out is gone: whoever names it afterwards is told so, and gets it back only by taking a
//! new one. [`Holds`] is the table a provider that keeps items of its own keeps beside each.

use alloc::borrow::ToOwned;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use guatiao::library::ProviderError;
use guatiao::{FromValue, Schema, Secret, ToValue};

use crate::error::bad_value;
use crate::model::{Caller, Outcome};

/// How many seconds a hold to renew lasts when the request names none.
pub const RENEW_SECONDS: u64 = 60;
/// How many seconds a hold to use lasts when the request names none.
pub const USE_SECONDS: u64 = 300;
/// The most seconds a hold lasts without being extended.
pub const MOST_SECONDS: u64 = 86_400;
/// The most holds one item has at once.
pub const MOST_HOLDS: usize = 256;
/// The most items one [`Watching`] names.
pub const MOST_WATCHED: usize = 100;
/// The most characters of a holder's name that are kept.
const LONGEST_NAME: usize = 200;

/// What a hold is for.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq, Default)]
#[map(rename_all = "snake_case")]
#[non_exhaustive]
pub enum HoldPurpose {
    /// To use the item, with as many others as its public field [`USES_AT_ONCE`](crate::model::USES_AT_ONCE) allows.
    #[default]
    Use,
    /// To write the item anew. One holder at a time, who does not wait for those that use it; reading goes on, and a write
    /// that does not name the hold waits.
    Renew,
    /// A word an older build does not know; the word is kept. It is refused.
    #[map(other)]
    Unknown(String),
}

impl HoldPurpose {
    /// How many seconds a hold lasts when nobody says.
    fn seconds(&self) -> u64 {
        match self {
            Self::Renew => RENEW_SECONDS,
            _ => USE_SECONDS,
        }
    }
}

/// What `hold` does.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq, Default)]
#[map(rename_all = "snake_case")]
#[non_exhaustive]
pub enum HoldAct {
    /// Tells who holds the item.
    #[default]
    See,
    /// Takes a new hold.
    Take,
    /// Has the hold named last from now on again.
    Extend,
    /// Gives the hold named back; one already gone is done.
    Release,
    /// Ends another's hold, named by [`Holder::id`]: for a person.
    Free,
    /// A word an older build does not know; the word is kept. It is refused.
    #[map(other)]
    Unknown(String),
}

/// What `hold` is asked.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq, Default)]
#[map(default)]
#[non_exhaustive]
pub struct Holding {
    /// The item, by its id.
    pub item: String,
    /// What to do.
    pub act: HoldAct,
    /// What a hold is taken for.
    pub purpose: HoldPurpose,
    /// The hold to extend or to release, as [`Held::hold`] gave it.
    pub hold: Option<Secret<String>>,
    /// The hold to free, by [`Holder::id`].
    pub id: Option<String>,
    /// Who holds it, in words a person knows (`Desk on this laptop`); absent is the caller's `who`.
    pub holder: Option<String>,
    /// How many seconds it lasts from now; absent is [`RENEW_SECONDS`] or [`USE_SECONDS`], and [`MOST_SECONDS`] is the most.
    pub seconds: Option<u64>,
    /// Who asks.
    pub caller: Caller,
}

impl Holding {
    /// `act` on `item`, for `purpose`.
    #[must_use]
    pub fn new(item: impl Into<String>, act: HoldAct, purpose: HoldPurpose) -> Self {
        Self {
            item: item.into(),
            act,
            purpose,
            ..Self::default()
        }
    }

    /// This, naming the hold `hold`.
    #[must_use]
    pub fn naming(mut self, hold: Secret<String>) -> Self {
        self.hold = Some(hold);
        self
    }
}

/// One who holds an item.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Holder {
    /// What [`HoldAct::Free`] names it by. It is not the hold, which only its holder has.
    pub id: String,
    /// Who it says it is.
    #[map(default)]
    pub name: String,
    /// What for.
    #[map(default)]
    pub purpose: HoldPurpose,
    /// How many seconds from now it ends.
    #[map(default)]
    pub ends_in: u64,
}

/// What `hold` answered.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Held {
    /// How the call ended: `waiting` while others hold the item, `conflict` when the hold named has ended.
    pub outcome: Outcome,
    /// Why it was not done, in words that hold no value.
    pub why: Option<String>,
    /// The hold taken or extended: what a write names, and what extends and releases it.
    pub hold: Option<Secret<String>>,
    /// How many seconds from now that hold ends.
    pub ends_in: Option<u64>,
    /// Everyone who holds the item now, the caller included.
    #[map(default)]
    pub holders: Vec<Holder>,
    /// How many may use the item at once, when it says.
    pub uses_at_once: Option<u64>,
    /// Whether only a person can do this: nothing the host could give would do.
    #[map(default)]
    pub needs_person: bool,
}

impl Held {
    /// Done, with nothing to tell.
    #[must_use]
    pub fn done() -> Self {
        Self {
            outcome: Outcome::Done,
            why: None,
            hold: None,
            ends_in: None,
            holders: Vec::new(),
            uses_at_once: None,
            needs_person: false,
        }
    }

    /// Not done, for `why`.
    #[must_use]
    pub fn not(outcome: Outcome, why: impl Into<String>) -> Self {
        Self {
            outcome,
            why: Some(why.into()),
            ..Self::done()
        }
    }
}

/// An item and the revision of it a caller knows.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq, Default)]
#[map(default)]
#[non_exhaustive]
pub struct Known {
    /// The item, by its id.
    pub item: String,
    /// The revision known; absent, any revision is news.
    pub revision: Option<String>,
}

impl Known {
    /// `item`, known at `revision`.
    #[must_use]
    pub fn new(item: impl Into<String>, revision: Option<String>) -> Self {
        Self {
            item: item.into(),
            revision,
        }
    }
}

/// What `watch` is asked.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq, Default)]
#[map(default)]
#[non_exhaustive]
pub struct Watching {
    /// The items, at most [`MOST_WATCHED`].
    pub items: Vec<Known>,
    /// How long to wait for a change, in milliseconds; absent or 0 answers at once. A provider may answer sooner with none.
    pub wait_ms: Option<u64>,
    /// Who asks.
    pub caller: Caller,
}

/// An item that is not at the revision its caller knew.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct News {
    /// The item, by its id.
    pub item: String,
    /// The revision it is at now.
    pub revision: Option<String>,
    /// When it stops being good, as its public field says ([`ItemInfo::expires_at`](crate::ItemInfo::expires_at)).
    pub expires_at: Option<String>,
    /// Whether it is not there any more.
    #[map(default)]
    pub gone: bool,
}

impl News {
    /// `item` is at `revision` now.
    #[must_use]
    pub fn new(
        item: impl Into<String>,
        revision: Option<String>,
        expires_at: Option<String>,
    ) -> Self {
        Self {
            item: item.into(),
            revision,
            expires_at,
            gone: false,
        }
    }

    /// `item` is gone.
    #[must_use]
    pub fn gone(item: impl Into<String>) -> Self {
        Self {
            gone: true,
            ..Self::new(item, None, None)
        }
    }
}

/// What `watch` answered: done with the items that changed, or with none when the time was up.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Watched {
    /// How the call ended.
    pub outcome: Outcome,
    /// Why it was not done, in words that hold no value.
    pub why: Option<String>,
    /// What changed, without a value.
    #[map(default)]
    pub news: Vec<News>,
    /// Whether only a person can do this: nothing the host could give would do.
    #[map(default)]
    pub needs_person: bool,
}

impl Watched {
    /// These changed.
    #[must_use]
    pub fn of(news: Vec<News>) -> Self {
        Self {
            outcome: Outcome::Done,
            why: None,
            news,
            needs_person: false,
        }
    }

    /// Not done, for `why`.
    #[must_use]
    pub fn not(outcome: Outcome, why: impl Into<String>) -> Self {
        Self {
            outcome,
            why: Some(why.into()),
            news: Vec::new(),
            needs_person: false,
        }
    }
}

/// One hold as a store keeps it, by the names of its fields here.
#[derive(ToValue, FromValue, Debug, Clone)]
struct Kept {
    hold: Secret<String>,
    id: String,
    name: String,
    purpose: HoldPurpose,
    /// When it ends, in milliseconds since 1970.
    until: u64,
    /// How long it was taken for, in milliseconds: the most it may have left, should the clock be set back.
    lasts: u64,
}

/// The holds of one item, for a provider that keeps its items itself. The provider keeps it beside the item, and changes both
/// as one step with whoever else writes there.
///
/// Every call takes the time, in milliseconds since 1970, from the clock everyone who shares the store goes by.
#[derive(ToValue, FromValue, Debug, Clone, Default)]
#[map(default)]
pub struct Holds {
    held: Vec<Kept>,
}

impl Holds {
    /// Does what `request` asks. `uses_at_once` is what the item says ([`KeptItem::uses_at_once`](crate::kept::KeptItem::uses_at_once)),
    /// and `random` makes a text nobody can guess. The table is to be kept when [`changed`](Self::changed) says so.
    ///
    /// # Errors
    ///
    /// A bad value for a request that lacks what its act needs, and what `random` fails with.
    pub fn apply(
        &mut self,
        request: &Holding,
        uses_at_once: Option<u64>,
        now: u64,
        mut random: impl FnMut() -> Result<String, ProviderError>,
    ) -> Result<Held, ProviderError> {
        self.end(now);
        let mut answer = match &request.act {
            HoldAct::See => Held::done(),
            HoldAct::Take => match self.in_the_way(&request.purpose, uses_at_once, now) {
                Some(refused) => refused,
                None => {
                    let lasts = lasts(request, &request.purpose);
                    let hold = Secret::new(random()?);
                    self.held.push(Kept {
                        hold: hold.clone(),
                        id: random()?,
                        name: name_of(request),
                        purpose: request.purpose.clone(),
                        until: now.saturating_add(lasts),
                        lasts,
                    });
                    taken(hold, lasts)
                }
            },
            HoldAct::Extend => {
                let named = named(request)?;
                match self.held.iter_mut().find(|kept| kept.hold == *named) {
                    Some(kept) => {
                        kept.lasts = lasts(request, &kept.purpose);
                        kept.until = now.saturating_add(kept.lasts);
                        taken(named.clone(), kept.lasts)
                    }
                    None => Held::not(Outcome::Conflict, ENDED),
                }
            }
            HoldAct::Release => {
                let named = named(request)?;
                self.held.retain(|kept| kept.hold != *named);
                Held::done()
            }
            HoldAct::Free => {
                let id = request
                    .id
                    .as_deref()
                    .ok_or_else(|| bad_value("freeing a hold names it by its id"))?;
                self.held.retain(|kept| kept.id != id);
                Held::done()
            }
            HoldAct::Unknown(_) => Held::not(Outcome::Refused, "this act of a hold is not known"),
        };
        answer.holders = self.holders(now);
        answer.uses_at_once = uses_at_once;
        Ok(answer)
    }

    /// Whether `act` may have changed what is to be kept.
    #[must_use]
    pub fn changed(act: &HoldAct, answer: &Held) -> bool {
        *act != HoldAct::See && answer.outcome.is_done()
    }

    /// Why an item with these holds is not written or removed by a request that names `hold`, or names none.
    #[must_use]
    pub fn keeps_from_writing(
        &self,
        hold: Option<&Secret<String>>,
        now: u64,
    ) -> Option<(Outcome, String)> {
        let live = || self.held.iter().filter(|kept| kept.left(now) > 0);
        if let Some(named) = hold {
            let Some(own) = live().find(|kept| kept.hold == *named) else {
                return Some((Outcome::Conflict, ENDED.to_owned()));
            };
            if own.purpose == HoldPurpose::Renew {
                return None;
            }
        }
        live()
            .find(|kept| kept.purpose == HoldPurpose::Renew)
            .map(|kept| (Outcome::Waiting, being_renewed(kept, now)))
    }

    /// Everyone who holds the item at `now`.
    #[must_use]
    pub fn holders(&self, now: u64) -> Vec<Holder> {
        self.held
            .iter()
            .filter(|kept| kept.left(now) > 0)
            .map(|kept| Holder {
                id: kept.id.clone(),
                name: kept.name.clone(),
                purpose: kept.purpose.clone(),
                ends_in: seconds(kept.left(now)),
            })
            .collect()
    }

    /// Whether nothing is held at `now`, so there is nothing to keep.
    #[must_use]
    pub fn is_empty(&self, now: u64) -> bool {
        self.held.iter().all(|kept| kept.left(now) == 0)
    }

    /// Takes away what has ended.
    fn end(&mut self, now: u64) {
        self.held.retain(|kept| kept.left(now) > 0);
    }

    /// What keeps a new hold for `purpose` from being taken.
    fn in_the_way(
        &self,
        purpose: &HoldPurpose,
        uses_at_once: Option<u64>,
        now: u64,
    ) -> Option<Held> {
        let why = match purpose {
            HoldPurpose::Unknown(_) => {
                return Some(Held::not(
                    Outcome::Refused,
                    "this purpose of a hold is not known",
                ));
            }
            HoldPurpose::Renew => self
                .held
                .iter()
                .find(|kept| kept.purpose == HoldPurpose::Renew)
                .map(|kept| being_renewed(kept, now)),
            HoldPurpose::Use => {
                let using = self
                    .held
                    .iter()
                    .filter(|kept| kept.purpose == HoldPurpose::Use);
                let count = u64::try_from(using.count()).unwrap_or(u64::MAX);
                uses_at_once
                    .filter(|most| count >= *most)
                    .map(|most| format!("{count} use it, and it is for {most} at once"))
            }
        };
        why.or_else(|| {
            (self.held.len() >= MOST_HOLDS).then(|| "too many hold it already".to_owned())
        })
        .map(|why| Held::not(Outcome::Waiting, why))
    }
}

/// What a holder is told whose time ran out, whatever it asks.
const ENDED: &str = "the hold named has ended: read the item again before taking another";

impl Kept {
    /// How many milliseconds it has left.
    fn left(&self, now: u64) -> u64 {
        self.until.saturating_sub(now).min(self.lasts)
    }
}

fn being_renewed(kept: &Kept, now: u64) -> String {
    format!(
        "it is being renewed by {:?}, for {} more seconds at most",
        kept.name,
        seconds(kept.left(now))
    )
}

/// Whole seconds in `ms`, rounded up.
fn seconds(ms: u64) -> u64 {
    ms.div_ceil(1000)
}

fn taken(hold: Secret<String>, lasts: u64) -> Held {
    Held {
        hold: Some(hold),
        ends_in: Some(seconds(lasts)),
        ..Held::done()
    }
}

/// How long the hold `request` asks for lasts, in milliseconds.
fn lasts(request: &Holding, purpose: &HoldPurpose) -> u64 {
    request
        .seconds
        .unwrap_or_else(|| purpose.seconds())
        .clamp(1, MOST_SECONDS)
        * 1000
}

fn named(request: &Holding) -> Result<&Secret<String>, ProviderError> {
    request
        .hold
        .as_ref()
        .ok_or_else(|| bad_value("extending or releasing names the hold"))
}

/// The name a holder is shown by: one line, and not a long one.
fn name_of(request: &Holding) -> String {
    let given = request.holder.as_deref().unwrap_or(&request.caller.who);
    given
        .chars()
        .filter(|letter| !letter.is_control())
        .take(LONGEST_NAME)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: u64 = 1_800_000_000_000;

    struct Item {
        holds: Holds,
        most: Option<u64>,
        made: u32,
    }

    impl Item {
        fn new(most: Option<u64>) -> Self {
            Self {
                holds: Holds::default(),
                most,
                made: 0,
            }
        }

        fn ask(&mut self, request: Holding, after: u64) -> Held {
            let made = &mut self.made;
            self.holds
                .apply(&request, self.most, START + after * 1000, || {
                    *made += 1;
                    Ok(format!("marker-{made}"))
                })
                .expect("answers")
        }

        fn take(&mut self, purpose: HoldPurpose, who: &str, after: u64) -> Held {
            let mut request = Holding::new("item", HoldAct::Take, purpose);
            request.holder = Some(who.to_owned());
            request.seconds = Some(10);
            self.ask(request, after)
        }

        fn on(&mut self, act: HoldAct, held: &Held, after: u64) -> Held {
            let hold = held.hold.clone().expect("a hold");
            let mut request = Holding::new("item", act, HoldPurpose::Use).naming(hold);
            request.seconds = Some(10);
            self.ask(request, after)
        }

        fn written(&self, held: Option<&Held>, after: u64) -> Option<Outcome> {
            let hold = held.and_then(|held| held.hold.as_ref());
            self.holds
                .keeps_from_writing(hold, START + after * 1000)
                .map(|(outcome, _)| outcome)
        }
    }

    #[test]
    fn one_renews_at_a_time_while_others_use_it_and_the_next_is_told_who() {
        let mut item = Item::new(None);
        let using = item.take(HoldPurpose::Use, "a session", 0);
        let first = item.take(HoldPurpose::Renew, "desk", 0);
        assert!(first.outcome.is_done(), "users are not waited for");
        let second = item.take(HoldPurpose::Renew, "laptop", 4);
        assert_eq!(second.outcome, Outcome::Waiting);
        assert!(second.hold.is_none());
        let why = second.why.expect("a why");
        assert!(why.contains("desk") && why.contains(" 6 "), "{why}");
        assert_eq!(second.holders.len(), 2);

        assert_eq!(item.written(None, 4), Some(Outcome::Waiting));
        assert_eq!(item.written(Some(&using), 4), Some(Outcome::Waiting));
        assert_eq!(item.written(Some(&first), 4), None);
        assert!(item.on(HoldAct::Release, &first, 5).outcome.is_done());
        assert_eq!(item.written(None, 5), None);
        assert!(item.take(HoldPurpose::Renew, "laptop", 5).outcome.is_done());
    }

    #[test]
    fn a_holder_that_slept_past_the_end_is_told_and_not_given_the_hold_back() {
        let mut item = Item::new(None);
        let slept = item.take(HoldPurpose::Renew, "desk", 0);
        assert_eq!(item.written(Some(&slept), 9), None);
        // Nobody else took it meanwhile, and it is gone all the same.
        assert_eq!(item.written(Some(&slept), 10), Some(Outcome::Conflict));
        assert_eq!(
            item.on(HoldAct::Extend, &slept, 11).outcome,
            Outcome::Conflict
        );
        let next = item.take(HoldPurpose::Renew, "laptop", 12);
        assert!(next.outcome.is_done());
        assert_eq!(item.written(Some(&slept), 13), Some(Outcome::Conflict));
        assert!(item.on(HoldAct::Release, &slept, 13).outcome.is_done());
        assert_eq!(item.written(Some(&next), 13), None, "another's hold stays");
    }

    #[test]
    fn extending_counts_from_now_and_a_clock_set_back_does_not_lengthen_a_hold() {
        let mut item = Item::new(None);
        let held = item.take(HoldPurpose::Renew, "desk", 1000);
        assert_eq!(item.on(HoldAct::Extend, &held, 1008).ends_in, Some(10));
        assert_eq!(item.written(Some(&held), 1017), None);
        assert_eq!(item.holds.holders(START)[0].ends_in, 10);
    }

    #[test]
    fn as_many_use_it_as_it_says_and_the_next_learns_who_they_are() {
        let mut item = Item::new(Some(2));
        let first = item.take(HoldPurpose::Use, "one", 0);
        item.take(HoldPurpose::Use, "two", 0);
        let third = item.take(HoldPurpose::Use, "three", 1);
        assert_eq!(third.outcome, Outcome::Waiting);
        assert_eq!(third.uses_at_once, Some(2));
        let names: Vec<_> = third
            .holders
            .iter()
            .map(|holder| (holder.name.as_str(), holder.ends_in))
            .collect();
        assert_eq!(names, [("one", 9), ("two", 9)]);
        item.on(HoldAct::Release, &first, 1);
        assert!(item.take(HoldPurpose::Use, "three", 1).outcome.is_done());
    }

    #[test]
    fn a_person_frees_anothers_hold_by_its_id_which_is_not_the_hold() {
        let mut item = Item::new(None);
        let held = item.take(HoldPurpose::Renew, "desk", 0);
        let id = held.holders[0].id.clone();
        assert_ne!(Some(&id), held.hold.as_ref().map(Secret::expose));
        let mut free = Holding::new("item", HoldAct::Free, HoldPurpose::Renew);
        assert!(
            item.holds
                .apply(&free, None, START, || Ok(String::new()))
                .is_err()
        );
        free.id = Some(id);
        assert!(item.ask(free, 1).holders.is_empty());
        assert_eq!(item.written(Some(&held), 1), Some(Outcome::Conflict));
    }

    #[test]
    fn what_is_printed_and_what_is_told_of_others_holds_no_hold() {
        let mut item = Item::new(None);
        let held = item.take(HoldPurpose::Renew, "desk\nroom", 0);
        assert_eq!(held.holders[0].name, "deskroom");
        let printed = format!("{:?}{held:?}", item.holds);
        assert!(!printed.contains("marker-1"), "{printed}");
        let other = item.ask(Holding::new("item", HoldAct::See, HoldPurpose::Use), 1);
        assert!(other.hold.is_none());
        assert_eq!(other.holders.len(), 1);
    }

    #[test]
    fn a_word_that_is_not_known_holds_nothing() {
        let mut item = Item::new(None);
        for request in [
            Holding::new(
                "item",
                HoldAct::Unknown("steal".to_owned()),
                HoldPurpose::Use,
            ),
            Holding::new(
                "item",
                HoldAct::Take,
                HoldPurpose::Unknown("own".to_owned()),
            ),
        ] {
            assert_eq!(item.ask(request, 0).outcome, Outcome::Refused);
        }
        assert!(item.holds.is_empty(START));
    }
}
