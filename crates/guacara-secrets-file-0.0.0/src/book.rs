//! What the file holds once it is open: the items, as one Guatiao value in its wire encoding, and the rules that act
//! on them, as plain Rust with no kind in sight.

use alloc::collections::BTreeMap;
use core::convert::Infallible;
use core::ops::Bound;
use web_time::{SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use guacara_api::error::internal;
use guacara_api::guatiao::library::ProviderError;
use guacara_api::guatiao::value::wire;
use guacara_api::guatiao::{Alloc, FromValue, Secret, ToValue};
use guacara_api::kept::{KeptItem, check_write, remove_conflict, write_conflict};
use guacara_api::{
    Held, Holding, Holds, Listed, Listing, Looked, Outcome, Placed, Placing, Read, Reading,
    Removing, VaultInfo, Writing, Written,
};
use zeroize::Zeroizing;

/// Everything the file holds.
#[derive(ToValue, FromValue, Clone, Default)]
#[map(default, crate = ::guacara_api::guatiao)]
pub(crate) struct Book {
    /// The last revision handed out: one counter for the whole file, so a removed item that is written again never
    /// repeats a revision, and a revision says nothing of the value.
    revisions: u64,
    /// How many ids were made, so no two are alike.
    made: u64,
    /// The items by id.
    items: BTreeMap<String, KeptItem>,
    /// Who holds an item now, by its id.
    holds: BTreeMap<String, Holds>,
    /// What this vault is called wherever the file is copied or moved to: random, made at the first save and never changed.
    vault: String,
    /// What this content is called: random, another at every save, so two copies that were changed apart never look alike as
    /// their counters may.
    content: String,
    /// When it was last saved, in seconds since 1970 UTC; 0 when that is not known.
    saved_at: u64,
}

/// What a change to the book answers, and what of the book changed.
pub(crate) struct Changed<T> {
    pub answer: T,
    pub what: What,
}

/// What is to be saved.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum What {
    /// Nothing.
    Nothing,
    /// Who holds an item: the content is the same.
    Holds,
    /// The items.
    Items,
}

impl Book {
    /// The book `bytes` hold: an empty payload is an empty book.
    ///
    /// # Errors
    ///
    /// A fault when the bytes are not a book.
    pub(crate) fn decode(bytes: &[u8]) -> Result<Self, ProviderError> {
        if bytes.is_empty() {
            return Ok(Self::default());
        }
        let value = wire::decode_in(Alloc::wiping(), bytes)
            .map_err(|_| internal("the file holds no items this provider reads"))?;
        Self::from_value(&value)
            .map_err(|_| internal("the file holds no items this provider reads"))
    }

    /// The book in Guatiao's wire encoding, built in wiped memory into a buffer sized once, so no earlier block of it
    /// is left behind.
    ///
    /// # Errors
    ///
    /// A fault when it cannot be encoded.
    pub(crate) fn encode(&self) -> Result<Zeroizing<Vec<u8>>, ProviderError> {
        let value = self
            .to_value_in(Alloc::wiping())
            .map_err(|_| internal("the items could not be encoded"))?;
        wire::to_bytes_exact(&value)
            .map(Zeroizing::new)
            .map_err(|_| internal("the items could not be encoded"))
    }

    /// Marks this content as a new one, about to be saved.
    ///
    /// # Errors
    ///
    /// A fault when the system gives no random numbers.
    pub(crate) fn mark(&mut self) -> Result<(), ProviderError> {
        if self.vault.is_empty() {
            self.vault = random_mark()?;
        }
        self.content = random_mark()?;
        self.saved_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        Ok(())
    }

    /// What `vault` says beyond how it stands: which vault this is, which content, and when it was saved.
    pub(crate) fn told(&self, mut vault: VaultInfo) -> VaultInfo {
        let some = |mark: &String| (!mark.is_empty()).then(|| mark.clone());
        vault.id = some(&self.vault);
        vault.revision = some(&self.content);
        vault.changed_at = (self.saved_at > 0).then_some(self.saved_at);
        vault
    }

    /// What `request` asks for, or why it cannot be had.
    pub(crate) fn read(&self, request: &Reading) -> Read {
        let Some(item) = self.items.get(&request.item) else {
            return Read::not(Outcome::Missing, "no such item");
        };
        if request.lease.is_some() {
            return Read::not(Outcome::Refused, "this provider lends nothing");
        }
        item.read(request)
    }

    /// A page of what it holds.
    pub(crate) fn list(&self, request: &Listing) -> Listed {
        let start = match &request.after {
            Some(after) => Bound::Excluded(after.as_str()),
            None => Bound::Unbounded,
        };
        let items = self.items.range::<str, _>((start, Bound::Unbounded));
        let Ok(page) =
            Listed::page::<Infallible>(request, items.map(|(id, item)| Ok(item.info(id))));
        page
    }

    /// The folders its items sit in, beneath the one asked, each writable.
    pub(crate) fn places(&self, request: &Placing) -> Placed {
        let items = self.items.values().map(|item| item.places.as_slice());
        Placed::gathered(request, items, [], true)
    }

    /// One item as it stands.
    pub(crate) fn look(&self, id: &str) -> Looked {
        match self.items.get(id) {
            Some(item) => Looked::of(item.info(id)),
            None => Looked::not(Outcome::Missing, "no such item"),
        }
    }

    /// Keeps what `request` names.
    ///
    /// # Errors
    ///
    /// A bad value for an empty item id, a field with no name, or options, which it does not take.
    pub(crate) fn write(&mut self, request: &Writing) -> Result<Changed<Written>, ProviderError> {
        check_write(request)?;
        let id = match &request.item {
            Some(id) => id.clone(),
            None => self.fresh_id(),
        };
        let current = self.items.get(&id).map(|item| item.revision);
        if let Some(kept_back) = self.held_back(&id, request.hold.as_ref()) {
            return Ok(unchanged(kept_back));
        }
        if let Some(conflict) = write_conflict(request, current) {
            return Ok(unchanged(conflict));
        }
        self.revisions += 1;
        let revision = self.revisions;
        self.items
            .entry(id.clone())
            .or_insert_with(|| KeptItem::new(revision))
            .apply(request, revision);
        Ok(Changed {
            answer: Written::done(Some(id), Some(revision.to_string())),
            what: What::Items,
        })
    }

    /// Removes the item `request` names.
    pub(crate) fn remove(&mut self, request: &Removing) -> Changed<Written> {
        let Some(item) = self.items.get(&request.item) else {
            return unchanged(Written::not(Outcome::Missing, "no such item", None));
        };
        if let Some(kept_back) = self.held_back(&request.item, request.hold.as_ref()) {
            return unchanged(kept_back);
        }
        if let Some(conflict) = remove_conflict(request, item.revision) {
            return unchanged(conflict);
        }
        self.items.remove(&request.item);
        self.holds.remove(&request.item);
        Changed {
            answer: Written::done(Some(request.item.clone()), None),
            what: What::Items,
        }
    }

    /// Why the item `id` is not written or removed under `hold`, or under none.
    fn held_back(&self, id: &str, hold: Option<&Secret<String>>) -> Option<Written> {
        let nothing = Holds::default();
        let (outcome, why) = self
            .holds
            .get(id)
            .unwrap_or(&nothing)
            .keeps_from_writing(hold, now_ms())?;
        let revision = self.items.get(id).map(|item| item.revision.to_string());
        Some(Written::not(outcome, why, revision))
    }

    /// Does what `request` asks with the holds on an item.
    ///
    /// # Errors
    ///
    /// A bad value for a request that lacks what its act needs; a fault when the system gives no random numbers.
    pub(crate) fn hold(&mut self, request: &Holding) -> Result<Changed<Held>, ProviderError> {
        let Some(item) = self.items.get(&request.item) else {
            return Ok(unchanged(Held::not(Outcome::Missing, "no such item")));
        };
        let now = now_ms();
        self.holds.retain(|_, holds| !holds.is_empty(now));
        let holds = self.holds.entry(request.item.clone()).or_default();
        let held = holds.apply(request, item.uses_at_once(), now, random_mark)?;
        let what = if Holds::changed(&request.act, &held) {
            What::Holds
        } else {
            What::Nothing
        };
        if holds.is_empty(now) {
            self.holds.remove(&request.item);
        }
        Ok(Changed { answer: held, what })
    }

    /// An id no item has.
    fn fresh_id(&mut self) -> String {
        loop {
            self.made += 1;
            let id = format!("item-{}", self.made);
            if !self.items.contains_key(&id) {
                return id;
            }
        }
    }
}

/// 128 random bits as text.
fn random_mark() -> Result<String, ProviderError> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| internal("the system gives no random numbers"))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

fn unchanged<T>(answer: T) -> Changed<T> {
    Changed {
        answer,
        what: What::Nothing,
    }
}

/// Milliseconds since 1970.
fn now_ms() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |since| {
        u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
    })
}
