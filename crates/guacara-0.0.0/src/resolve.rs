//! The operations: each takes the caller, finds or builds the instance, unlocks it when it answers locked, and
//! answers the provider's own model.

use guacara_api::guatiao::library::ProviderError;
use guacara_api::{
    Acted, Acting, Answer, Caller, Field, Held, Listed, Listing, Lock, Locking, Looked, Looking,
    Outcome, Placed, Placing, Read, Reading, Reference, Removing, SecretProvider, Signed, Stating,
    Unlocked, Unlocking, Watched, Writing, Written,
};

use crate::cache::{Key, Lookup};
use crate::error::Error;
use crate::guacara::Guacara;

/// The field a reference names in an answer that is done, or the item's main field when it names none.
///
/// # Errors
///
/// [`Error::NoField`] naming the instance, item and field when the provider answered done and the field is not
/// in the answer: an empty value is never handed back for a field that is not there.
pub fn field_of<'a>(read: &'a Read, reference: &Reference) -> Result<&'a Field, Error> {
    let found = match reference.field() {
        Some(name) => read.fields.iter().find(|field| field.name == name),
        None => read.fields.first(),
    };
    found.ok_or_else(|| Error::NoField {
        instance: reference.instance().to_owned(),
        item: reference.item().to_owned(),
        field: reference.field().map(str::to_owned),
    })
}

/// An answer that says how it ended and whether a person is needed.
pub(crate) trait Reply {
    fn outcome(&self) -> &Outcome;
    fn stay(&mut self, outcome: Outcome, why: Option<String>, needs_person: bool);
}

macro_rules! reply {
    ($($model:ty),+) => {$(
        impl Reply for $model {
            fn outcome(&self) -> &Outcome { &self.outcome }
            fn stay(&mut self, outcome: Outcome, why: Option<String>, needs_person: bool) {
                self.outcome = outcome;
                self.why = why;
                self.needs_person = needs_person;
            }
        }
    )+};
}
reply!(
    Read, Listed, Looked, Placed, Written, Acted, Signed, Held, Watched
);

type Provider<'a> = &'a dyn SecretProvider;

impl Guacara {
    /// Reads what a reference names: its field, or the item's main field when it names none.
    ///
    /// A locked instance is unlocked through its `unlock_with` secret when it has one, else through the asker for
    /// an attended caller, else answered `Locked` with `needs_person`. The answer holds only the field asked for.
    ///
    /// # Errors
    ///
    /// [`Error::UnknownInstance`] and the other errors of building the instance; [`Error::NoField`] when the
    /// answer is done and does not hold the field.
    pub fn resolve(&self, reference: &Reference, caller: &Caller) -> Result<Read, Error> {
        self.resolve_in(reference, caller, &mut Vec::new())
    }

    pub(crate) fn resolve_in(
        &self,
        reference: &Reference,
        caller: &Caller,
        stack: &mut Vec<String>,
    ) -> Result<Read, Error> {
        let mut reading = Reading::default();
        reference.item().clone_into(&mut reading.item);
        reading.fields = reference.field().map(str::to_owned).into_iter().collect();
        reading.caller = caller.clone();
        let read = self.read_in(reference.instance(), reading, stack, true)?;
        if read.outcome.is_done() {
            field_of(&read, reference)?;
        }
        Ok(read)
    }

    /// Reads what `reference` names without the cache: for the key that opens the cache's offline copy, which is
    /// never kept in it.
    #[cfg(feature = "cache-file")]
    pub(crate) fn resolve_uncached(
        &self,
        reference: &Reference,
        caller: &Caller,
    ) -> Result<Read, Error> {
        let mut reading = Reading::default();
        reference.item().clone_into(&mut reading.item);
        reading.fields = reference.field().map(str::to_owned).into_iter().collect();
        reading.caller = caller.clone();
        self.read_in(reference.instance(), reading, &mut Vec::new(), false)
    }

    /// Reads fields of one item (the main field when none are named).
    ///
    /// A read of at most one field, with no lease and no `unless_revision`, goes through the cache when the
    /// settings turn it on; a read under a lease is never kept.
    ///
    /// # Errors
    ///
    /// The errors of building the instance, and a provider's fault.
    pub fn read(&self, instance: &str, reading: Reading) -> Result<Read, Error> {
        self.read_in(instance, reading, &mut Vec::new(), true)
    }

    pub(crate) fn read_in(
        &self,
        instance: &str,
        mut reading: Reading,
        stack: &mut Vec<String>,
        cached: bool,
    ) -> Result<Read, Error> {
        let caller = reading.caller.clone();
        let key = (cached
            && self.cache_settings.enabled
            && reading.lease.is_none()
            && reading.unless_revision.is_none()
            && reading.fields.len() <= 1)
            .then(|| Key {
                instance: instance.to_owned(),
                item: reading.item.clone(),
                field: reading.fields.first().cloned(),
            });
        let mut due = false;
        if let Some(key) = &key {
            self.cache_open_first(&caller);
            match self.cache.lookup(key, &self.cache_settings, self.now()) {
                Lookup::Fresh(read) => {
                    tracing::debug!(instance, "answered from the cache");
                    return Ok(read);
                }
                Lookup::Due(revision) => {
                    due = true;
                    reading.unless_revision = revision;
                }
                Lookup::Miss => {}
            }
        }
        let asked = reading.clone();
        let read = self.guarded_or(
            instance,
            &caller,
            stack,
            |provider, host| {
                let answer = provider.read(asked.clone(), host)?;
                Read::from_answer(&answer)
            },
            || self.shared(|share| share.read(instance, &asked)),
        )?;
        let Some(key) = key else {
            return Ok(read);
        };
        let now = self.now();
        if read.outcome.is_done() {
            if read.lease.is_some() {
                self.cache.forget(&key, now);
                return Ok(read);
            }
            if due
                && read.unchanged
                && let Some(kept) = self.cache.renew(&key, &read, &self.cache_settings, now)
            {
                self.drop_if_gone(instance);
                return Ok(kept);
            }
            self.cache.store(key, &read, &self.cache_settings, now);
            self.drop_if_gone(instance);
        } else if read.outcome == Outcome::Unreachable
            && due
            && self.cache_settings.serve_when_unreachable
            && let Some(kept) = self.cache.kept(&key, now)
        {
            tracing::debug!(instance, "provider unreachable; answered from the cache");
            return Ok(kept);
        } else {
            self.cache.forget(&key, now);
        }
        Ok(read)
    }

    /// The items an instance holds, a page at a time: what each is, never a value.
    ///
    /// # Errors
    ///
    /// The errors of building the instance; a fault, `unsupported` when the provider does not list.
    pub fn list(&self, instance: &str, listing: Listing) -> Result<Listed, Error> {
        let caller = listing.caller.clone();
        #[cfg(feature = "share")]
        if crate::share::goes_on(&listing) {
            return Ok(self
                .shared(|share| share.list(instance, &listing))
                .unwrap_or_else(|| {
                    let mut ended = Listed::of(Vec::new(), None);
                    let why = "the app no longer answers: list again from the start";
                    ended.stay(Outcome::Unavailable, Some(why.to_owned()), false);
                    ended
                }));
        }
        self.guarded_or(
            instance,
            &caller,
            &mut Vec::new(),
            |provider, host| provider.list(listing.clone(), host),
            || self.shared(|share| share.list(instance, &listing)),
        )
    }

    /// One item as it stands, by its id, without any value.
    ///
    /// # Errors
    ///
    /// As [`Guacara::list`].
    pub fn look(&self, instance: &str, looking: Looking) -> Result<Looked, Error> {
        let caller = looking.caller.clone();
        self.guarded_or(
            instance,
            &caller,
            &mut Vec::new(),
            |provider, host| provider.look(looking.clone(), host),
            || self.shared(|share| share.look(instance, &looking)),
        )
    }

    /// The item whose id is exactly `item`, for a caller about to decide something by that id: a grant, a confirmation,
    /// a refusal. An item the provider found by anything else is answered `Missing`, and the log says under which id it
    /// is stored. An instance that does not look at items is searched through its listing.
    ///
    /// # Errors
    ///
    /// As [`Guacara::list`]; `unsupported` when the provider neither looks nor lists.
    pub fn find(&self, instance: &str, item: &str, caller: &Caller) -> Result<Looked, Error> {
        /// The most items looked through.
        const MOST: usize = 10_000;
        let missing = |why: &str| Ok(Looked::not(Outcome::Missing, why));
        let mut looking = Looking::default();
        item.clone_into(&mut looking.item);
        looking.caller = caller.clone();
        match self.look(instance, looking) {
            Err(Error::Fault {
                unsupported: true, ..
            }) => {}
            looked => {
                let looked = looked?;
                return match &looked.item {
                    Some(found) if looked.outcome.is_done() && !found.has_id(item) => {
                        tracing::warn!(
                            instance,
                            asked = item,
                            stored = found.id,
                            "not used: the id it is configured or asked for by does not match the stored one"
                        );
                        missing("no item has exactly that id: write it as it is stored")
                    }
                    None if looked.outcome.is_done() => missing("no such item"),
                    _ => Ok(looked),
                };
            }
        }
        let mut listing = Listing::default();
        listing.caller = caller.clone();
        let mut seen = 0;
        loop {
            let listed = self.list(instance, listing.clone())?;
            if !listed.outcome.is_done() {
                let mut looked = Looked::not(listed.outcome, listed.why.unwrap_or_default());
                looked.needs_person = listed.needs_person;
                return Ok(looked);
            }
            seen += listed.items.len();
            if let Some(found) = listed.items.into_iter().find(|held| held.has_id(item)) {
                return Ok(Looked::of(found));
            }
            if listed.next.is_none() || seen > MOST {
                return missing("no such item");
            }
            listing.after = listed.next;
        }
    }

    /// The places an instance keeps beneath `placing.under`: folders, collections and what else the provider has,
    /// each with what is directly in it. Never kept in the cache.
    ///
    /// # Errors
    ///
    /// As [`Guacara::list`]; `unsupported` when the provider keeps no places.
    pub fn places(&self, instance: &str, placing: Placing) -> Result<Placed, Error> {
        let caller = placing.caller.clone();
        self.guarded(instance, &caller, &mut Vec::new(), |provider, host| {
            provider.places(placing.clone(), host)
        })
    }

    /// Keeps fields of one item. What the cache held of the item is dropped.
    ///
    /// # Errors
    ///
    /// As [`Guacara::list`].
    pub fn write(&self, instance: &str, writing: Writing) -> Result<Written, Error> {
        let caller = writing.caller.clone();
        let item = writing.item.clone();
        let written = self.guarded(instance, &caller, &mut Vec::new(), |provider, host| {
            let answer = provider.write(writing.clone(), host)?;
            Written::from_answer(&answer)
        })?;
        for name in item.iter().chain(written.item.iter()) {
            self.cache.forget_item(instance, name, self.now());
        }
        if written.outcome.is_done() {
            self.changes.add();
        }
        Ok(written)
    }

    /// Removes one item. What the cache held of it is dropped.
    ///
    /// # Errors
    ///
    /// As [`Guacara::list`].
    pub fn remove(&self, instance: &str, removing: Removing) -> Result<Written, Error> {
        let caller = removing.caller.clone();
        let item = removing.item.clone();
        let written = self.guarded(instance, &caller, &mut Vec::new(), |provider, host| {
            provider.remove(removing.clone(), host)
        })?;
        self.cache.forget_item(instance, &item, self.now());
        if written.outcome.is_done() {
            self.changes.add();
        }
        Ok(written)
    }

    /// Does an action: of an item, or with no item of the instance itself.
    ///
    /// # Errors
    ///
    /// As [`Guacara::list`].
    pub fn act(&self, instance: &str, acting: Acting, caller: &Caller) -> Result<Acted, Error> {
        let item = acting.item.clone();
        let acted = self.guarded(instance, caller, &mut Vec::new(), |provider, host| {
            let answer = provider.act(acting.clone(), host)?;
            Acted::from_answer(&answer)
        })?;
        if let Some(item) = item {
            self.cache.forget_item(instance, &item, self.now());
        }
        Ok(acted)
    }

    /// Whether an instance can be read now, asked without changing anything.
    ///
    /// # Errors
    ///
    /// The errors of building the instance, and a provider's fault.
    pub fn state(&self, instance: &str, caller: &Caller) -> Result<Lock, Error> {
        let provider = self.provider(instance, caller, &mut Vec::new())?;
        provider
            .state(Stating::new(caller.clone()), &self.lent(instance, caller))
            .map_err(|error| Error::fault(instance, &error))
    }

    /// Unlocks an instance with what the caller holds, as the provider takes it. For the secret an instance's
    /// `unlock_with` names, or a person's, a locked answer does this by itself. With nothing given, a window the system
    /// shows is waited for where the host said so ([`Builder::waits_for_window`](crate::Builder::waits_for_window)).
    ///
    /// # Errors
    ///
    /// The errors of building the instance, and a provider's fault.
    pub fn unlock(&self, instance: &str, unlocking: Unlocking) -> Result<Unlocked, Error> {
        let caller = unlocking.caller.clone();
        let gave_nothing = unlocking.secret.is_none() && unlocking.input.is_none();
        let provider = self.provider(instance, &caller, &mut Vec::new())?;
        // Somebody unlocks it: what `unlock_with` gives may be tried again.
        *self.instances[instance].refused() = None;
        let answer = provider
            .unlock(unlocking, &self.lent(instance, &caller))
            .map_err(|error| Error::fault(instance, &error))?;
        let unlocked =
            Unlocked::from_answer(&answer).map_err(|error| Error::fault(instance, &error))?;
        if gave_nothing
            && unlocked.outcome == Outcome::Waiting
            && let Some(lock) = self.window_opened(instance, &*provider, &caller)?
        {
            return Ok(Unlocked::done(lock));
        }
        Ok(unlocked)
    }

    /// Locks an instance, forgetting what unlocked it, and drops everything the cache holds of it.
    ///
    /// # Errors
    ///
    /// The errors of building the instance, and a provider's fault (`unsupported` for one that cannot be locked).
    pub fn lock(&self, instance: &str, caller: &Caller) -> Result<Lock, Error> {
        let provider = self.provider(instance, caller, &mut Vec::new())?;
        let result = provider.lock(Locking::new(caller.clone()), &self.lent(instance, caller));
        self.cache.forget_instance(instance, self.now());
        result.map_err(|error| Error::fault(instance, &error))
    }

    /// Runs `call`; when the instance answers locked, opens it as far as the caller allows and runs `call` once
    /// more. The answer that comes back says whether a person is needed: the library's word, whatever the provider
    /// said.
    pub(crate) fn guarded<T: Reply>(
        &self,
        instance: &str,
        caller: &Caller,
        stack: &mut Vec<String>,
        call: impl Fn(Provider<'_>, &dyn guacara_api::Host) -> Result<T, ProviderError>,
    ) -> Result<T, Error> {
        self.guarded_or(instance, caller, stack, call, || None)
    }

    /// What `ask` has of the desktop app, where this handle asks it.
    fn shared<T>(&self, ask: impl FnOnce(&crate::share::Share) -> Option<T>) -> Option<T> {
        ask(self.share.as_deref()?)
    }

    /// The same as [`Self::guarded`], with what `shared` answers for a locked instance in place of opening it.
    fn guarded_or<T: Reply>(
        &self,
        instance: &str,
        caller: &Caller,
        stack: &mut Vec<String>,
        call: impl Fn(Provider<'_>, &dyn guacara_api::Host) -> Result<T, ProviderError>,
        shared: impl FnOnce() -> Option<T>,
    ) -> Result<T, Error> {
        let provider = self.provider(instance, caller, stack)?;
        let host = self.lent(instance, caller);
        let run = || call(&*provider, &host).map_err(|error| Error::fault(instance, &error));
        let mut answer = run()?;
        if *answer.outcome() != Outcome::Locked {
            return Ok(answer);
        }
        self.cache.forget_instance(instance, self.now());
        if let Some(answer) = shared() {
            tracing::debug!(instance, "answered by the app, where it is open");
            return Ok(answer);
        }
        match self.open(instance, &*provider, caller, stack)? {
            crate::unlock::Opened::Yes => {
                tracing::debug!(instance, "unlocked; asking again");
                run()
            }
            crate::unlock::Opened::No {
                outcome,
                why,
                needs_person,
            } => {
                answer.stay(outcome, why, needs_person);
                Ok(answer)
            }
        }
    }
}
