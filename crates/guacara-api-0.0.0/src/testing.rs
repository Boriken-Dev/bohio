//! What every provider of secrets passes: hosts that run no program, and the contract written as functions.
//!
//! Each function of [`suite`] takes the provider as a `&dyn SecretProvider` and a [`Setup`] saying what the
//! provider under test is, and panics when the contract is broken. A provider that can do a thing is asked to do
//! it; one that cannot is asked, and must answer unsupported. [`suite::run_all`] runs them in order against one
//! provider, which each leaves unlocked and holding nothing the suite made.
//!
//! A panic message names the step and never a value.

use alloc::string::{String, ToString};
use alloc::sync::Arc;

use guatiao::library::ProviderError;
use guatiao::{Secret, Value};

use crate::answer::Answer;
use crate::error::unsupported;
use crate::kinds::Host;
use crate::model::{Fetch, Fetched, Header, Ran, Run};

/// A [`Host`] that runs no program and offers no network: every `run` and `fetch` answers unsupported.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoHost;

impl Host for NoHost {
    fn run(&self, run: Run) -> Result<Value, ProviderError> {
        let _ = run;
        Err(unsupported("this host runs no program"))
    }
}

/// What [`NoisyHost`]'s program writes on its error stream, and what its server answers: a secret no answer may quote.
pub const PROGRAM_SECRET: &str = "guacara-suite-program-secret-7c2e41";

/// A [`Host`] whose every program fails and writes [`PROGRAM_SECRET`] on its error stream, and whose every server
/// answers `400` with [`PROGRAM_SECRET`] in a header and in each word of a JSON error a server might explain itself
/// with.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoisyHost;

impl Host for NoisyHost {
    fn run(&self, run: Run) -> Result<Value, ProviderError> {
        let _ = run;
        Ran {
            status: Some(1),
            output: Secret::default(),
            error: Secret::new(PROGRAM_SECRET.to_string()),
        }
        .to_answer()
    }

    fn fetch(&self, fetch: Fetch) -> Result<Value, ProviderError> {
        let _ = fetch;
        let body = alloc::format!(
            "{{\"error\":\"{PROGRAM_SECRET}\",\"error_description\":\"{PROGRAM_SECRET}\",\
             \"message\":\"{PROGRAM_SECRET}\",\"ErrorModel\":{{\"Message\":\"{PROGRAM_SECRET}\"}}}}"
        );
        let mut fetched = Fetched::new(400, body.as_bytes());
        fetched.headers = alloc::vec![
            Header::new("Content-Type", "application/json"),
            Header::new("X-Detail", PROGRAM_SECRET),
        ];
        fetched.to_answer()
    }
}

/// A [`Host`] the suite lends a provider, shared. Two are equal when they are the same host.
#[derive(Clone)]
pub struct SharedHost(pub Arc<dyn Host>);

impl core::fmt::Debug for SharedHost {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("SharedHost")
    }
}

impl PartialEq for SharedHost {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// What the provider under test is, beyond what its `describe` says.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Setup {
    /// The host the suite lends the provider on every call but the one that checks no answer quotes a program: absent
    /// is [`NoHost`]. A provider driven through programs or a server names the stand-in it reaches them through.
    pub host: Option<SharedHost>,
    /// Whether the system opens it, with its own window, and no secret does: `unlock` with no secret asks the system,
    /// and `lock` may be unsupported. Replaces `password` for what the suite asks of a locked provider.
    pub unlocks_without_secret: bool,
    /// What unlocks it, for a provider that starts locked; absent for one that is not locked when built.
    pub password: Option<String>,
    /// An item it holds that can be checked out, for a provider that says it can act on items: its first action
    /// leases it, and the action it then offers gives it back.
    pub lendable: Option<String>,
    /// Whether a check out is exclusive: while one is held the item's status changes and no other caller can check
    /// it out. When false, many leases of one item are held at once and the status does not change.
    pub exclusive_leases: bool,
    /// An action of the provider itself, with the input it takes, that is safe to run and leaves it as it is.
    pub provider_action: Option<(String, Option<Value>)>,
    /// Whether its items sit in places and `places` answers: what `describe` must say in `can_place`.
    pub places: bool,
    /// Whether a write says where an item sits: what `describe` must say in `can_write_places`.
    pub writes_places: bool,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            host: None,
            unlocks_without_secret: false,
            password: None,
            lendable: None,
            exclusive_leases: true,
            provider_action: None,
            places: false,
            writes_places: false,
        }
    }
}

impl Setup {
    /// A provider that is never locked and offers no actions; a check out, when it has one, is exclusive.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// This, saying whether a check out is exclusive (the default) or many leases of one item are held at once.
    #[must_use]
    pub fn with_exclusive_leases(mut self, exclusive: bool) -> Self {
        self.exclusive_leases = exclusive;
        self
    }

    /// This, lending the provider `host` in place of [`NoHost`] on every call the suite makes, except the one that
    /// checks no answer quotes a program, which always uses [`NoisyHost`].
    #[must_use]
    pub fn with_host(mut self, host: Arc<dyn Host>) -> Self {
        self.host = Some(SharedHost(host));
        self
    }

    /// This, for a provider whose lock is the system's: no secret opens it, and `unlock` with none asks the system to
    /// show its own window. The suite then holds it to this: unattended, `unlock` answers `Locked` with
    /// `needs_person`; attended, it answers `Waiting` (or done) at once, and a locked provider says it takes no secret.
    #[must_use]
    pub fn with_unlock_without_secret(mut self) -> Self {
        self.unlocks_without_secret = true;
        self
    }

    /// This, for a provider that starts locked and is unlocked by `password`.
    #[must_use]
    pub fn with_password(mut self, password: impl Into<String>) -> Self {
        self.password = Some(password.into());
        self
    }

    /// This, for a provider whose item `item` can be checked out.
    #[must_use]
    pub fn with_lendable(mut self, item: impl Into<String>) -> Self {
        self.lendable = Some(item.into());
        self
    }

    /// This, for a provider whose items sit in places, which a write may set when `writes` says so.
    #[must_use]
    pub fn with_places(mut self, writes: bool) -> Self {
        self.places = true;
        self.writes_places = writes;
        self
    }

    /// This, for a provider whose own action `name`, given `input`, is safe to run.
    #[must_use]
    pub fn with_provider_action(mut self, name: impl Into<String>, input: Option<Value>) -> Self {
        self.provider_action = Some((name.into(), input));
        self
    }
}

/// The library cargo built for the plugin crate `package`, as a test of a crate that names it as a dev-dependency
/// finds it.
///
/// Cargo keeps it in one of three places, by version: beside the test binary, in its `deps/`, or, where each
/// package's output has a directory of its own, in `build/<package>/<hash>/out/`. All of them are searched from the
/// test binary upwards and the newest file is taken, so no separate build step is needed.
///
/// # Panics
///
/// When no such library is found: the message says to build the workspace in this profile.
#[must_use]
pub fn plugin_library(package: &str) -> std::path::PathBuf {
    use std::path::PathBuf;

    let file = alloc::format!(
        "{}{}{}",
        std::env::consts::DLL_PREFIX,
        package.replace('-', "_"),
        std::env::consts::DLL_SUFFIX
    );
    let exe = std::env::current_exe().expect("the test binary");
    let mut found: alloc::vec::Vec<PathBuf> = alloc::vec::Vec::new();
    for dir in exe.ancestors().skip(1) {
        found.push(dir.join(&file));
        found.push(dir.join("deps").join(&file));
        let own = dir.join("build").join(package);
        for hash in std::fs::read_dir(own).into_iter().flatten().flatten() {
            found.push(hash.path().join("out").join(&file));
        }
    }
    found
        .into_iter()
        .filter(|path| path.is_file())
        .max_by_key(|path| {
            std::fs::metadata(path)
                .and_then(|meta| meta.modified())
                .ok()
        })
        .unwrap_or_else(|| {
            panic!(
                "the plugin library of {package} is not built: build the workspace in this profile"
            )
        })
}
/// The contract, as functions that panic when a provider breaks it.
pub mod suite {
    use alloc::format;
    use alloc::string::{String, ToString};
    use alloc::vec;
    use alloc::vec::Vec;

    use core::time::Duration;
    use std::sync::Barrier;
    use std::time::Instant;

    use alloc::sync::Arc;

    use guatiao::library::ProviderError;
    use guatiao::{Secret, Value};

    use super::{NoHost, NoisyHost, PROGRAM_SECRET, Setup};
    use crate::answer::Answer;
    use crate::error::is_unsupported;
    use crate::hold::{Held, HoldAct, HoldPurpose, Holding, Known, Watched, Watching};
    use crate::kinds::{Host, SecretProvider};
    use crate::model::{
        Acted, Acting, Caller, Field, ItemInfo, Listed, Listing, Lock, LockState, Locking, Looked,
        Looking, Outcome, PUBLIC_KEY, Place, Placed, Placing, ProviderInfo, Read, Reading,
        Removing, Signed, Signing, Stating, USERNAME, USES_AT_ONCE, Unlocked, Unlocking, Vaulted,
        Vaulting, Writing, Written,
    };

    /// The provider under test, lent the setup's host in place of whatever host a call passes: every helper of the
    /// suite passes [`NoHost`], and a provider that runs programs or talks to a server needs its own stand-in.
    struct Hosted<'a> {
        inner: &'a dyn SecretProvider,
        host: Arc<dyn Host>,
    }

    impl<'a> Hosted<'a> {
        fn new(inner: &'a dyn SecretProvider, setup: &Setup) -> Self {
            let host = setup
                .host
                .as_ref()
                .map_or_else(|| Arc::new(NoHost) as Arc<dyn Host>, |h| Arc::clone(&h.0));
            Self { inner, host }
        }
    }

    impl SecretProvider for Hosted<'_> {
        fn describe(&self) -> Result<ProviderInfo, ProviderError> {
            self.inner.describe()
        }
        fn read(&self, request: Reading, _: &dyn Host) -> Result<Value, ProviderError> {
            self.inner.read(request, &*self.host)
        }
        fn state(&self, request: Stating, _: &dyn Host) -> Result<Lock, ProviderError> {
            self.inner.state(request, &*self.host)
        }
        fn unlock(&self, request: Unlocking, _: &dyn Host) -> Result<Value, ProviderError> {
            self.inner.unlock(request, &*self.host)
        }
        fn lock(&self, request: Locking, _: &dyn Host) -> Result<Lock, ProviderError> {
            self.inner.lock(request, &*self.host)
        }
        fn list(&self, request: Listing, _: &dyn Host) -> Result<Listed, ProviderError> {
            self.inner.list(request, &*self.host)
        }
        fn look(&self, request: Looking, _: &dyn Host) -> Result<Looked, ProviderError> {
            self.inner.look(request, &*self.host)
        }
        fn write(&self, request: Writing, _: &dyn Host) -> Result<Value, ProviderError> {
            self.inner.write(request, &*self.host)
        }
        fn remove(&self, request: Removing, _: &dyn Host) -> Result<Written, ProviderError> {
            self.inner.remove(request, &*self.host)
        }
        fn act(&self, request: Acting, _: &dyn Host) -> Result<Value, ProviderError> {
            self.inner.act(request, &*self.host)
        }
        fn places(&self, request: Placing, _: &dyn Host) -> Result<Placed, ProviderError> {
            self.inner.places(request, &*self.host)
        }
        fn sign(&self, request: Signing, _: &dyn Host) -> Result<Signed, ProviderError> {
            self.inner.sign(request, &*self.host)
        }

        fn vaults(&self, request: Vaulting, _: &dyn Host) -> Result<Vaulted, ProviderError> {
            self.inner.vaults(request, &*self.host)
        }

        fn hold(&self, request: Holding, _: &dyn Host) -> Result<Value, ProviderError> {
            self.inner.hold(request, &*self.host)
        }

        fn watch(&self, request: Watching, _: &dyn Host) -> Result<Watched, ProviderError> {
            self.inner.watch(request, &*self.host)
        }
    }

    /// How long the suite waits for a person's window to be answered, and the most an attended `unlock` may take.
    const SYSTEM_WINDOW: Duration = Duration::from_secs(10);

    /// An item no provider holds.
    const NOBODY: &str = "guacara-suite/no-such-item";

    fn caller() -> Caller {
        Caller::new("guacara-suite")
    }

    fn state_with(provider: &dyn SecretProvider, host: &dyn Host) -> Result<Lock, ProviderError> {
        provider.state(Stating::new(caller()), host)
    }

    fn lock_with(provider: &dyn SecretProvider, host: &dyn Host) -> Result<Lock, ProviderError> {
        provider.lock(Locking::new(caller()), host)
    }

    /// Runs every function of the suite, in order.
    ///
    /// # Panics
    ///
    /// When the provider breaks the contract.
    pub fn run_all(provider: &dyn SecretProvider, setup: &Setup) {
        describe_is_stable(provider);
        if setup.unlocks_without_secret {
            // Only a provider still locked shows what asking the system does.
            a_locked_provider_answers_locked(provider, setup);
        }
        capability_flags_agree_with_the_slots(provider, setup);
        an_unknown_item_reads_as_missing(provider, setup);
        a_locked_provider_answers_locked(provider, setup);
        a_write_then_a_read_returns_the_fields(provider, setup);
        a_read_that_names_no_field_reads_the_main_field(provider, setup);
        the_main_field_is_never_a_seed_or_a_key(provider, setup);
        an_item_with_no_main_field_reads_no_field(provider, setup);
        a_new_item_with_no_id_is_named_by_the_provider(provider, setup);
        create_only_conflicts_when_the_item_is_there(provider, setup);
        hosts_are_left_replaced_or_cleared(provider, setup);
        an_encoded_field_comes_back_as_it_was_written(provider, setup);
        drop_takes_fields_away(provider, setup);
        a_stale_revision_conflicts_and_leaves_the_value(provider, setup);
        two_writers_at_once_leave_one_done_and_one_conflict(provider, setup);
        a_revision_is_never_a_digest_of_the_value(provider, setup);
        unchanged_answers_when_the_item_is_at_the_revision(provider, setup);
        removing_what_is_not_there_answers_missing(provider, setup);
        a_listing_never_holds_a_value_and_pages(provider, setup);
        a_listing_by_host_matches_the_whole_name_only(provider, setup);
        look_answers_one_item_without_a_value(provider, setup);
        items_are_listed_by_their_place(provider, setup);
        places_answers_each_place_and_its_parents(provider, setup);
        a_write_moves_an_item_between_places(provider, setup);
        an_item_in_two_places_is_listed_under_both(provider, setup);
        a_segment_holding_a_slash_comes_back_whole(provider, setup);
        every_place_of_a_listed_item_is_a_place(provider, setup);
        an_action_in_a_listing_runs_and_changes_the_status(provider, setup);
        a_provider_level_action_runs(provider, setup);
        a_key_that_signs_says_its_public_key(provider, setup);
        one_at_a_time_renews_an_item(provider, setup);
        an_item_says_how_many_use_it_at_once(provider, setup);
        two_that_take_an_item_at_once_leave_one_holding_it(provider, setup);
        a_watch_tells_which_item_changed(provider, setup);
        a_slot_the_provider_does_not_offer_answers_unsupported(provider, setup);
        why_never_quotes_a_programs_output(provider, &NoisyHost, setup);
    }

    /// Unlocks the provider when it is locked.
    ///
    /// # Panics
    ///
    /// When it is locked and the setup names nothing that unlocks it, or it stays locked.
    pub fn open(provider: &dyn SecretProvider, setup: &Setup) {
        let provider = &Hosted::new(provider, setup);
        let lock = state_with(provider, &NoHost).expect("state answers");
        match lock.state {
            LockState::Unlocked => {}
            LockState::Locked if setup.unlocks_without_secret => {
                let answer = unlock_as(provider, None, true);
                assert!(
                    answer.outcome.is_done() || answer.outcome == Outcome::Waiting,
                    "an attended unlock with no secret asks the system and answers waiting or done"
                );
                let until = Instant::now() + SYSTEM_WINDOW;
                while Instant::now() < until
                    && state_with(provider, &NoHost).expect("state answers").state
                        != LockState::Unlocked
                {
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
            LockState::Locked => {
                let password = setup
                    .password
                    .as_deref()
                    .expect("a provider that starts locked needs the setup to name its password");
                let answer = unlock(provider, Some(password));
                assert!(answer.outcome.is_done(), "the right secret unlocks it");
            }
            _ => panic!("the provider cannot answer here: it is unavailable"),
        }
        assert_eq!(
            state_with(provider, &NoHost).expect("state answers").state,
            LockState::Unlocked,
            "it is unlocked once unlocked"
        );
    }

    fn unlock(provider: &dyn SecretProvider, secret: Option<&str>) -> Unlocked {
        unlock_as(provider, secret, false)
    }

    fn unlock_as(provider: &dyn SecretProvider, secret: Option<&str>, attended: bool) -> Unlocked {
        let mut who = caller();
        who.attended = attended;
        let request = Unlocking {
            secret: secret.map(|secret| secret.to_string().into()),
            caller: who,
            ..Unlocking::default()
        };
        let answer = provider
            .unlock(request, &NoHost)
            .expect("unlock answers, even for a secret that is not the right one");
        Unlocked::from_answer(&answer).expect("an unlock answers an Unlocked")
    }

    fn reading(item: &str, fields: &[&str]) -> Reading {
        Reading {
            item: item.to_string(),
            fields: fields.iter().map(|name| (*name).to_string()).collect(),
            caller: caller(),
            ..Reading::default()
        }
    }

    fn read_as(provider: &dyn SecretProvider, request: Reading) -> Read {
        let answer = provider.read(request, &NoHost).expect("read answers");
        Read::from_answer(&answer).expect("a read answers a Read")
    }

    fn read(provider: &dyn SecretProvider, item: &str, fields: &[&str]) -> Read {
        read_as(provider, reading(item, fields))
    }

    fn writing(item: &str, fields: &[(&str, &str)]) -> Writing {
        Writing {
            item: Some(item.to_string()),
            fields: fields.iter().map(|(n, v)| Field::new(*n, *v)).collect(),
            caller: caller(),
            ..Writing::default()
        }
    }

    fn write_as(provider: &dyn SecretProvider, request: Writing) -> Written {
        let answer = provider.write(request, &NoHost).expect("write answers");
        Written::from_answer(&answer).expect("a write answers a Written")
    }

    fn put(provider: &dyn SecretProvider, item: &str, fields: &[(&str, &str)]) -> Written {
        write_as(provider, writing(item, fields))
    }

    fn put_expecting(
        provider: &dyn SecretProvider,
        item: &str,
        fields: &[(&str, &str)],
        expect: &str,
    ) -> Written {
        write_as(
            provider,
            Writing {
                expect: Some(expect.to_string()),
                ..writing(item, fields)
            },
        )
    }

    fn remove(provider: &dyn SecretProvider, item: &str, expect: Option<&str>) -> Written {
        let request = Removing {
            item: item.to_string(),
            expect: expect.map(ToString::to_string),
            caller: caller(),
            ..Removing::default()
        };
        provider.remove(request, &NoHost).expect("remove answers")
    }

    fn list_as(provider: &dyn SecretProvider, request: Listing) -> Listed {
        provider.list(request, &NoHost).expect("list answers")
    }

    fn look(provider: &dyn SecretProvider, item: &str) -> Looked {
        let request = Looking {
            item: item.to_string(),
            caller: caller(),
        };
        provider.look(request, &NoHost).expect("look answers")
    }

    fn act_as(provider: &dyn SecretProvider, request: Acting) -> Acted {
        let answer = provider.act(request, &NoHost).expect("act answers");
        Acted::from_answer(&answer).expect("an act answers an Acted")
    }

    fn acting(item: Option<&str>, action: &str) -> Acting {
        Acting {
            item: item.map(ToString::to_string),
            action: action.to_string(),
            caller: caller(),
            ..Acting::default()
        }
    }

    /// Every item `base` lists, following `next` through the pages.
    fn listed_all(provider: &dyn SecretProvider, base: &Listing, limit: u32) -> Vec<ItemInfo> {
        let mut items = Vec::new();
        let mut after: Option<String> = None;
        for _ in 0..10_000 {
            let page = list_as(
                provider,
                Listing {
                    after: after.clone(),
                    limit: Some(limit),
                    ..base.clone()
                },
            );
            assert_eq!(page.outcome, Outcome::Done, "an unlocked provider lists");
            let more = page.next.clone();
            if more.is_some() {
                assert!(
                    !page.items.is_empty(),
                    "a page that says more follows holds items"
                );
            }
            items.extend(page.items);
            match more {
                Some(next) => after = Some(next),
                None => return items,
            }
        }
        panic!("the pages never end");
    }

    fn query(text: &str) -> Listing {
        Listing {
            query: Some(text.to_string()),
            caller: caller(),
            ..Listing::default()
        }
    }

    fn places_of(provider: &dyn SecretProvider, under: Option<&Place>, deep: bool) -> Placed {
        let request = Placing {
            under: under.cloned(),
            deep,
            caller: caller(),
        };
        provider.places(request, &NoHost).expect("places answers")
    }

    fn listed_under(provider: &dyn SecretProvider, under: &Place, deep: bool) -> Vec<String> {
        let base = Listing {
            under: Some(under.clone()),
            deep,
            caller: caller(),
            ..Listing::default()
        };
        listed_all(provider, &base, 100)
            .into_iter()
            .map(|item| item.id)
            .collect()
    }

    /// A place of the suite's own, beneath a top segment no provider's own places use.
    fn suite_place(segments: &[&str]) -> Place {
        Place::new(core::iter::once("guacara-suite").chain(segments.iter().copied()))
    }

    fn put_in(provider: &dyn SecretProvider, item: &str, places: Vec<Place>) -> Written {
        write_as(
            provider,
            Writing {
                places: Some(places),
                ..writing(item, &[("password", "suite-secret")])
            },
        )
    }

    /// Whether the suite asks this provider to keep places: it lists, writes, and says a write sets places.
    fn writes_places(provider: &dyn SecretProvider) -> bool {
        let info = provider.describe().expect("describe answers");
        info.can_place && info.can_write_places && info.can_list && info.can_write
    }

    /// How the provider says the item `item` stands, from a look or else a listing.
    fn item_info(provider: &dyn SecretProvider, item: &str) -> Option<ItemInfo> {
        let info = provider.describe().expect("describe answers");
        if info.can_look {
            return look(provider, item).item;
        }
        assert!(
            info.can_list,
            "a provider says what an item is by a look or a listing"
        );
        listed_all(provider, &query(item), 100)
            .into_iter()
            .find(|found| found.id == item)
    }

    fn value_of<'a>(read: &'a Read, name: &str) -> Option<&'a str> {
        read.fields
            .iter()
            .find(|field| field.name == name)
            .map(|field| field.value.expose().as_str())
    }

    /// `describe` answers the same every time, locked or not, and names the provider.
    ///
    /// # Panics
    ///
    /// When the provider breaks the contract.
    pub fn describe_is_stable(provider: &dyn SecretProvider) {
        let first = provider.describe().expect("describe answers");
        assert!(!first.title.is_empty(), "a provider has a title");
        for _ in 0..3 {
            assert_eq!(provider.describe().expect("describe answers"), first);
        }
    }

    fn agrees(flag: bool, slot: &str, answer: Option<&ProviderError>) {
        let unsupported = answer.is_some_and(is_unsupported);
        assert!(
            flag != unsupported,
            "describe says {slot} is {}, and the slot answers {}",
            if flag { "offered" } else { "not offered" },
            if unsupported {
                "unsupported"
            } else {
                "something else"
            }
        );
    }

    /// Every capability flag of `describe` agrees with whether its slot answers unsupported: a flag that is false
    /// means the slot is unsupported, and one that is true means it is not.
    ///
    /// # Panics
    ///
    /// When the provider breaks the contract.
    pub fn capability_flags_agree_with_the_slots(provider: &dyn SecretProvider, setup: &Setup) {
        let provider = &Hosted::new(provider, setup);
        let info = provider.describe().expect("describe answers");
        open(provider, setup);

        let listing = provider.list(Listing::default(), &NoHost);
        agrees(info.can_list, "list", listing.as_ref().err());
        let looked = provider.look(
            Looking {
                item: NOBODY.to_string(),
                caller: caller(),
            },
            &NoHost,
        );
        agrees(info.can_look, "look", looked.as_ref().err());
        let removed = provider.remove(
            Removing {
                item: NOBODY.to_string(),
                ..Removing::default()
            },
            &NoHost,
        );
        agrees(info.can_write, "remove", removed.as_ref().err());
        let written = provider.write(
            writing("guacara-suite/flags", &[("password", "x")]),
            &NoHost,
        );
        agrees(info.can_write, "write", written.as_ref().err());
        if written.is_ok() {
            remove(provider, "guacara-suite/flags", None);
        }
        let acted = provider.act(acting(Some(NOBODY), "check_out"), &NoHost);
        agrees(info.can_act, "act", acted.as_ref().err());
        let placed = provider.places(Placing::new(caller()), &NoHost);
        agrees(info.can_place, "places", placed.as_ref().err());
        let signed = provider.sign(Signing::new(NOBODY, b"x", caller()), &NoHost);
        agrees(info.can_sign, "sign", signed.as_ref().err());
        let told = provider.vaults(Vaulting::new(caller()), &NoHost);
        agrees(info.can_tell_vaults, "vaults", told.as_ref().err());
        let held = provider.hold(holding(NOBODY, HoldAct::See, HoldPurpose::Use), &NoHost);
        agrees(info.can_hold, "hold", held.as_ref().err());
        let watched = provider.watch(Watching::default(), &NoHost);
        agrees(info.can_watch, "watch", watched.as_ref().err());
        assert_eq!(
            info.can_place, setup.places,
            "describe says whether items sit in places as the setup does"
        );
        assert_eq!(
            info.can_write_places, setup.writes_places,
            "describe says whether a write sets places as the setup does"
        );
        assert!(
            !info.can_write_places || (info.can_place && info.can_write),
            "a provider that writes places keeps places and writes"
        );

        // A provider the system locks need not offer `lock`: only the system closes its store.
        let locked = lock_with(provider, &NoHost);
        if !setup.unlocks_without_secret {
            agrees(info.can_lock, "lock", locked.as_ref().err());
        }
        let unlocked = provider.unlock(
            Unlocking {
                caller: caller(),
                ..Unlocking::default()
            },
            &NoHost,
        );
        agrees(info.can_lock, "unlock", unlocked.as_ref().err());
        open(provider, setup);
    }

    /// An item that is not there reads as [`Outcome::Missing`], never as an error, with or without fields named.
    ///
    /// # Panics
    ///
    /// When the provider breaks the contract.
    pub fn an_unknown_item_reads_as_missing(provider: &dyn SecretProvider, setup: &Setup) {
        let provider = &Hosted::new(provider, setup);
        open(provider, setup);
        for fields in [&[][..], &["password"][..], &["password", "username"][..]] {
            let read = read(provider, NOBODY, fields);
            assert_eq!(read.outcome, Outcome::Missing);
            assert!(read.fields.is_empty(), "a missing item holds no field");
        }
    }

    /// A provider that locks answers locked to every slot that needs it, refuses a wrong secret as data (not a
    /// fault) and keeps its description whether it is locked or not. One that does not lock is covered by
    /// [`a_slot_the_provider_does_not_offer_answers_unsupported`].
    ///
    /// # Panics
    ///
    /// When the provider breaks the contract.
    pub fn a_locked_provider_answers_locked(provider: &dyn SecretProvider, setup: &Setup) {
        let provider = &Hosted::new(provider, setup);
        let info = provider.describe().expect("describe answers");
        if !info.can_lock {
            return;
        }
        if setup.unlocks_without_secret {
            return the_system_opens_what_it_locks(provider, setup);
        }
        open(provider, setup);
        let password = setup
            .password
            .as_deref()
            .expect("a provider that can lock needs the setup to name its password");

        let state = lock_with(provider, &NoHost).expect("lock answers");
        assert_eq!(state.state, LockState::Locked);
        assert!(
            state.takes_secret,
            "a locked provider says it takes a secret"
        );
        assert_eq!(
            state_with(provider, &NoHost).expect("state answers").state,
            LockState::Locked
        );
        assert_eq!(provider.describe().expect("describe answers"), info);

        let read = read(provider, NOBODY, &["password"]);
        assert_eq!(
            read.outcome,
            Outcome::Locked,
            "a locked provider says locked, not missing"
        );
        assert!(
            !read.needs_person,
            "a provider that takes a secret does not say a person is needed: the host can give it"
        );
        assert!(read.fields.is_empty());
        if info.can_list {
            let listed = list_as(provider, Listing::default());
            assert_eq!(listed.outcome, Outcome::Locked);
            assert!(!listed.needs_person);
        }
        if info.can_look {
            assert_eq!(look(provider, NOBODY).outcome, Outcome::Locked);
        }
        if info.can_write {
            let written = put(provider, "guacara-suite/locked", &[("password", "x")]);
            assert_eq!(written.outcome, Outcome::Locked);
            assert_eq!(
                remove(provider, "guacara-suite/locked", None).outcome,
                Outcome::Locked
            );
        }
        if info.can_act {
            let acted = act_as(provider, acting(Some(NOBODY), "check_out"));
            assert_eq!(acted.outcome, Outcome::Locked);
        }
        if info.can_place {
            let placed = places_of(provider, None, true);
            assert_eq!(placed.outcome, Outcome::Locked);
            assert!(placed.places.is_empty(), "a locked provider names no place");
        }
        if info.can_sign {
            let signed = sign(provider, NOBODY, None);
            assert_eq!(signed.outcome, Outcome::Locked);
            assert!(signed.signature.is_none());
        }

        let wrong = unlock(provider, Some(&format!("{password}-wrong")));
        assert_eq!(
            wrong.outcome,
            Outcome::Refused,
            "a wrong secret is refused, not a fault"
        );
        assert!(
            !wrong.why.as_deref().unwrap_or("").contains(password),
            "a refusal quotes no secret"
        );
        assert_eq!(
            state_with(provider, &NoHost).expect("state answers").state,
            LockState::Locked,
            "a wrong secret leaves it locked"
        );
        assert!(
            !unlock(provider, None).outcome.is_done(),
            "no secret does not unlock it"
        );

        let right = unlock(provider, Some(password));
        assert_eq!(right.outcome, Outcome::Done);
        assert_eq!(
            right.lock.expect("it says how it stands").state,
            LockState::Unlocked
        );
        assert_eq!(provider.describe().expect("describe answers"), info);
    }

    /// A provider the system locks (see [`Setup::with_unlock_without_secret`]): locked, it says it takes no secret and
    /// that only a person can open it; an unattended `unlock` answers `Locked` with `needs_person` and shows nothing;
    /// an attended one asks the system and answers `Waiting` (or done) at once. Open, `unlock` is done.
    fn the_system_opens_what_it_locks(provider: &dyn SecretProvider, setup: &Setup) {
        let locked = state_with(provider, &NoHost).expect("state answers");
        if locked.state == LockState::Unlocked {
            assert!(
                unlock_as(provider, None, false).outcome.is_done(),
                "an open provider unlocks as done"
            );
            return;
        }
        assert_eq!(locked.state, LockState::Locked);
        assert!(
            !locked.takes_secret,
            "a provider the system locks takes no secret"
        );
        let read = read(provider, NOBODY, &["password"]);
        assert_eq!(read.outcome, Outcome::Locked);
        assert!(read.needs_person, "only a person can open it");

        let unattended = unlock_as(provider, None, false);
        assert_eq!(unattended.outcome, Outcome::Locked);
        assert!(
            unattended.needs_person,
            "an unattended unlock says a person is needed"
        );
        assert_eq!(
            state_with(provider, &NoHost).expect("state answers").state,
            LockState::Locked,
            "an unattended unlock opens nothing"
        );

        let started = Instant::now();
        let attended = unlock_as(provider, None, true);
        assert!(
            started.elapsed() < SYSTEM_WINDOW,
            "an attended unlock answers at once, whatever the person does"
        );
        assert!(
            attended.outcome.is_done() || attended.outcome == Outcome::Waiting,
            "an attended unlock with no secret answers waiting or done"
        );
        open(provider, setup);
    }

    /// What a write keeps, a read returns: the fields named, in the order asked; a read of several fields is done
    /// with the fields there are; an empty value is a field that is there; the fields a write does not name stay;
    /// a write says the id of the item.
    ///
    /// # Panics
    ///
    /// When the provider breaks the contract.
    pub fn a_write_then_a_read_returns_the_fields(provider: &dyn SecretProvider, setup: &Setup) {
        let provider = &Hosted::new(provider, setup);
        if !provider.describe().expect("describe answers").can_write {
            return;
        }
        open(provider, setup);
        let item = "guacara-suite/fields";
        let written = put(
            provider,
            item,
            &[
                ("username", "suite-user"),
                ("password", "suite-secret-1"),
                ("empty", ""),
            ],
        );
        assert_eq!(written.outcome, Outcome::Done);
        assert_eq!(
            written.item.as_deref(),
            Some(item),
            "a write done says the item"
        );

        let asked = read(provider, item, &["username", "password"]);
        assert_eq!(asked.outcome, Outcome::Done);
        assert_eq!(
            asked.revision, written.revision,
            "a read says the revision a write left"
        );
        let names: Vec<&str> = asked
            .fields
            .iter()
            .map(|field| field.name.as_str())
            .collect();
        assert_eq!(
            names,
            ["username", "password"],
            "the fields come in the order asked"
        );
        assert_eq!(value_of(&asked, "password"), Some("suite-secret-1"));
        assert_eq!(value_of(&asked, "username"), Some("suite-user"));

        let some = read(provider, item, &["password", "no-such-field"]);
        assert_eq!(
            some.outcome,
            Outcome::Done,
            "a field that is not there does not undo the read"
        );
        assert_eq!(some.fields.len(), 1, "the fields there are come back");
        let none = read(provider, item, &["no-such-field"]);
        assert_eq!(
            none.outcome,
            Outcome::Done,
            "missing is for the item, not for a field"
        );
        assert!(none.fields.is_empty());

        let empty = read(provider, item, &["empty"]);
        assert_eq!(
            empty.fields.len(),
            1,
            "an empty value is a field that is there"
        );
        assert_eq!(value_of(&empty, "empty"), Some(""));

        let again = put(provider, item, &[("password", "suite-secret-2")]);
        assert_eq!(again.outcome, Outcome::Done);
        let kept = read(provider, item, &["username", "password"]);
        assert_eq!(value_of(&kept, "password"), Some("suite-secret-2"));
        assert_eq!(
            value_of(&kept, "username"),
            Some("suite-user"),
            "a field a write does not name stays"
        );

        assert_eq!(remove(provider, item, None).outcome, Outcome::Done);
    }

    /// A read that names no field reads the one the item marks as its main field, and no other.
    ///
    /// # Panics
    ///
    /// When the provider breaks the contract.
    pub fn a_read_that_names_no_field_reads_the_main_field(
        provider: &dyn SecretProvider,
        setup: &Setup,
    ) {
        let provider = &Hosted::new(provider, setup);
        let info = provider.describe().expect("describe answers");
        if !info.can_write || !(info.can_look || info.can_list) {
            return;
        }
        open(provider, setup);
        let item = "guacara-suite/main";
        assert_eq!(
            put(
                provider,
                item,
                &[("username", "suite-user"), ("password", "suite-secret")]
            )
            .outcome,
            Outcome::Done
        );
        let described = item_info(provider, item).expect("the item is there");
        let mains: Vec<&str> = described
            .fields
            .iter()
            .filter(|field| field.main)
            .map(|field| field.name.as_str())
            .collect();
        assert!(mains.len() <= 1, "an item has at most one main field");
        let unnamed = read(provider, item, &[]);
        assert_eq!(unnamed.outcome, Outcome::Done);
        match mains.first() {
            Some(main) => {
                assert_eq!(
                    unnamed.fields.len(),
                    1,
                    "no field named reads the main field only"
                );
                assert_eq!(unnamed.fields[0].name, *main);
            }
            None => assert!(
                unnamed.fields.is_empty(),
                "an item with no main field reads nothing when none is named"
            ),
        }
        assert_eq!(remove(provider, item, None).outcome, Outcome::Done);
    }

    /// A write that names no item makes a new one, names it, and keeps its title, kind and hosts.
    ///
    /// # Panics
    ///
    /// When the provider breaks the contract.
    pub fn a_new_item_with_no_id_is_named_by_the_provider(
        provider: &dyn SecretProvider,
        setup: &Setup,
    ) {
        let provider = &Hosted::new(provider, setup);
        let info = provider.describe().expect("describe answers");
        if !info.can_write {
            return;
        }
        open(provider, setup);
        let request = Writing {
            item: None,
            title: Some("Suite title".to_string()),
            kind: Some("note".to_string()),
            hosts: Some(vec!["suite-new.example.net".to_string()]),
            fields: vec![Field::new("password", "suite-secret")],
            caller: caller(),
            ..Writing::default()
        };
        let written = write_as(provider, request);
        assert_eq!(written.outcome, Outcome::Done);
        let id = written
            .item
            .clone()
            .expect("a write done says the item it made");
        assert!(!id.is_empty());
        assert_eq!(
            value_of(&read(provider, &id, &["password"]), "password"),
            Some("suite-secret")
        );
        if info.can_look || info.can_list {
            let described = item_info(provider, &id).expect("the new item is described");
            assert_eq!(described.title.as_deref(), Some("Suite title"));
            assert_eq!(described.kind, "note");
            assert_eq!(described.hosts, ["suite-new.example.net"]);
        }
        let second = write_as(
            provider,
            Writing {
                item: None,
                fields: vec![Field::new("password", "suite-secret")],
                caller: caller(),
                ..Writing::default()
            },
        );
        let other = second.item.clone().expect("the second is named too");
        assert_ne!(other, id, "two items made with no id have two ids");
        assert_eq!(remove(provider, &id, None).outcome, Outcome::Done);
        assert_eq!(remove(provider, &other, None).outcome, Outcome::Done);
    }

    /// A write that must create answers [`Outcome::Conflict`] when the item is there, and leaves it.
    ///
    /// # Panics
    ///
    /// When the provider breaks the contract.
    pub fn create_only_conflicts_when_the_item_is_there(
        provider: &dyn SecretProvider,
        setup: &Setup,
    ) {
        let provider = &Hosted::new(provider, setup);
        if !provider.describe().expect("describe answers").can_write {
            return;
        }
        open(provider, setup);
        let item = "guacara-suite/create";
        let once = write_as(
            provider,
            Writing {
                create_only: true,
                ..writing(item, &[("password", "suite-secret-1")])
            },
        );
        assert_eq!(
            once.outcome,
            Outcome::Done,
            "create_only makes an item that is not there"
        );
        let twice = write_as(
            provider,
            Writing {
                create_only: true,
                ..writing(item, &[("password", "suite-secret-2")])
            },
        );
        assert_eq!(twice.outcome, Outcome::Conflict);
        assert_eq!(
            value_of(&read(provider, item, &["password"]), "password"),
            Some("suite-secret-1"),
            "a conflict leaves the value"
        );
        assert_eq!(remove(provider, item, None).outcome, Outcome::Done);
    }

    /// A write takes away the fields it names in `drop`, and no others.
    ///
    /// # Panics
    ///
    /// When the provider breaks the contract.
    pub fn drop_takes_fields_away(provider: &dyn SecretProvider, setup: &Setup) {
        let provider = &Hosted::new(provider, setup);
        if !provider.describe().expect("describe answers").can_write {
            return;
        }
        open(provider, setup);
        let item = "guacara-suite/drop";
        put(
            provider,
            item,
            &[("username", "suite-user"), ("password", "suite-secret")],
        );
        let dropped = write_as(
            provider,
            Writing {
                drop: vec!["username".to_string(), "never-there".to_string()],
                ..writing(item, &[])
            },
        );
        assert_eq!(
            dropped.outcome,
            Outcome::Done,
            "a name to drop that is not there is no fault"
        );
        let left = read(provider, item, &["username", "password"]);
        assert_eq!(left.fields.len(), 1, "a dropped field is gone");
        assert_eq!(value_of(&left, "password"), Some("suite-secret"));
        assert_eq!(remove(provider, item, None).outcome, Outcome::Done);
    }

    /// A write names the hosts of an item three ways: absent leaves the ones it has, a list replaces them, and an
    /// empty list clears them.
    ///
    /// # Panics
    ///
    /// When the provider breaks the contract.
    pub fn hosts_are_left_replaced_or_cleared(provider: &dyn SecretProvider, setup: &Setup) {
        let provider = &Hosted::new(provider, setup);
        let info = provider.describe().expect("describe answers");
        if !info.can_write || !(info.can_look || info.can_list) {
            return;
        }
        open(provider, setup);
        let item = "guacara-suite/hosts";
        let hosts_of = || item_info(provider, item).expect("the item is there").hosts;
        let with_hosts = |hosts: Option<Vec<String>>| {
            write_as(
                provider,
                Writing {
                    hosts,
                    ..writing(item, &[("password", "suite-secret")])
                },
            )
        };
        assert_eq!(
            with_hosts(Some(vec!["one.example.net".to_string()])).outcome,
            Outcome::Done
        );
        assert_eq!(hosts_of(), ["one.example.net"]);
        assert_eq!(with_hosts(None).outcome, Outcome::Done);
        assert_eq!(
            hosts_of(),
            ["one.example.net"],
            "hosts left out leave the ones the item has"
        );
        assert_eq!(
            with_hosts(Some(vec!["two.example.net".to_string()])).outcome,
            Outcome::Done
        );
        assert_eq!(hosts_of(), ["two.example.net"], "a list replaces the hosts");
        assert_eq!(with_hosts(Some(Vec::new())).outcome, Outcome::Done);
        assert!(hosts_of().is_empty(), "an empty list clears the hosts");
        assert_eq!(remove(provider, item, None).outcome, Outcome::Done);
    }

    /// A field written with `encoding: base64` comes back with the same text and the same encoding.
    ///
    /// # Panics
    ///
    /// When the provider breaks the contract.
    pub fn an_encoded_field_comes_back_as_it_was_written(
        provider: &dyn SecretProvider,
        setup: &Setup,
    ) {
        let provider = &Hosted::new(provider, setup);
        if !provider.describe().expect("describe answers").can_write {
            return;
        }
        open(provider, setup);
        let item = "guacara-suite/encoded";
        let mut blob = Field::new("blob", "c3VpdGUtYnl0ZXM=");
        blob.encoding = Some("base64".to_string());
        let request = Writing {
            fields: vec![blob],
            ..writing(item, &[])
        };
        assert_eq!(write_as(provider, request).outcome, Outcome::Done);
        let read = read(provider, item, &["blob"]);
        assert_eq!(read.outcome, Outcome::Done);
        assert_eq!(value_of(&read, "blob"), Some("c3VpdGUtYnl0ZXM="));
        assert_eq!(
            read.fields[0].encoding.as_deref(),
            Some("base64"),
            "the encoding comes back with the text"
        );
        assert_eq!(remove(provider, item, None).outcome, Outcome::Done);
    }

    /// The main field is never a seed (`totp_seed`) or a private `key`, and a read that names no field never
    /// answers one, whatever their names.
    ///
    /// # Panics
    ///
    /// When the provider breaks the contract.
    pub fn the_main_field_is_never_a_seed_or_a_key(provider: &dyn SecretProvider, setup: &Setup) {
        let provider = &Hosted::new(provider, setup);
        let info = provider.describe().expect("describe answers");
        if !info.can_write {
            return;
        }
        open(provider, setup);
        let item = "guacara-suite/never-main";
        let typed = |name: &str, kind: &str, value: &str| {
            let mut field = Field::new(name, value);
            field.kind = Some(kind.to_string());
            field
        };
        let request = Writing {
            fields: vec![
                typed("password", "key", "suite-key"),
                typed("seed", "totp_seed", "suite-seed"),
                typed("note", "text", "suite-text"),
            ],
            ..writing(item, &[])
        };
        assert_eq!(write_as(provider, request).outcome, Outcome::Done);
        if info.can_look || info.can_list {
            let described = item_info(provider, item).expect("the item is there");
            for field in described.fields.iter().filter(|field| field.main) {
                assert!(
                    field.kind != "totp_seed" && field.kind != "key",
                    "the main field is never a seed or a key"
                );
            }
        }
        let unnamed = read(provider, item, &[]);
        assert_eq!(unnamed.outcome, Outcome::Done);
        for field in &unnamed.fields {
            assert!(
                field.name != "password" && field.name != "seed",
                "a read that names no field never answers a seed or a key"
            );
        }
        assert_eq!(remove(provider, item, None).outcome, Outcome::Done);
    }

    /// An item with no main field, read with no field named, is done with no fields: not missing and not a fault.
    ///
    /// # Panics
    ///
    /// When the provider breaks the contract.
    pub fn an_item_with_no_main_field_reads_no_field(provider: &dyn SecretProvider, setup: &Setup) {
        let provider = &Hosted::new(provider, setup);
        if !provider.describe().expect("describe answers").can_write {
            return;
        }
        open(provider, setup);
        let item = "guacara-suite/no-main";
        let typed = |name: &str, kind: &str, value: &str| {
            let mut field = Field::new(name, value);
            field.kind = Some(kind.to_string());
            field
        };
        let request = Writing {
            fields: vec![
                typed("seed", "totp_seed", "suite-seed"),
                typed("private", "key", "suite-key"),
            ],
            ..writing(item, &[])
        };
        assert_eq!(write_as(provider, request).outcome, Outcome::Done);
        let unnamed = read(provider, item, &[]);
        assert_eq!(
            unnamed.outcome,
            Outcome::Done,
            "an item with no main field is not missing"
        );
        assert!(
            unnamed.fields.is_empty(),
            "an item with no main field reads no field when none is named"
        );
        assert_eq!(remove(provider, item, None).outcome, Outcome::Done);
    }

    /// Two writers at once that name the same revision in `expect`, and two that both say `create_only`, leave
    /// exactly one done and the other [`Outcome::Conflict`]. A provider that keeps no revisions is not asked for
    /// the first.
    ///
    /// # Panics
    ///
    /// When the provider breaks the contract.
    pub fn two_writers_at_once_leave_one_done_and_one_conflict(
        provider: &dyn SecretProvider,
        setup: &Setup,
    ) {
        let provider = &Hosted::new(provider, setup);
        if !provider.describe().expect("describe answers").can_write {
            return;
        }
        open(provider, setup);
        let race = |make: &(dyn Fn(&str) -> Writing + Sync)| -> [Outcome; 2] {
            let gate = Barrier::new(2);
            let outcomes: Vec<Outcome> = std::thread::scope(|scope| {
                let runners: Vec<_> = ["a", "b"]
                    .into_iter()
                    .map(|who| {
                        let gate = &gate;
                        scope.spawn(move || {
                            gate.wait();
                            write_as(provider, make(who)).outcome
                        })
                    })
                    .collect();
                runners
                    .into_iter()
                    .map(|runner| runner.join().expect("a writer finishes"))
                    .collect()
            });
            [outcomes[0].clone(), outcomes[1].clone()]
        };
        let exactly_one = |outcomes: [Outcome; 2]| {
            assert_eq!(
                outcomes.iter().filter(|outcome| outcome.is_done()).count(),
                1,
                "exactly one of two writers is done"
            );
            assert!(
                outcomes.contains(&Outcome::Conflict),
                "the other is a conflict"
            );
        };

        let created = "guacara-suite/race-create";
        exactly_one(race(&|who| Writing {
            create_only: true,
            ..writing(created, &[("password", who)])
        }));
        assert_eq!(remove(provider, created, None).outcome, Outcome::Done);

        let item = "guacara-suite/race-expect";
        if let Some(revision) = put(provider, item, &[("password", "suite-start")]).revision {
            exactly_one(race(&|who| Writing {
                expect: Some(revision.clone()),
                ..writing(item, &[("password", who)])
            }));
        }
        assert_eq!(remove(provider, item, None).outcome, Outcome::Done);
    }

    /// A write or a removal that names an old revision answers [`Outcome::Conflict`] and leaves the value, so an
    /// older value never replaces a newer one. A provider that keeps no revisions is not asked.
    ///
    /// # Panics
    ///
    /// When the provider breaks the contract.
    pub fn a_stale_revision_conflicts_and_leaves_the_value(
        provider: &dyn SecretProvider,
        setup: &Setup,
    ) {
        let provider = &Hosted::new(provider, setup);
        if !provider.describe().expect("describe answers").can_write {
            return;
        }
        open(provider, setup);
        let item = "guacara-suite/revisions";
        let first = put(provider, item, &[("password", "suite-secret-1")]);
        assert_eq!(first.outcome, Outcome::Done);
        let Some(old) = first.revision.clone() else {
            assert_eq!(remove(provider, item, None).outcome, Outcome::Done);
            return;
        };

        let second = put_expecting(provider, item, &[("password", "suite-secret-2")], &old);
        assert_eq!(
            second.outcome,
            Outcome::Done,
            "the revision a read gave is the one to replace"
        );
        let new = second
            .revision
            .clone()
            .expect("a provider with revisions says the new one");
        assert_ne!(new, old, "a write makes a new revision");

        let stale = put_expecting(provider, item, &[("password", "suite-secret-3")], &old);
        assert_eq!(stale.outcome, Outcome::Conflict);
        assert_eq!(
            stale.revision.as_deref(),
            Some(new.as_str()),
            "a conflict says what it holds"
        );
        let kept = read(provider, item, &["password"]);
        assert_eq!(
            value_of(&kept, "password"),
            Some("suite-secret-2"),
            "a conflict leaves the value"
        );
        assert_eq!(kept.revision.as_deref(), Some(new.as_str()));

        assert_eq!(
            remove(provider, item, Some(&old)).outcome,
            Outcome::Conflict
        );
        assert_eq!(read(provider, item, &["password"]).outcome, Outcome::Done);

        assert_eq!(remove(provider, item, Some(&new)).outcome, Outcome::Done);
        assert_eq!(
            read(provider, item, &["password"]).outcome,
            Outcome::Missing
        );
    }

    /// A revision says that an item was written, never what it holds: two items with one value have two revisions,
    /// and one value written twice to one item changes the revision. A provider that keeps no revisions is not
    /// asked.
    ///
    /// # Panics
    ///
    /// When the provider breaks the contract.
    pub fn a_revision_is_never_a_digest_of_the_value(provider: &dyn SecretProvider, setup: &Setup) {
        let provider = &Hosted::new(provider, setup);
        if !provider.describe().expect("describe answers").can_write {
            return;
        }
        open(provider, setup);
        let (a, b, c) = (
            "guacara-suite/digest-a",
            "guacara-suite/digest-b",
            "guacara-suite/digest-c",
        );
        let first = put(provider, a, &[("password", "suite-same-value")]);
        let other = put(provider, b, &[("password", "suite-same-value")]);
        let unlike = put(provider, c, &[("password", "suite-another-value")]);
        if let (Some(first), Some(other)) = (&first.revision, &other.revision) {
            // A count of each item's own changes may be the same for all three: it tells nothing of a value.
            assert!(
                first != other || unlike.revision.as_ref() == Some(first),
                "the revisions of two items tell that their values are one"
            );
            let again = put(provider, a, &[("password", "suite-same-value")]);
            assert_ne!(
                again.revision.as_ref(),
                Some(first),
                "one value written twice changes the revision"
            );
        }
        for item in [a, b, c] {
            remove(provider, item, None);
        }
    }

    /// A read that names the revision the caller holds answers done with no fields and `unchanged` while the item
    /// is at it, and the fields once it is not.
    ///
    /// # Panics
    ///
    /// When the provider breaks the contract.
    pub fn unchanged_answers_when_the_item_is_at_the_revision(
        provider: &dyn SecretProvider,
        setup: &Setup,
    ) {
        let provider = &Hosted::new(provider, setup);
        if !provider.describe().expect("describe answers").can_write {
            return;
        }
        open(provider, setup);
        let item = "guacara-suite/unchanged";
        put(provider, item, &[("password", "suite-secret-1")]);
        let held = read(provider, item, &["password"]);
        let Some(revision) = held.revision.clone() else {
            assert_eq!(remove(provider, item, None).outcome, Outcome::Done);
            return;
        };
        let same = read_as(
            provider,
            Reading {
                unless_revision: Some(revision.clone()),
                ..reading(item, &["password"])
            },
        );
        assert_eq!(same.outcome, Outcome::Done);
        assert!(same.unchanged, "an item at the revision named is unchanged");
        assert!(same.fields.is_empty(), "an unchanged read holds no field");

        put(provider, item, &[("password", "suite-secret-2")]);
        let changed = read_as(
            provider,
            Reading {
                unless_revision: Some(revision),
                ..reading(item, &["password"])
            },
        );
        assert!(!changed.unchanged);
        assert_eq!(value_of(&changed, "password"), Some("suite-secret-2"));
        assert_eq!(remove(provider, item, None).outcome, Outcome::Done);
    }

    /// Removing an item that is not there answers [`Outcome::Missing`], as does removing one twice.
    ///
    /// # Panics
    ///
    /// When the provider breaks the contract.
    pub fn removing_what_is_not_there_answers_missing(
        provider: &dyn SecretProvider,
        setup: &Setup,
    ) {
        let provider = &Hosted::new(provider, setup);
        if !provider.describe().expect("describe answers").can_write {
            return;
        }
        open(provider, setup);
        assert_eq!(remove(provider, NOBODY, None).outcome, Outcome::Missing);
        let item = "guacara-suite/removed";
        assert_eq!(
            put(provider, item, &[("password", "suite-secret")]).outcome,
            Outcome::Done
        );
        assert_eq!(remove(provider, item, None).outcome, Outcome::Done);
        assert_eq!(
            read(provider, item, &["password"]).outcome,
            Outcome::Missing
        );
        assert_eq!(remove(provider, item, None).outcome, Outcome::Missing);
    }

    /// A listing names items and never holds a value; pages follow `next` through every item once (a provider may
    /// answer everything on one page); a query keeps what holds it.
    ///
    /// # Panics
    ///
    /// When the provider breaks the contract.
    pub fn a_listing_never_holds_a_value_and_pages(provider: &dyn SecretProvider, setup: &Setup) {
        let provider = &Hosted::new(provider, setup);
        let info = provider.describe().expect("describe answers");
        if !info.can_list {
            return;
        }
        open(provider, setup);
        let marker = "suite-marker-value-4f1c";
        let made = [
            "guacara-suite/list/a",
            "guacara-suite/list/b",
            "guacara-suite/list/c",
        ];
        if info.can_write {
            for id in made {
                let written = put(provider, id, &[("password", marker), ("username", marker)]);
                assert_eq!(written.outcome, Outcome::Done);
            }
        }

        let everything = listed_all(provider, &Listing::default(), 1);
        let mut ids: Vec<&str> = everything.iter().map(|item| item.id.as_str()).collect();
        ids.sort_unstable();
        let before = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), before, "paging gives each item once");
        let whole = list_as(provider, Listing::default());
        assert_eq!(whole.outcome, Outcome::Done);
        assert!(
            !format!("{whole:?}").contains(marker) && !format!("{everything:?}").contains(marker),
            "a listing holds no value"
        );
        for item in &whole.items {
            let Some(username) = &item.username else {
                continue;
            };
            let public: Vec<&str> = item
                .fields
                .iter()
                .filter(|field| field.public)
                .map(|field| field.name.as_str())
                .collect();
            let read = read(provider, &item.id, &public);
            assert!(
                read.fields
                    .iter()
                    .any(|field| field.public && field.value.expose() == username),
                "a listing's user name is the value of a public field"
            );
        }
        let one_page = listed_all(provider, &Listing::default(), 1_000);
        assert_eq!(
            one_page.len(),
            everything.len(),
            "a page size changes where pages break, not what is listed"
        );
        if info.can_write {
            for id in made {
                assert!(ids.contains(&id), "a written item is listed");
            }
            let named = "guacara-suite/list/a";
            let mut request = writing(named, &[]);
            let mut username = Field::new(USERNAME, "suite-public-user");
            username.public = true;
            request.fields = vec![username];
            assert_eq!(write_as(provider, request).outcome, Outcome::Done);
            let found = listed_all(provider, &query("SUITE-PUBLIC"), 10);
            assert!(
                found.iter().any(|item| item.id == named
                    && item.username.as_deref() == Some("suite-public-user")),
                "a listing says a public user name, and a query finds it"
            );
            let wanted = "guacara-suite/list/b";
            let found = listed_all(provider, &query(wanted), 10);
            assert!(
                found.iter().any(|item| item.id == wanted),
                "a query keeps what holds it"
            );
            for id in made {
                assert_eq!(remove(provider, id, None).outcome, Outcome::Done);
            }
        }
    }

    /// A listing by host keeps the items one of whose hosts is the name given, compared without regard to case,
    /// and never one that merely holds it.
    ///
    /// # Panics
    ///
    /// When the provider breaks the contract.
    pub fn a_listing_by_host_matches_the_whole_name_only(
        provider: &dyn SecretProvider,
        setup: &Setup,
    ) {
        let provider = &Hosted::new(provider, setup);
        let info = provider.describe().expect("describe answers");
        if !info.can_list || !info.can_write {
            return;
        }
        open(provider, setup);
        let hosts = [
            ("guacara-suite/host/exact", "Suite-Host.Example.com"),
            (
                "guacara-suite/host/longer",
                "suite-host.example.com.evil.net",
            ),
            ("guacara-suite/host/sub", "www.suite-host.example.com"),
        ];
        for (id, host) in hosts {
            let written = write_as(
                provider,
                Writing {
                    hosts: Some(vec![host.to_string()]),
                    ..writing(id, &[("password", "suite-secret")])
                },
            );
            assert_eq!(written.outcome, Outcome::Done);
        }
        let by = |host: &str| -> Vec<String> {
            let base = Listing {
                host: Some(host.to_string()),
                caller: caller(),
                ..Listing::default()
            };
            listed_all(provider, &base, 10)
                .into_iter()
                .map(|item| item.id)
                .collect()
        };
        let exact = by("suite-host.example.com");
        assert!(
            exact.iter().any(|id| id == hosts[0].0),
            "the host matches without regard to case"
        );
        assert!(
            !exact.iter().any(|id| id == hosts[1].0),
            "a host that holds the name is not it"
        );
        assert!(
            !exact.iter().any(|id| id == hosts[2].0),
            "a subdomain is not the host"
        );
        let near = by("suite-host.example.co");
        assert!(
            !near.iter().any(|id| id.starts_with("guacara-suite/host/")),
            "a near miss matches nothing"
        );
        let loose = listed_all(provider, &query("suite-host.example"), 10);
        assert!(
            loose.iter().any(|item| item.id == hosts[0].0),
            "a query stays loose"
        );
        for (id, _) in hosts {
            assert_eq!(remove(provider, id, None).outcome, Outcome::Done);
        }
    }

    /// A look answers one item by its id with what it is and how it stands, and never a value; an item that is not
    /// there is [`Outcome::Missing`]. A provider that does not look is covered by
    /// [`a_slot_the_provider_does_not_offer_answers_unsupported`].
    ///
    /// # Panics
    ///
    /// When the provider breaks the contract.
    pub fn look_answers_one_item_without_a_value(provider: &dyn SecretProvider, setup: &Setup) {
        let provider = &Hosted::new(provider, setup);
        let info = provider.describe().expect("describe answers");
        if !info.can_look {
            return;
        }
        open(provider, setup);
        let missing = look(provider, NOBODY);
        assert_eq!(missing.outcome, Outcome::Missing);
        assert!(missing.item.is_none());
        if !info.can_write {
            return;
        }
        let item = "guacara-suite/look";
        let marker = "suite-marker-value-81aa";
        let written = put(provider, item, &[("password", marker)]);
        let looked = look(provider, item);
        assert_eq!(looked.outcome, Outcome::Done);
        let described = looked.item.clone().expect("a look done holds the item");
        assert_eq!(described.id, item, "an item is strictly its id");
        assert!(
            described
                .fields
                .iter()
                .any(|field| field.name == "password")
        );
        assert_eq!(described.revision, written.revision);
        assert!(
            !format!("{looked:?}").contains(marker),
            "a look holds no value"
        );
        assert_eq!(remove(provider, item, None).outcome, Outcome::Done);
    }

    /// An item written into a place is listed under it, and not under a sibling, nor under a sibling whose name
    /// begins with the same letters (`Work` and `Workshop`); `deep` reaches the items beneath, and without it only
    /// those directly in the place are listed.
    ///
    /// # Panics
    ///
    /// When the provider breaks the contract.
    pub fn items_are_listed_by_their_place(provider: &dyn SecretProvider, setup: &Setup) {
        let provider = &Hosted::new(provider, setup);
        if !writes_places(provider) {
            return;
        }
        open(provider, setup);
        let work = suite_place(&["Work"]);
        let workshop = suite_place(&["Workshop"]);
        let servers = suite_place(&["Work", "Servers"]);
        let made = [
            ("guacara-suite/place/work", work.clone()),
            ("guacara-suite/place/workshop", workshop.clone()),
            ("guacara-suite/place/servers", servers.clone()),
        ];
        for (id, place) in &made {
            assert_eq!(
                put_in(provider, id, vec![place.clone()]).outcome,
                Outcome::Done
            );
        }
        let direct = listed_under(provider, &work, false);
        assert!(
            direct.iter().any(|id| id == made[0].0),
            "an item is listed in its place"
        );
        assert!(
            !direct.iter().any(|id| id == made[1].0),
            "a sibling whose name begins the same is another place"
        );
        assert!(
            !direct.iter().any(|id| id == made[2].0),
            "without deep, an item beneath is not listed"
        );
        let deep = listed_under(provider, &work, true);
        assert!(deep.iter().any(|id| id == made[0].0));
        assert!(
            deep.iter().any(|id| id == made[2].0),
            "deep reaches the items beneath"
        );
        assert!(
            !deep.iter().any(|id| id == made[1].0),
            "deep stays inside the place"
        );
        let sibling = listed_under(provider, &workshop, true);
        assert!(sibling.iter().any(|id| id == made[1].0));
        assert!(!sibling.iter().any(|id| id == made[0].0));
        let info = item_info(provider, made[2].0).expect("the item is there");
        assert_eq!(info.places, [servers], "an item says where it sits");
        let info = item_info(provider, made[0].0).expect("the item is there");
        assert_eq!(info.places, [work]);
        let top = listed_under(provider, &Place::top(), false);
        assert!(
            !top.iter().any(|id| id.starts_with("guacara-suite/place/")),
            "an item in a place is not at the top"
        );
        for (id, _) in made {
            assert_eq!(remove(provider, id, None).outcome, Outcome::Done);
        }
    }

    /// `places` names the place an item was written into and every place above it; without `deep` only the places
    /// directly beneath the one asked, with `deep` every one beneath it, and never the one asked itself.
    ///
    /// # Panics
    ///
    /// When the provider breaks the contract.
    pub fn places_answers_each_place_and_its_parents(provider: &dyn SecretProvider, setup: &Setup) {
        let provider = &Hosted::new(provider, setup);
        if !writes_places(provider) {
            return;
        }
        open(provider, setup);
        let item = "guacara-suite/places/deep";
        let servers = suite_place(&["Work", "Servers"]);
        let work = suite_place(&["Work"]);
        let root = suite_place(&[]);
        assert_eq!(
            put_in(provider, item, vec![servers.clone()]).outcome,
            Outcome::Done
        );
        let names = |placed: &Placed| -> Vec<Place> {
            assert_eq!(
                placed.outcome,
                Outcome::Done,
                "an unlocked provider answers its places"
            );
            placed
                .places
                .iter()
                .map(|info| info.place.clone())
                .collect()
        };
        let everything = names(&places_of(provider, None, true));
        for place in [&root, &work, &servers] {
            assert!(
                everything.contains(place),
                "every place above an item is a place"
            );
        }
        let mut once = everything.clone();
        once.sort();
        once.dedup();
        assert_eq!(once.len(), everything.len(), "each place is named once");
        let top = names(&places_of(provider, None, false));
        assert!(top.contains(&root), "the top's own places are named");
        assert!(
            !top.contains(&work),
            "without deep, a place beneath is not named"
        );
        let beneath = names(&places_of(provider, Some(&root), false));
        assert_eq!(
            beneath,
            core::slice::from_ref(&work),
            "directly beneath, and never the place asked"
        );
        let all_beneath = names(&places_of(provider, Some(&root), true));
        assert!(all_beneath.contains(&work) && all_beneath.contains(&servers));
        assert!(!all_beneath.contains(&root), "never the place asked");
        let placed = places_of(provider, Some(&work), false);
        let info = placed
            .places
            .iter()
            .find(|info| info.place == servers)
            .expect("the item's place is named");
        assert!(
            info.writable,
            "a provider that writes places writes into them"
        );
        if let Some(count) = info.items {
            assert_eq!(count, 1, "a count is of the items directly in the place");
        }
        assert_eq!(remove(provider, item, None).outcome, Outcome::Done);
    }

    /// A write's `places` left out leaves where the item sits, a list moves it, and an empty list moves it to the
    /// top.
    ///
    /// # Panics
    ///
    /// When the provider breaks the contract.
    pub fn a_write_moves_an_item_between_places(provider: &dyn SecretProvider, setup: &Setup) {
        let provider = &Hosted::new(provider, setup);
        if !writes_places(provider) {
            return;
        }
        open(provider, setup);
        let item = "guacara-suite/places/move";
        let first = suite_place(&["First"]);
        let second = suite_place(&["Second"]);
        let places_now = || item_info(provider, item).expect("the item is there").places;
        assert_eq!(
            put_in(provider, item, vec![first.clone()]).outcome,
            Outcome::Done
        );
        assert_eq!(places_now(), core::slice::from_ref(&first));
        assert_eq!(
            put(provider, item, &[("password", "suite-other")]).outcome,
            Outcome::Done
        );
        assert_eq!(
            places_now(),
            core::slice::from_ref(&first),
            "places left out leave the item where it is"
        );
        assert_eq!(
            put_in(provider, item, vec![second.clone()]).outcome,
            Outcome::Done
        );
        assert_eq!(
            places_now(),
            core::slice::from_ref(&second),
            "a list moves it"
        );
        assert!(
            !listed_under(provider, &first, false)
                .iter()
                .any(|id| id == item)
        );
        assert!(
            listed_under(provider, &second, false)
                .iter()
                .any(|id| id == item)
        );
        assert_eq!(put_in(provider, item, Vec::new()).outcome, Outcome::Done);
        assert!(places_now().is_empty(), "an empty list moves it to the top");
        assert!(
            listed_under(provider, &Place::top(), false)
                .iter()
                .any(|id| id == item),
            "an item at the top is listed there"
        );
        assert_eq!(remove(provider, item, None).outcome, Outcome::Done);
    }

    /// An item written into two places is listed under each, and says both, the first first.
    ///
    /// # Panics
    ///
    /// When the provider breaks the contract.
    pub fn an_item_in_two_places_is_listed_under_both(
        provider: &dyn SecretProvider,
        setup: &Setup,
    ) {
        let provider = &Hosted::new(provider, setup);
        if !writes_places(provider) {
            return;
        }
        open(provider, setup);
        let item = "guacara-suite/places/two";
        let one = suite_place(&["One"]);
        let other = suite_place(&["Other", "Deeper"]);
        let written = put_in(provider, item, vec![one.clone(), other.clone()]);
        assert_eq!(written.outcome, Outcome::Done);
        assert!(
            listed_under(provider, &one, false)
                .iter()
                .any(|id| id == item)
        );
        assert!(
            listed_under(provider, &other, false)
                .iter()
                .any(|id| id == item)
        );
        assert_eq!(
            item_info(provider, item).expect("the item is there").places,
            [one, other],
            "both places, the main one first"
        );
        assert_eq!(remove(provider, item, None).outcome, Outcome::Done);
    }

    /// A segment that holds `/` (or `\`) is one segment: it comes back whole and is listed under as one place.
    ///
    /// # Panics
    ///
    /// When the provider breaks the contract.
    pub fn a_segment_holding_a_slash_comes_back_whole(
        provider: &dyn SecretProvider,
        setup: &Setup,
    ) {
        let provider = &Hosted::new(provider, setup);
        if !writes_places(provider) {
            return;
        }
        open(provider, setup);
        let item = "guacara-suite/places/slash";
        let place = suite_place(&["a/b", "c\\d"]);
        assert_eq!(
            put_in(provider, item, vec![place.clone()]).outcome,
            Outcome::Done
        );
        assert_eq!(
            item_info(provider, item).expect("the item is there").places,
            core::slice::from_ref(&place),
            "a segment comes back as it was written"
        );
        assert!(
            listed_under(provider, &place, false)
                .iter()
                .any(|id| id == item)
        );
        assert!(
            !listed_under(provider, &suite_place(&["a"]), true)
                .iter()
                .any(|id| id == item),
            "a slash inside a segment does not divide it"
        );
        let named = places_of(provider, None, true);
        assert!(named.places.iter().any(|info| info.place == place));
        assert_eq!(remove(provider, item, None).outcome, Outcome::Done);
    }

    /// Whatever a provider that keeps places holds (one that does not write them included): each place a listed
    /// item names, and each place above it, is among the places `places` answers, and the item is listed under it.
    ///
    /// # Panics
    ///
    /// When the provider breaks the contract.
    pub fn every_place_of_a_listed_item_is_a_place(provider: &dyn SecretProvider, setup: &Setup) {
        let provider = &Hosted::new(provider, setup);
        let info = provider.describe().expect("describe answers");
        if !info.can_place || !info.can_list {
            return;
        }
        open(provider, setup);
        let placed = places_of(provider, None, true);
        assert_eq!(
            placed.outcome,
            Outcome::Done,
            "an unlocked provider answers its places"
        );
        let known: Vec<&Place> = placed.places.iter().map(|info| &info.place).collect();
        assert!(
            !known.iter().any(|place| place.is_top()),
            "the top is not one of the places"
        );
        for item in listed_all(provider, &Listing::default(), 100) {
            for place in &item.places {
                assert!(!place.is_top(), "an item at the top names no place");
                let mut at = Some(place.clone());
                while let Some(here) = at.filter(|here| !here.is_top()) {
                    assert!(
                        known.contains(&&here),
                        "every place above an item is a place"
                    );
                    at = here.parent();
                }
                assert!(
                    listed_under(provider, place, false).contains(&item.id),
                    "an item is listed in each place it names"
                );
            }
        }
    }

    /// An action an item's listing names can be run and answers a lease, and a read under the lease works. When the
    /// check out is exclusive (`Setup::exclusive_leases`) it changes the item's status, and the action the item then
    /// offers, named with the lease, puts the status back and is done again for a lease already gone. When it is
    /// not, two check outs of one item hold two leases and leave the status as it was, and checking one in leaves
    /// the other reading. A provider that offers no actions is covered by
    /// [`a_slot_the_provider_does_not_offer_answers_unsupported`].
    ///
    /// # Panics
    ///
    /// When the provider breaks the contract.
    pub fn an_action_in_a_listing_runs_and_changes_the_status(
        provider: &dyn SecretProvider,
        setup: &Setup,
    ) {
        let provider = &Hosted::new(provider, setup);
        let info = provider.describe().expect("describe answers");
        let Some(lendable) = setup.lendable.as_deref() else {
            return;
        };
        assert!(
            info.can_act,
            "an item that offers actions needs a provider that acts"
        );
        open(provider, setup);

        let before = item_info(provider, lendable).expect("the item is there");
        let action = before
            .actions
            .first()
            .expect("the item offers an action")
            .name
            .clone();
        let acted = act_as(provider, acting(Some(lendable), &action));
        assert_eq!(
            acted.outcome,
            Outcome::Done,
            "an action the listing names runs"
        );
        let after = acted
            .item
            .clone()
            .expect("an action answers the item as it is after");
        let lease = acted.lease.clone().expect("a check out answers a lease");
        let back = after
            .actions
            .iter()
            .find(|offered| offered.name != action)
            .expect("the item then offers the action that gives it back")
            .name
            .clone();
        let read_under = |lease: &Secret<String>| {
            read_as(
                provider,
                Reading {
                    lease: Some(lease.clone()),
                    ..reading(lendable, &[])
                },
            )
        };
        let check_in = |lease: &Secret<String>| {
            act_as(
                provider,
                Acting {
                    lease: Some(lease.clone()),
                    ..acting(Some(lendable), &back)
                },
            )
        };

        if setup.exclusive_leases {
            assert_ne!(
                after.status, before.status,
                "an exclusive check out changes the status"
            );
            assert_eq!(
                item_info(provider, lendable)
                    .expect("the item is there")
                    .status,
                after.status,
                "a listing says the status the action left"
            );
            assert_eq!(
                read_under(&lease).outcome,
                Outcome::Done,
                "a read under the lease works"
            );
            for _ in 0..2 {
                assert_eq!(
                    check_in(&lease).outcome,
                    Outcome::Done,
                    "checking in a lease is done, and done again"
                );
            }
            assert_eq!(
                item_info(provider, lendable)
                    .expect("the item is there")
                    .status,
                before.status,
                "the action offered after puts the status back"
            );
            return;
        }

        assert_eq!(
            after.status, before.status,
            "a check out that is not exclusive leaves the status"
        );
        let second = act_as(provider, acting(Some(lendable), &action));
        assert_eq!(second.outcome, Outcome::Done, "a second check out is done");
        let other = second.lease.clone().expect("it answers a lease of its own");
        assert_ne!(
            lease.expose(),
            other.expose(),
            "two check outs hold two leases"
        );
        assert_eq!(read_under(&lease).outcome, Outcome::Done);
        assert_eq!(read_under(&other).outcome, Outcome::Done);
        assert_eq!(check_in(&lease).outcome, Outcome::Done);
        assert_eq!(
            read_under(&other).outcome,
            Outcome::Done,
            "a lease still held reads after another is checked in"
        );
        assert_eq!(check_in(&other).outcome, Outcome::Done);
    }

    /// An action of the provider itself is named in its state and runs with no item.
    ///
    /// # Panics
    ///
    /// When the provider breaks the contract.
    pub fn a_provider_level_action_runs(provider: &dyn SecretProvider, setup: &Setup) {
        let provider = &Hosted::new(provider, setup);
        let Some((name, input)) = &setup.provider_action else {
            return;
        };
        assert!(
            provider.describe().expect("describe answers").can_act,
            "a provider with an action of its own acts"
        );
        open(provider, setup);
        let state = state_with(provider, &NoHost).expect("state answers");
        assert!(
            state.actions.iter().any(|action| &action.name == name),
            "the provider's own action is named in its state"
        );
        let request = Acting {
            input: input.clone(),
            ..acting(None, name)
        };
        let acted = act_as(provider, request);
        assert_eq!(
            acted.outcome,
            Outcome::Done,
            "an action of the provider runs with no item"
        );
        open(provider, setup);
    }

    /// A slot the description does not claim answers the unsupported status, not another fault and not data.
    ///
    /// # Panics
    ///
    /// When the provider breaks the contract.
    pub fn a_slot_the_provider_does_not_offer_answers_unsupported(
        provider: &dyn SecretProvider,
        setup: &Setup,
    ) {
        let provider = &Hosted::new(provider, setup);
        let info = provider.describe().expect("describe answers");
        if !info.can_lock {
            assert_eq!(
                state_with(provider, &NoHost).expect("state answers").state,
                LockState::Unlocked,
                "a provider that cannot lock is unlocked"
            );
            let error = lock_with(provider, &NoHost).expect_err("it cannot lock");
            assert!(is_unsupported(&error), "lock is unsupported");
            let request = Unlocking {
                caller: caller(),
                ..Unlocking::default()
            };
            let error = provider
                .unlock(request, &NoHost)
                .expect_err("it cannot unlock");
            assert!(is_unsupported(&error), "unlock is unsupported");
        }
        open(provider, setup);
        if !info.can_list {
            let error = provider
                .list(Listing::default(), &NoHost)
                .expect_err("it cannot list");
            assert!(is_unsupported(&error), "list is unsupported");
        }
        if !info.can_look {
            let error = provider
                .look(Looking::default(), &NoHost)
                .expect_err("it cannot look");
            assert!(is_unsupported(&error), "look is unsupported");
        }
        if !info.can_write {
            let error = provider
                .write(
                    writing("guacara-suite/unsupported", &[("password", "x")]),
                    &NoHost,
                )
                .expect_err("it cannot write");
            assert!(is_unsupported(&error), "write is unsupported");
            let request = Removing {
                item: "guacara-suite/unsupported".to_string(),
                ..Removing::default()
            };
            let error = provider
                .remove(request, &NoHost)
                .expect_err("it cannot remove");
            assert!(is_unsupported(&error), "remove is unsupported");
        }
        if !info.can_act {
            let error = provider
                .act(
                    acting(Some("guacara-suite/unsupported"), "check_out"),
                    &NoHost,
                )
                .expect_err("it cannot act");
            assert!(is_unsupported(&error), "act is unsupported");
        }
        if !info.can_place {
            let error = provider
                .places(Placing::new(caller()), &NoHost)
                .expect_err("it keeps no places");
            assert!(is_unsupported(&error), "places is unsupported");
        }
        if !info.can_sign {
            let error = provider
                .sign(Signing::new(NOBODY, b"x", caller()), &NoHost)
                .expect_err("it does not sign");
            assert!(is_unsupported(&error), "sign is unsupported");
        }
        if !info.can_tell_vaults {
            let error = provider
                .vaults(Vaulting::new(caller()), &NoHost)
                .expect_err("it tells no vaults");
            assert!(is_unsupported(&error), "vaults is unsupported");
        }
        if !info.can_hold {
            let error = provider
                .hold(holding(NOBODY, HoldAct::See, HoldPurpose::Use), &NoHost)
                .expect_err("its items cannot be held");
            assert!(is_unsupported(&error), "hold is unsupported");
        }
        if !info.can_watch {
            let error = provider
                .watch(Watching::default(), &NoHost)
                .expect_err("it does not tell of changes");
            assert!(is_unsupported(&error), "watch is unsupported");
        }
    }

    fn holding(item: &str, act: HoldAct, purpose: HoldPurpose) -> Holding {
        Holding {
            caller: caller(),
            ..Holding::new(item, act, purpose)
        }
    }

    fn hold(provider: &dyn SecretProvider, request: Holding) -> Held {
        let answer = provider.hold(request, &NoHost).expect("hold answers");
        Held::from_answer(&answer).expect("a hold answers a Held")
    }

    fn put_holding(provider: &dyn SecretProvider, item: &str, hold: &Secret<String>) -> Outcome {
        let mut request = writing(item, &[("password", "suite-renewed")]);
        request.hold = Some(hold.clone());
        write_as(provider, request).outcome
    }

    /// Whether the suite can ask for holds here: the provider offers them, and writes items to hold.
    fn holds(provider: &dyn SecretProvider) -> bool {
        let info = provider.describe().expect("describe answers");
        info.can_hold && info.can_write
    }

    /// While somebody renews an item it is read and used on, and written or removed only for that hold; a hold given back or
    /// ended is worth nothing, however the item stands. A provider whose items cannot be held is not asked.
    ///
    /// # Panics
    ///
    /// When the provider breaks the contract.
    pub fn one_at_a_time_renews_an_item(provider: &dyn SecretProvider, setup: &Setup) {
        use HoldAct::{Extend, Free, Release, See, Take};
        use HoldPurpose::{Renew, Use};
        let provider = &Hosted::new(provider, setup);
        if !holds(provider) {
            return;
        }
        open(provider, setup);
        let item = "guacara-suite/held";
        let missing = hold(provider, holding(NOBODY, Take, Renew));
        assert_eq!(missing.outcome, Outcome::Missing);
        assert_eq!(
            put(provider, item, &[("password", "suite-1")]).outcome,
            Outcome::Done
        );
        assert!(hold(provider, holding(item, See, Use)).holders.is_empty());

        let mut taking = holding(item, Take, Renew);
        taking.holder = Some("the first".to_string());
        let first = hold(provider, taking);
        assert_eq!(first.outcome, Outcome::Done);
        assert!(first.ends_in.is_some_and(|left| left > 0));
        assert_eq!(first.holders.len(), 1);
        assert!(first.holders[0].name.contains("the first"));
        let first = first.hold.expect("a hold taken is told");

        let second = hold(provider, holding(item, Take, Renew));
        assert_eq!(second.outcome, Outcome::Waiting, "one at a time renews it");
        assert!(second.hold.is_none());
        assert_eq!(
            second.holders.len(),
            1,
            "who waits is told who has it and until when"
        );

        // Whoever uses it is not in the way, nor kept from it.
        let using = hold(provider, holding(item, Take, Use));
        assert_eq!(using.outcome, Outcome::Done);
        let using = using.hold.expect("a hold taken is told");
        assert_eq!(read(provider, item, &["password"]).outcome, Outcome::Done);

        assert_eq!(
            put(provider, item, &[("password", "suite-2")]).outcome,
            Outcome::Waiting,
            "a write that names no hold waits"
        );
        assert_eq!(put_holding(provider, item, &using), Outcome::Waiting);
        assert_eq!(remove(provider, item, None).outcome, Outcome::Waiting);
        let kept = read(provider, item, &["password"]);
        assert_eq!(value_of(&kept, "password"), Some("suite-1"));

        let extended = hold(provider, holding(item, Extend, Renew).naming(first.clone()));
        assert_eq!(extended.outcome, Outcome::Done);
        assert_eq!(put_holding(provider, item, &first), Outcome::Done);
        let kept = read(provider, item, &["password"]);
        assert_eq!(value_of(&kept, "password"), Some("suite-renewed"));

        for hold_of in [&first, &using] {
            for _ in 0..2 {
                let released = hold(
                    provider,
                    holding(item, Release, Use).naming(hold_of.clone()),
                );
                assert_eq!(released.outcome, Outcome::Done, "also one already gone");
            }
        }
        assert_eq!(
            put_holding(provider, item, &first),
            Outcome::Conflict,
            "a hold that is gone writes nothing"
        );
        let late = hold(provider, holding(item, Extend, Renew).naming(first));
        assert_eq!(late.outcome, Outcome::Conflict, "and is not made again");

        let again = hold(provider, holding(item, Take, Renew));
        assert_eq!(again.outcome, Outcome::Done);
        let mut freeing = holding(item, Free, Renew);
        freeing.id = Some(again.holders[0].id.clone());
        assert_eq!(hold(provider, freeing).outcome, Outcome::Done);
        let gone = again.hold.expect("a hold taken is told");
        assert_eq!(put_holding(provider, item, &gone), Outcome::Conflict);
        assert_eq!(remove(provider, item, None).outcome, Outcome::Done);
    }

    /// An item whose public field `uses_at_once` holds a number is used by no more than that at once, and one without it by
    /// any number. A provider whose items cannot be held is not asked.
    ///
    /// # Panics
    ///
    /// When the provider breaks the contract.
    pub fn an_item_says_how_many_use_it_at_once(provider: &dyn SecretProvider, setup: &Setup) {
        use HoldPurpose::Use;
        let provider = &Hosted::new(provider, setup);
        if !holds(provider) {
            return;
        }
        open(provider, setup);
        let item = "guacara-suite/used";
        let mut request = writing(item, &[("password", "suite-1")]);
        let mut two = Field::new(USES_AT_ONCE, "2");
        two.public = true;
        request.fields.push(two);
        assert_eq!(write_as(provider, request).outcome, Outcome::Done);

        let first = hold(provider, holding(item, HoldAct::Take, Use));
        let second = hold(provider, holding(item, HoldAct::Take, Use));
        assert!(first.outcome.is_done() && second.outcome.is_done());
        assert_eq!(second.uses_at_once, Some(2));
        let third = hold(provider, holding(item, HoldAct::Take, Use));
        assert_eq!(third.outcome, Outcome::Waiting);
        assert_eq!(third.holders.len(), 2);

        let first = first.hold.expect("a hold taken is told");
        hold(provider, holding(item, HoldAct::Release, Use).naming(first));
        let third = hold(provider, holding(item, HoldAct::Take, Use));
        assert_eq!(third.outcome, Outcome::Done, "one that was given back");
        assert_eq!(
            remove(provider, item, None).outcome,
            Outcome::Done,
            "using it keeps nobody from changing it"
        );
        put(provider, item, &[("password", "suite-2")]);
        let anew = hold(provider, holding(item, HoldAct::See, Use));
        assert!(anew.holders.is_empty(), "a new item has nobody's holds");
        assert_eq!(remove(provider, item, None).outcome, Outcome::Done);
    }

    /// Two that take an item to renew it at the same moment: one has it, and the other waits.
    ///
    /// # Panics
    ///
    /// When the provider breaks the contract.
    pub fn two_that_take_an_item_at_once_leave_one_holding_it(
        provider: &dyn SecretProvider,
        setup: &Setup,
    ) {
        let provider = &Hosted::new(provider, setup);
        if !holds(provider) {
            return;
        }
        open(provider, setup);
        let item = "guacara-suite/race-hold";
        put(provider, item, &[("password", "suite-1")]);
        let gate = Barrier::new(2);
        let take = || {
            gate.wait();
            hold(provider, holding(item, HoldAct::Take, HoldPurpose::Renew))
        };
        let held = std::thread::scope(|scope| {
            let (one, other) = (scope.spawn(take), scope.spawn(take));
            [one, other].map(|taker| taker.join().expect("a taker finishes"))
        });
        let done = held.iter().filter(|held| held.outcome.is_done()).count();
        assert_eq!(done, 1, "one of the two has it");
        assert!(held.iter().any(|held| held.outcome == Outcome::Waiting));
        let hold = held.into_iter().find_map(|held| held.hold);
        let request = Removing {
            item: item.to_string(),
            hold,
            ..Removing::default()
        };
        let removed = provider.remove(request, &NoHost).expect("remove answers");
        assert_eq!(removed.outcome, Outcome::Done);
    }

    /// A watch answers with the items that are not at the revision known, with no value, and with none when all are. A
    /// provider that does not tell of changes is not asked.
    ///
    /// # Panics
    ///
    /// When the provider breaks the contract.
    pub fn a_watch_tells_which_item_changed(provider: &dyn SecretProvider, setup: &Setup) {
        let provider = &Hosted::new(provider, setup);
        let info = provider.describe().expect("describe answers");
        if !(info.can_watch && info.can_write) {
            return;
        }
        open(provider, setup);
        let (item, other) = ("guacara-suite/watched", "guacara-suite/watched-too");
        let known = [item, other]
            .map(|id| Known::new(id, put(provider, id, &[("password", "suite-1")]).revision));
        if known.iter().all(|known| known.revision.is_some()) {
            let watch = |wait_ms| {
                let request = Watching {
                    items: known.to_vec(),
                    wait_ms,
                    caller: caller(),
                };
                let watched = provider.watch(request, &NoHost).expect("watch answers");
                assert_eq!(watched.outcome, Outcome::Done);
                watched.news
            };
            assert!(watch(None).is_empty());
            assert!(watch(Some(50)).is_empty(), "the time is up");
            let now = put(provider, item, &[("password", "suite-2")]).revision;
            let news = watch(Some(5_000));
            assert_eq!(news.len(), 1, "only the one that changed");
            assert_eq!((news[0].item.as_str(), news[0].gone), (item, false));
            assert_eq!(news[0].revision, now);
            assert_eq!(remove(provider, item, None).outcome, Outcome::Done);
            assert!(watch(Some(5_000)).iter().any(|news| news.gone));
        } else {
            remove(provider, item, None);
        }
        remove(provider, other, None);
    }

    /// A provider that signs answers missing for an item it does not hold and refuses SHA-1; each key item it lists
    /// says its public key in a public field and signs, with the algorithm and the signature both there. A provider
    /// that does not sign is not asked.
    ///
    /// # Panics
    ///
    /// When the provider breaks the contract.
    pub fn a_key_that_signs_says_its_public_key(provider: &dyn SecretProvider, setup: &Setup) {
        let provider = &Hosted::new(provider, setup);
        let info = provider.describe().expect("describe answers");
        if !info.can_sign {
            return;
        }
        open(provider, setup);
        assert_eq!(sign(provider, NOBODY, None).outcome, Outcome::Missing);
        if !info.can_list {
            return;
        }
        for item in list_as(provider, Listing::default())
            .items
            .iter()
            .filter(|item| item.kind == "key")
        {
            let public = item.fields.iter().find(|field| field.name == PUBLIC_KEY);
            assert!(
                public.is_some_and(|field| field.public),
                "a key that signs says its public key in a public field"
            );
            let signed = sign(provider, &item.id, None);
            assert_eq!(signed.outcome, Outcome::Done);
            assert!(signed.algorithm.is_some_and(|name| !name.is_empty()));
            assert!(signed.signature.is_some_and(|bytes| !bytes.is_empty()));
            for sha1 in ["ssh-rsa", "ssh-dss"] {
                let refused = sign(provider, &item.id, Some(sha1));
                assert_eq!(refused.outcome, Outcome::Refused, "{sha1} uses SHA-1");
                assert!(refused.signature.is_none());
            }
        }
    }

    fn sign(provider: &dyn SecretProvider, item: &str, algorithm: Option<&str>) -> Signed {
        let mut signing = Signing::new(item, b"what the suite signs", caller());
        signing.algorithm = algorithm.map(str::to_string);
        provider.sign(signing, &NoHost).expect("sign answers")
    }

    /// What `host` runs is never quoted: given a host whose program fails and writes [`PROGRAM_SECRET`] on its
    /// error stream (see [`NoisyHost`]), no answer's `why`, no state and no error message holds it. A provider that
    /// runs no program passes without the host being called.
    ///
    /// # Panics
    ///
    /// When some answer quotes the program's output.
    pub fn why_never_quotes_a_programs_output(
        provider: &dyn SecretProvider,
        host: &dyn Host,
        setup: &Setup,
    ) {
        let info = provider.describe().expect("describe answers");
        open(provider, setup);
        let mut seen: Vec<String> = Vec::new();
        fn keep<T: core::fmt::Debug>(seen: &mut Vec<String>, answer: Result<T, ProviderError>) {
            match answer {
                Ok(answer) => seen.push(format!("{answer:?}")),
                Err(error) => seen.push(error.message().to_string()),
            }
        }
        keep(&mut seen, state_with(provider, host));
        keep(
            &mut seen,
            provider
                .read(reading(NOBODY, &["password"]), host)
                .map(|a| Read::from_answer(&a)),
        );
        keep(&mut seen, provider.list(Listing::default(), host));
        keep(
            &mut seen,
            provider.look(
                Looking {
                    item: NOBODY.to_string(),
                    caller: caller(),
                },
                host,
            ),
        );
        keep(
            &mut seen,
            provider
                .write(writing("guacara-suite/quiet", &[("password", "x")]), host)
                .map(|a| Written::from_answer(&a)),
        );
        keep(
            &mut seen,
            provider.remove(
                Removing {
                    item: "guacara-suite/quiet".to_string(),
                    ..Removing::default()
                },
                host,
            ),
        );
        keep(
            &mut seen,
            provider
                .act(acting(Some(NOBODY), "check_out"), host)
                .map(|a| Acted::from_answer(&a)),
        );
        if info.can_lock {
            keep(&mut seen, lock_with(provider, host));
            keep(
                &mut seen,
                provider
                    .unlock(
                        Unlocking {
                            secret: Some("suite-wrong-secret".to_string().into()),
                            caller: caller(),
                            ..Unlocking::default()
                        },
                        host,
                    )
                    .map(|a| Unlocked::from_answer(&a)),
            );
        }
        open(provider, setup);
        for text in &seen {
            assert!(
                !text.contains(PROGRAM_SECRET),
                "an answer quoted what a program wrote"
            );
        }
    }
}
