# `guacara-api` — API header

Header-file-style reference for the `guacara-api` crate: every public item with its signature, contract and
gotchas, so the crate can be used without reading its source. It ships inside the package and is self-contained.
Development documentation lives with the source at <https://github.com/Boriken-Dev/guacara>.

| Feature | Adds | Default |
| --- | --- | --- |
| `testing` | `testing::{NoHost, NoisyHost, SharedHost, Setup, suite, plugin_library}` | off |

MSRV 1.89, edition 2024. `no_std` with `alloc`. A default build depends on `guatiao` (feature `provider`) and
`percent-encoding`. The crate forbids `unsafe`.

Imports: the root re-exports `guatiao` (a provider names Guatiao only through it), `Answer`, `Host`,
`SecretProvider`, every model, `Reference`, `ReferenceError`, `SettingUse`, `PREFIX` and `KINDS`. Public modules: `answer`,
`error`, `hold`, `kept`, `kinds`, `model`, `question`, `reference` and, with `testing`, `testing`.

## Constants (crate root)

```rust
pub const PREFIX: &str = "guacara";
pub const KINDS: &[guatiao::library::kind::Describe];  // both kinds, for kind_document(KINDS)
```

| Kind | `NAME` | `OBJECT` | `FLOOR_HASH` |
| --- | --- | --- | --- |
| `dyn SecretProvider` | `guacara_secrets` | no | 1921809744 |
| `dyn Host` | `guacara_host` | yes | 3604731069 |

**Each kind is one generation until a release.** A new slot is appended with a default body, so a provider without it
compiles unchanged. Any change to a slot changes the floor hash, and a provider built before it is refused at load
with that reason: build both sides from one revision. The hash covers the spelling of signatures, not the fields of
the models, which grow by fields that default; `tests/contract.rs` pins the hashes and the models' required keys.

`include/guacara.kinds.json` is the kinds' description and `include/guacara.schemas.json` holds each model's schema
by name (for script SDKs); the contract test compares both with this build, and
`GUACARA_WRITE_KINDS=1 cargo test -p guacara-api --features testing --test contract` regenerates them.

## The kinds (`guacara_api::kinds`)

Every call blocks: a host calls from a thread of its own. A slot marked sensitive answers a `Value` built in
wiped memory.

```rust
#[guatiao::kind(object, name = "guacara_host")]
pub trait Host: Send + Sync {
    #[sensitive] fn run(&self, run: Run) -> Result<Value, ProviderError>; // a Ran as a Value; required
    #[sensitive] fn fetch(&self, fetch: Fetch) -> Result<Value, ProviderError>; // a Fetched; default: unsupported ("no network")
    #[sensitive] fn carry(&self, carry: Carry) -> Result<Value, ProviderError>; // a Carried; default: unsupported
    #[sensitive] fn file(&self, filing: Filing) -> Result<Value, ProviderError>; // a Filed; default: unsupported
}

#[guatiao::kind(name = "guacara_secrets")]
pub trait SecretProvider: Send + Sync {
    fn describe(&self) -> Result<ProviderInfo, ProviderError>;                       // required; cheap, stable
    #[sensitive] fn read(&self, request: Reading, host: &dyn Host) -> Result<Value, ProviderError>;   // a Read; required
    fn state(&self, request: Stating, host: &dyn Host) -> Result<Lock, ProviderError>; // default: unlocked
    #[sensitive] fn unlock(&self, request: Unlocking, host: &dyn Host) -> Result<Value, ProviderError>; // an Unlocked; default: unsupported
    fn lock(&self, request: Locking, host: &dyn Host) -> Result<Lock, ProviderError>; // default: unsupported
    fn list(&self, request: Listing, host: &dyn Host) -> Result<Listed, ProviderError>;    // default: unsupported
    fn look(&self, request: Looking, host: &dyn Host) -> Result<Looked, ProviderError>;    // default: unsupported
    #[sensitive] fn write(&self, request: Writing, host: &dyn Host) -> Result<Value, ProviderError>;  // a Written; default: unsupported
    fn remove(&self, request: Removing, host: &dyn Host) -> Result<Written, ProviderError>;  // default: unsupported
    #[sensitive] fn act(&self, request: Acting, host: &dyn Host) -> Result<Value, ProviderError>;     // an Acted; default: unsupported
    fn places(&self, request: Placing, host: &dyn Host) -> Result<Placed, ProviderError>; // default: unsupported
    fn sign(&self, request: Signing, host: &dyn Host) -> Result<Signed, ProviderError>; // default: unsupported; for a provider whose keys cannot be read
    fn vaults(&self, request: Vaulting, host: &dyn Host) -> Result<Vaulted, ProviderError>; // default: unsupported; opens nothing, asks nobody
    #[sensitive] fn hold(&self, request: Holding, host: &dyn Host) -> Result<Value, ProviderError>;   // a Held; default: unsupported; never waits
    fn watch(&self, request: Watching, host: &dyn Host) -> Result<Watched, ProviderError>; // default: unsupported; for a provider that hears of changes
}
```

Slot order is as listed. One instance is one configuration of one provider. What is not a fault is an `Outcome` in
the answer; a `ProviderError` is a fault. A provider never opens a prompt and never waits for a person inside a
call: with `caller.attended`, `unlock` with no secret on a provider whose `Lock::takes_secret` is false asks the
system to show its own window and answers `Waiting` at once, and the host watches `state`; unattended, it answers
`Locked` with `needs_person` and shows nothing. A slot a
provider does not offer answers `unsupported`; `describe`'s `can_*` flags say which, and the contract suite holds
the two to agree in both directions. A secret that does not unlock is answered `Refused` as data, not a fault, and
leaves the provider locked. A check and the write it guards are one step that holds a lock between the processes
sharing a store.

## Models (`guacara_api::model`)

Every model derives `ToValue`, `FromValue`, `Schema`, `Debug` and, where its fields allow, `Clone`; each is `#[non_exhaustive]`, so outside this crate
a model is built with its constructors and its pub fields are assigned. Models grow by fields that default. Every
secret is a `Secret<String>`: it prints as `[redacted]`, its schema is sensitive and it is wiped when dropped.
`Debug` of no model prints a value.

**No answer defaults how it ended.** `outcome` is a required key of `Read`, `Listed`, `Looked`, `Written`, `Acted`
and `Unlocked`, and `state` of `Lock`; an answer without it fails to decode. `Outcome` and `LockState` have no
`Default`. Those answers have constructors (`Read::of`, `Read::not`, `Read::unchanged`, `Listed::of`, `Listed::not`,
`Looked::of`, `Looked::not`, `Written::done`, `Written::not`, `Acted::done`, `Acted::not`, `Unlocked::done`,
`Unlocked::not`, `Lock::unlocked`, `Lock::locked`, `Lock::unavailable`) and no `Default`.

```rust
#[non_exhaustive] pub enum Outcome {
    Done, Missing /* the item is not there */, Locked, Unavailable /* not on this system */,
    Unreachable /* not just now: try again later */, Waiting, Refused, Conflict, NeedsInput,
    Ambiguous /* several items answer the name: ids in `matches` */,
    Unsupported /* the vault at the other end of a link cannot do this; a provider here fails with `unsupported` */,
    Sealed /* kept under a key this vault does not hold; ItemInfo::sealed_for says who can read it */,
    Unknown(String) /* a word this build does not know: kept, written back, not done */ }  // snake_case words
Outcome::is_done(&self) -> bool
pub enum LockState { Unlocked, Locked, Unavailable,
    Unknown(String) /* a word this build does not know: kept, does not answer now */ }  // non_exhaustive, snake_case
LockState::is_unlocked(&self) -> bool
pub struct Stating { pub caller: Caller }   // Default;  Stating::new(caller)
pub struct Locking { pub caller: Caller }   // Default;  Locking::new(caller)

pub struct Caller { pub who: String, pub on_behalf: Option<String>, pub purpose: Option<String>,
                    pub seconds: Option<u64>, pub deadline_ms: Option<u64>, pub attended: bool,
                    pub through: Vec<String> /* of a request over a link: the ids it came through, who asked first at the front; the last alone was proven */ }
Caller::new(who: impl Into<String>) -> Caller          // all of it is the host's claim

pub struct ProviderInfo { pub title: String, pub description: Option<String>, pub can_list: bool, pub can_look: bool,
                          pub can_write: bool, pub can_lock: bool, pub can_act: bool, pub write_options: Option<Value>,
                          pub can_place: bool /* places answers */, pub can_write_places: bool /* Writing::places taken */,
                          pub can_sign: bool /* sign answers */, pub relays: bool /* its answers are another machine's: served on only where the instance's `passes_on` says so */,
                          pub can_tell_vaults: bool /* vaults answers */,
                          pub can_hold: bool /* hold answers */, pub can_watch: bool /* watch answers */ }
ProviderInfo::new(title: impl Into<String>) -> ProviderInfo      // reads only; write_options is the schema of Writing::options

pub struct Lock { pub state: LockState /* required */, pub why: Option<String>, pub takes_secret: bool,
                  pub locks_in: Option<u64>, pub actions: Vec<ActionInfo> /* of the provider itself */ }
Lock::unlocked();  Lock::locked(why, takes_secret: bool);  Lock::unavailable(why);  Lock::with_actions(self, Vec<ActionInfo>)

pub struct Unlocking { pub secret: Option<Secret<String>>, pub input: Option<Value> /* sensitive */,
                       pub token: Option<Secret<String>>, pub caller: Caller }        // Default
pub struct Unlocked { pub outcome: Outcome, pub why: Option<String>, pub lock: Option<Lock>, pub form: Option<Value>,
                      pub token: Option<Secret<String>>, pub needs_person: bool }
Unlocked::done(lock: Lock);  Unlocked::not(outcome, why)

pub struct Field { pub name: String, pub value: Secret<String>, pub kind: Option<String>, pub public: bool,
                   pub encoding: Option<String>, pub expires_in: Option<u64> }       // name and value required
Field::new(name, value) -> Field                       // secret, kind and encoding absent
pub struct FieldInfo { pub name: String, pub kind: String, pub public: bool, pub main: bool, pub encoding: Option<String> }
FieldInfo::new(name, kind) -> FieldInfo                // secret, not main
pub struct ActionInfo { pub name: String, pub title: Option<String>, pub form: Option<Value>, pub needs_approval: bool }
pub struct ItemInfo { pub id: String, pub title: Option<String>, pub kind: String, pub fields: Vec<FieldInfo>,
                      pub hosts: Vec<String>, pub revision: Option<String>, pub status: Option<String>,
                      pub status_ends_in: Option<u64>, pub actions: Vec<ActionInfo>, pub foreign: bool,
                      pub places: Vec<Place> /* none: the top; the first is the main one */,
                      pub username: Option<String> /* the value of a public field, never of a secret one */,
                      pub expires_at: Option<String> /* of the public field of that name */,
                      pub sealed_for: Vec<String> /* who can open it when this vault cannot; else empty */ }
ItemInfo::new(id, kind);  .with_title(Option<String>);  .with_username(Option<String>);
.with_fields(Vec<FieldInfo>, hosts: Vec<String>);
.has_id(&self, asked: &str) -> bool                   // letter for letter; a provider may find an item by its title
.with_revision(impl Into<String>);  .with_status(Option<String>, ends_in: Option<u64>, Vec<ActionInfo>);
.with_expires_at(Option<String>);  .sealed_for(Vec<String>);  .with_places(Vec<Place>);  .is_in(&self, under: &Place, deep: bool) -> bool   // no places sits at the top

pub struct Place { pub segments: Vec<String> }        // Default (the top), Eq, Ord, Hash, Display
Place::new(segments: impl IntoIterator<Item: Into<String>>) -> Place   // empty segments left out
Place::top();  Place::parse(text: &str) -> Place      // for people: splits on `/`, `\/` a slash, `\\` a backslash
.is_top();  .parent() -> Option<Place>;  .name() -> Option<&str>;  .holds(&Place) -> bool;  .admits(&Place, deep) -> bool
Place::tidy(Vec<Place>) -> Vec<Place>                 // no empty segment, no repeat, no top: what a provider keeps
pub struct PlaceInfo { pub place: Place, pub title: Option<String> /* when not the last segment */,
                       pub kind: Option<String> /* folder, organisation, collection, ... */, pub writable: bool,
                       pub items: Option<u64> /* directly in it, when cheap */ }
PlaceInfo::new(place)
pub struct Placing { pub under: Option<Place> /* absent: the top */, pub deep: bool, pub caller: Caller }   // Default
Placing::new(caller);  .admits(&self, &Place) -> bool  // beneath `under`, never it; directly unless deep
pub struct Placed  { pub outcome: Outcome, pub why: Option<String>, pub places: Vec<PlaceInfo>, pub needs_person: bool }
Placed::of(Vec<PlaceInfo>);  Placed::not(outcome, why)
Placed::gathered(&Placing, items: impl IntoIterator<Item = &[Place]>, known: impl IntoIterator<Item = Place>,
                 writable: bool) -> Placed            // folders from items' places and empty ones, parents included

pub struct Vaulting { pub caller: Caller }            // Default; Vaulting::new(caller)
pub struct VaultInfo { pub name: String /* item ids begin with it and a `/`; empty: the provider is one vault */,
                       pub title: Option<String>, pub state: LockState, pub may: Vec<String> /* open words */,
                       pub id: Option<String> /* the same wherever it is kept; absent when not sure */,
                       pub revision: Option<String> /* another after every change */, pub changed_at: Option<u64> /* unix seconds */ }
VaultInfo::new(name, state);  .allowing(acts);  .allows(act) -> bool;  .is_same(&VaultInfo) -> bool  // both say one id and one revision
VaultInfo::{READ, USE, ADD, CHANGE, REMOVE}           // "read", "use" (without seeing it), "add", "change", "remove"; unknown: allows nothing
pub struct Vaulted { pub outcome: Outcome, pub why: Option<String>, pub vaults: Vec<VaultInfo> }
Vaulted::of(Vec<VaultInfo>);  Vaulted::not(outcome, why)
// `may`, `id` and `revision` are told, not proven: a form is drawn and rows are joined by them, each request is decided where the vault is

pub struct Listing { pub query: Option<String>, pub host: Option<String>, pub after: Option<String>,
                     pub limit: Option<u32>, pub caller: Caller, pub under: Option<Place>, pub deep: bool }
Listing::admits(&self, &ItemInfo) -> bool             // `query`, `host`, `under` and `deep`, all of them: a provider's one test
pub struct Listed  { pub outcome: Outcome, pub why: Option<String>, pub items: Vec<ItemInfo>,
                     pub next: Option<String>, pub needs_person: bool }
pub struct Looking { pub item: String, pub caller: Caller }
pub struct Looked  { pub outcome: Outcome, pub why: Option<String>, pub item: Option<ItemInfo>,
                     pub matches: Vec<String>, pub needs_person: bool }

pub struct Reading { pub item: String, pub fields: Vec<String>, pub lease: Option<Secret<String>>,
                     pub unless_revision: Option<String>, pub caller: Caller }
pub struct Read { pub outcome: Outcome, pub why: Option<String>, pub fields: Vec<Field>, pub revision: Option<String>,
                  pub lease: Option<Secret<String>>, pub unchanged: bool, pub expires_in: Option<u64>,
                  pub ask_again_in: Option<u64>, pub needs_person: bool }
Read::of(Vec<Field>);  Read::not(outcome, why);  Read::unchanged(revision);
Read::with_revision(self, revision, lease: Option<Secret<String>>, expires_in: Option<u64>);  Read::needing_a_person(self)

pub struct Writing { pub item: Option<String>, pub title: Option<String>, pub kind: Option<String>,
                     pub hosts: Option<Vec<String>>, pub options: Option<Value> /* sensitive */, pub fields: Vec<Field>,
                     pub drop: Vec<String>, pub create_only: bool, pub expect: Option<String>, pub caller: Caller,
                     pub places: Option<Vec<Place>> /* absent leaves, empty: to the top */,
                     pub hold: Option<Secret<String>> /* the hold to renew it, when there is one */ }
pub struct Removing { pub item: String, pub expect: Option<String>, pub caller: Caller, pub hold: Option<Secret<String>> }
pub struct Written { pub outcome: Outcome, pub why: Option<String>, pub revision: Option<String>,
                     pub item: Option<String>, pub needs_person: bool }
Written::done(item: Option<String>, revision: Option<String>);  Written::not(outcome, why, revision: Option<String>)

pub struct Acting { pub item: Option<String>, pub action: String, pub input: Option<Value> /* sensitive */,
                    pub token: Option<Secret<String>>, pub lease: Option<Secret<String>>, pub caller: Caller }
pub struct Acted  { pub outcome: Outcome, pub why: Option<String>, pub item: Option<ItemInfo>, pub form: Option<Value>,
                    pub token: Option<Secret<String>>, pub lease: Option<Secret<String>>,
                    pub lease_ends_in: Option<u64>, pub needs_person: bool }
Acted::done(item: Option<ItemInfo>);  Acted::not(outcome, why, item: Option<ItemInfo>);
Acted::with_lease(self, Option<Secret<String>>, ends_in: Option<u64>)

pub const PRIVATE_KEY: &str = "private_key"; pub const PUBLIC_KEY: &str = "public_key";   // guacara_api::model: a `key` item's fields
pub const EXPIRES_AT: &str = "expires_at"; pub const USES_AT_ONCE: &str = "uses_at_once";   // guacara_api::model: public fields of a login that is held
pub const USERNAME: &str = "username";                 // a `login` item's; public, it is the item's `username` in a listing
pub struct Signing { pub item: String, pub data: Buffer, pub algorithm: Option<String> /* SSH name; absent: the key's own */,
                     pub lease: Option<Secret<String>>, pub caller: Caller }           // Default
Signing::new(item, data: &[u8], caller);  .with_algorithm(name)
pub struct Signed { pub outcome: Outcome, pub why: Option<String>, pub algorithm: Option<String>,
                    pub signature: Option<Buffer> /* as SSH encodes that algorithm's */, pub needs_person: bool }
Signed::of(algorithm, signature: &[u8]);  Signed::not(outcome, why)

pub struct EnvVar { pub name: String, pub value: Secret<String> }   // both required keys
EnvVar::new(name, value) -> EnvVar
pub struct Run { pub program: String, pub args: Vec<String>, pub env: Vec<EnvVar>, pub remove_env: Vec<String>,
                 pub input: Option<Secret<String>>, pub timeout_ms: Option<u64>, pub output_limit: Option<u64> }
Run::new(program: impl Into<String>, args: Vec<String>) -> Run
pub struct Ran { pub status: Option<i32>, pub output: Secret<String>, pub error: Secret<String> }

pub struct Header { pub name: String, pub value: Secret<String> }   // both required keys
Header::new(name, value) -> Header
pub struct Fetch { pub method: String, pub url: String, pub headers: Vec<Header>, pub body: Option<Secret<Buffer>>,
                   pub timeout_ms: Option<u64>, pub max_response_bytes: Option<u64>, pub allow_http: bool }  // Default
Fetch::new(method, url) -> Fetch
pub struct Fetched { pub status: u16 /* required */, pub headers: Vec<Header>, pub body: Secret<Buffer> }
Fetched::new(status, body: &[u8]) -> Fetched;  Fetched::header(&self, name) -> Option<&str>   // name without regard to case
pub struct Carry { pub address: String, pub peer: String /* sha256:... */, pub certificate: Option<String>, pub protocol: String,
                   pub message: Secret<Buffer>, pub timeout_ms: Option<u64> }  // Default
Carry::new(address, peer, protocol, message: &[u8]) -> Carry
pub struct Carried { pub outcome: Outcome /* required */, pub message: Secret<Buffer>, pub why: Option<String> }
Carried::back(message: &[u8]) -> Carried;  Carried::not(outcome, why) -> Carried
pub struct Filing { pub name: String, pub content: Option<Secret<Buffer>> /* none: read it */ }  // Default
Filing::read(name) -> Filing;  Filing::write(name, content: &[u8]) -> Filing
pub struct Filed { pub content: Option<Secret<Buffer>> /* none: not there, or it was a write */ }  // Default
Filed::holding(content: Option<&[u8]>) -> Filed
```

### Holding and watching (`guacara_api::hold`)

```rust
pub enum HoldPurpose { Use /* default */, Renew, Unknown(String) }
pub enum HoldAct { See /* default */, Take, Extend, Release, Free, Unknown(String) }
pub struct Holding { pub item: String, pub act: HoldAct, pub purpose: HoldPurpose, pub hold: Option<Secret<String>>, pub id: Option<String>,
                     pub holder: Option<String>, pub seconds: Option<u64>, pub caller: Caller }   // Holding::new(item, act, purpose).naming(hold)
pub struct Held { pub outcome: Outcome, pub why: Option<String>, pub hold: Option<Secret<String>>, pub ends_in: Option<u64>,
                  pub holders: Vec<Holder>, pub uses_at_once: Option<u64>, pub needs_person: bool }   // Held::done(), Held::not(outcome, why)
pub struct Holder { pub id: String, pub name: String, pub purpose: HoldPurpose, pub ends_in: u64 }
pub struct Watching { pub items: Vec<Known>, pub wait_ms: Option<u64>, pub caller: Caller }
pub struct Known { pub item: String, pub revision: Option<String> }                       // Known::new(item, revision)
pub struct Watched { pub outcome: Outcome, pub why: Option<String>, pub news: Vec<News>, pub needs_person: bool }   // Watched::of(news), ::not(outcome, why)
pub struct News { pub item: String, pub revision: Option<String>, pub expires_at: Option<String>, pub gone: bool }
pub struct Holds;                                    // the holds of one item, for a provider that keeps it: ToValue, FromValue, Default, Clone
Holds::apply(&mut self, &Holding, uses_at_once: Option<u64>, now_ms: u64, random: impl FnMut() -> Result<String, ProviderError>) -> Result<Held, ProviderError>
Holds::changed(&HoldAct, &Held) -> bool              // whether the table is to be kept again
Holds::keeps_from_writing(&self, hold: Option<&Secret<String>>, now_ms: u64) -> Option<(Outcome, String)>   // asked before every write and removal
Holds::holders(&self, now_ms: u64) -> Vec<Holder>;  Holds::is_empty(&self, now_ms: u64) -> bool
RENEW_SECONDS 60, USE_SECONDS 300, MOST_SECONDS 86400, MOST_HOLDS 256, MOST_WATCHED 100
```

- `Take` for `Renew`: one holder at a time, who does not wait for those that use the item. Reading goes on; a write or removal that
  names no hold, or one to use, is `Waiting`. `Take` for `Use`: as many at once as the item's public field `uses_at_once` says, any
  number without it. One that is taken already is `Waiting`, with `holders` (who, and for how many seconds more).
- `Held::hold` is known to its holder alone: `Writing::hold` and `Removing::hold` name it, `Extend` and `Release` take it. It ends
  with its time and not with the program. A hold that ended is a `Conflict` on a write and on `Extend`, whatever the revision;
  `Release` of one is done.
- `Free` ends another's hold by `Holder::id`: for a person, when whoever held it is gone.
- Watching never answers a value. An item is news when its revision is not the one known, and always when none is known.

### The login of an account

How programs keep the login of an account with a service in an item, so that any of them can use and renew it:

| Part | Holds |
| --- | --- |
| id | the program's own name for the account |
| `kind` | `login` when it works on any computer, `session` when only on the one that made it |
| fields | one for each part of the login, by the name the program that signs in gives it; a whole file is of kind `file`. Text is kept as it is; what is not UTF-8 is base64, and the field's `encoding` says so |
| `username`, public where a listing may show it | the account's name at the service |
| `login_kind`, public | which way of signing in it is, in the word of the program that signs in |
| `expires_at`, public | when it stops being good, in RFC 3339 and UTC; left out when not known |
| `uses_at_once`, public | how many may use it at once; left out for any number |
| `state`, public | `needs_sign_in` when only a person can make it good again; left out when it is |
| `hosts` | empty: no web page is filled with it |

To renew one: take a hold for `Renew`, read it, renew it at the service, write every field at once with that `hold` and the revision
read as `expect`, naming fields that are gone in `drop`, and release the hold. When the hold was `Waiting`, read again first: whoever
had it may have renewed it. A new account is written with `create_only`.

The words of an item's `kind`: `login`, `token`, `key`, `note`, `file`, and `session`: the logon of the process that
uses it, with no secret field, never passed on to another machine. The words of a field's `kind`: `text`,
`password`, `url`, `totp` (the current code, read with `expires_in` as its seconds left), `totp_seed` (the seed,
read only when asked for by name), `key`, `file`. `encoding` is `base64` for bytes; absent is text.

- `read`: fields named come back in the order asked and are the ones there are; an item that is not there is
  `Missing`; a field the item lacks is just absent, and an empty value is a field that is there. No field named
  reads the item's main field (`FieldInfo::main`, never a seed or a private key); an item with no main field reads
  done with no fields. `unless_revision` naming the
  item's revision answers done with `unchanged` and no fields. `lease` reads under a lease.
- `write`: no `item` makes a new one and the provider names it; a write done always says `Written::item`. Fields not
  named stay; names in `drop` are taken away; `hosts` absent leaves the item's, a list replaces them and an empty
  list clears them. A field's `encoding` comes back with its text. `create_only` is `Conflict` for an
  item that is there. `expect` names the revision being replaced: another is `Conflict` and nothing changes.
  `remove` checks `expect` the same way and answers `Missing` for an item not there. A revision is never a digest
  of the value.
- `list`: names, kinds and states, never a value. `query` is loose; `host` equals one of an item's `hosts` as a host
  name without regard to case, never a substring. `after` is the previous page's `next`; a provider may answer
  everything on one page.
- `look`: one item by its id; `Looked::matches` holds ids when the outcome is `Ambiguous`.
- Places: an item sits in places (`ItemInfo::places`), each a list of segments from the top (a Bitwarden folder
  `Work/Servers` is `[Work, Servers]`, an organisation's collection `[Org, Collection]`); none is the top. Segments
  are matched whole and exactly, case as stored, and never joined and split by the kind. `Listing::under` keeps the
  items directly in a place (with `deep`, anywhere beneath it); absent lists every item. `Writing::places` absent
  leaves an item's places, a list moves it, an empty list moves it to the top. `places` answers the places beneath
  the one asked (never it), directly or with `deep` all of them, parents before what they hold. A reference names an
  item by its id, never by its place.
- `act`: `item` absent is an action of the provider itself, named in `Lock::actions`. `Waiting` when somebody else
  must act first, `NeedsInput` with `form` and `token` when the caller must give more. A check out answers
  `Acted::lease` and `lease_ends_in`; checking in with that lease is done, and done again once it is gone. A provider
  may let many leases of one item stand at once; the suite's `Setup::exclusive_leases` says which.
- `sign`: only for a provider whose keys cannot be read (`can_sign`); its key items say their public key in the public
  field `public_key`. For any other provider the host signs with the item's private key field. A `key` item holds
  `private_key` (kind `key`, an OpenSSH private key) and, public, `public_key` (one line as OpenSSH writes it). An
  algorithm the key does not have, or one that hashes with SHA-1 (`ssh-rsa`, `ssh-dss`), is `Refused`.
- `Caller::seconds` is how long the caller means to use what it gets; `expires_in`, `status_ends_in` and `locks_in`
  are seconds from now.
- `Run`: the host chooses the base environment (a person's for a person's program, a minimal one for a service); a
  provider may rely on nothing but what it names in `env`, and names in `remove_env` what must not be there whatever
  the base holds. The time limit ends the whole process tree; output past `output_limit` is a fault of its own. No
  `why` of any answer quotes a program's output.
- `Fetch`: `https` only; `http` is sent only when `allow_http` says the provider's settings allow it for that server
  and the host agrees. The host chooses the proxy and the certificates it trusts, and does not follow a redirect to
  another origin (that answer comes back as it is). Any status is an answer. A server that cannot be reached, the
  time limit and the size limit are faults of their own (`error::unreachable`, `timed_out`, `too_large`), never a
  short answer. No `why` of any answer quotes what a server sent.

- `Filing`: one use of a file the host keeps, for a provider that has no files where it runs, as in a browser. A write is whole:
  after a fault the file is as it was.
- `Carry`: one message to another machine, for a provider that cannot connect by itself, as in a browser. The host connects by a
  key of its own, sends only once the other end proved the key `peer` names, and sends once. `refused` when that machine takes
  nothing of the protocol from this one or proved another key; not there and too late are the faults of `Fetch`.

## Answers (`guacara_api::answer`)

```rust
pub trait Answer: ToValue + FromValue + Sized {
    fn to_answer(&self) -> Result<Value, ProviderError>;              // built in Alloc::wiping()
    fn from_answer(answer: &Value) -> Result<Self, ProviderError>;    // bad value, quoting nothing, when it is not Self
}
// implemented for Read, Unlocked, Written, Acted, Ran, Fetched, Carried, Filed
```

A provider returns `model.to_answer()` from a sensitive slot; a host reads the `Value` with `from_answer`. A request
needs no helper: it is passed as its model.

## Items a provider keeps itself (`guacara_api::kept`)

```rust
pub struct KeptField { pub name: String, pub value: Secret<String>, pub kind: String, pub public: bool, pub encoding: Option<String> }
pub struct KeptItem { pub title: Option<String>, pub kind: String, pub hosts: Vec<String>, pub fields: Vec<KeptField>, pub revision: u64, pub places: Vec<Place> }
// both: ToValue, FromValue, Debug, Clone, non_exhaustive.  From<&Field> for KeptField;  From<&KeptField> for Field
KeptItem::new(revision: u64) -> KeptItem                      // a login with no field
KeptItem::main(&self) -> Option<&KeptField>                   // the password, else the first secret field; never a seed or a key
KeptItem::read(&self, request: &Reading) -> Read              // looks at `fields` and `unless_revision`; a lease is the provider's
KeptItem::info(&self, id: &str) -> ItemInfo
KeptItem::uses_at_once(&self) -> Option<u64>                  // what its public field says, for Holds::apply
KeptItem::apply(&mut self, request: &Writing, revision: u64)  // after the two checks below
pub fn check_write(request: &Writing) -> Result<(), ProviderError>   // bad value: an empty id, a field with no name, any options
pub fn write_conflict(request: &Writing, current: Option<u64>) -> Option<Written>    // create_only, expect
pub fn remove_conflict(request: &Removing, current: u64) -> Option<Written>
```

For a provider that is the store. Where the items are, their ids, the counter their revisions come from and the lock
between two writers stay the provider's: the check and the write are one step it holds together. The names of the fields
of both structs are what stores hold: they never change, and one added defaults. `Listed::page(&request, infos) -> Result<Listed, E>` makes the
page a `Listing` asks for from infos (each a `Result<ItemInfo, E>`) in the order of their ids, starting after `request.after`.

## What a provider says of its settings (`guacara_api::SettingUse`)

```rust
pub enum SettingUse { MachineId, MachineAddress, MachineCertificate, MachineIdentity, InstallationId, MakesStore, DemonstrationItems }   // non_exhaustive; Copy
SettingUse::KEY == "x-guacara-use";   SettingUse::{MACHINE_ID, MACHINE_ADDRESS, MACHINE_CERTIFICATE, MACHINE_IDENTITY, INSTALLATION_ID, MAKES_STORE, DEMONSTRATION_ITEMS}: &str
SettingUse::word(self) -> &'static str
SettingUse::find(self, schema: &Value) -> Option<String>   // the name of the top-level setting said to be for this
```

A host never compares a provider's id. A provider writes `#[schema(annotate("x-guacara-use", SettingUse::MACHINE_ID))]` on
a setting a host can do more for than draw a field: the id and the address of the paired machine it asks (a host offers
the machines it is paired with in place of both), the file of this machine's identity (a host fills in its own), the
UUID a server knows this installation by (a host keeps one and fills it in where it is left out), whether it makes its
store where there is none (a host turns it on for one a person adds), the items themselves (it keeps nothing: for demonstrations, which a release does not offer). A provider that writes none is
drawn from its schema like any other.

A provider whose settings hold a secret marks each setting that decides who receives it, and whether it goes in the
clear, `#[schema(destination)]`: a host then does not put a hidden secret back into a form that changed one of them. In a list whose
entries hold secrets, mark the setting that names an entry `#[schema(identity)]`: without it a hidden secret goes back by
place, so removing the first entry gives its secret to the second.

## References (`guacara_api::reference`)

```rust
pub const SCHEME: &str = "secret";
pub struct Reference { /* private */ }                // Debug, Clone, PartialEq, Eq, Hash, Display, FromStr
Reference::new(instance: impl Into<String>, item: impl Into<String>) -> Result<Reference, ReferenceError>
Reference::with_field(self, field: impl Into<String>) -> Result<Reference, ReferenceError>
Reference::instance(&self) -> &str;  Reference::item(&self) -> &str;  Reference::field(&self) -> Option<&str>
pub enum ReferenceError { NoScheme, NoInstance, NoItem, EmptyField, NotText }   // non_exhaustive; Error
```

The text is `secret:<instance>/<item>#<field>`; each part is percent-encoded (letters, digits and `-._~` stay), the
field may be left out and then names the item. `Display` and `FromStr` round-trip. An error never quotes the text.

## Text in a question (`guacara_api::question`)

```rust
pub fn plain(text: &str, most: usize) -> String   // one line: no control, format or separator character, trimmed, cut with `…`
pub fn first_few<T: AsRef<str>>(all: &[T], most: usize, length: usize) -> (Vec<String>, u32)   // each `plain`; how many more
pub fn site(text: &str, most: usize) -> String    // a login's site by scheme, host and port: no user name, path or query
pub const MAX_TEXT: usize = 200; pub const MAX_LISTED: usize = 5;
```

A host puts whatever an item, a provider or another program says through it before a person decides by it.

## Faults (`guacara_api::error`)

```rust
pub fn unsupported(why: impl AsRef<str>) -> ProviderError
pub fn bad_value(why: impl AsRef<str>) -> ProviderError
pub fn internal(why: impl AsRef<str>) -> ProviderError
pub fn is_unsupported(error: &ProviderError) -> bool
// A host's faults for Host::fetch, and their tests:
pub fn unreachable(why: impl AsRef<str>) -> ProviderError   // GUATIAO_ERR_GONE: no route, no name, refused, untrusted certificate
pub fn timed_out(why: impl AsRef<str>) -> ProviderError     // GUATIAO_ERR_BUSY: passed Fetch::timeout_ms
pub fn too_large(why: impl AsRef<str>) -> ProviderError     // GUATIAO_ERR_REFUSED: passed Fetch::max_response_bytes
pub fn is_unreachable(&ProviderError) -> bool;  pub fn is_timed_out(&ProviderError) -> bool;  pub fn is_too_large(&ProviderError) -> bool
```

A message names a field or a setting and never holds a value.

## Testing (`guacara_api::testing`, feature `testing`)

```rust
pub struct NoHost;                                  // Host: run and fetch answer unsupported; Debug, Clone, Copy, Default
pub struct NoisyHost;                               // Host: run answers a failed program whose error stream is PROGRAM_SECRET;
                                                    // fetch answers 400 with PROGRAM_SECRET in a header and in every word of a JSON error
pub const PROGRAM_SECRET: &str;
pub fn plugin_library(package: &str) -> PathBuf;   // the cdylib cargo built for a plugin crate, as its dev-dependent test finds it
                                                    // (beside the test binary, in deps/, or build/<package>/<hash>/out/; the newest;
                                                    // panics when there is none); no separate build step is needed
pub struct SharedHost(pub Arc<dyn Host>);           // Clone, Debug; equal when the same host
pub struct Setup { pub host: Option<SharedHost>, pub unlocks_without_secret: bool, pub password: Option<String>,
                   pub lendable: Option<String>, pub exclusive_leases: bool,
                   pub provider_action: Option<(String, Option<Value>)>, pub places: bool, pub writes_places: bool }   // non_exhaustive
Setup::new();  .with_host(Arc<dyn Host>);  .with_unlock_without_secret();  .with_password(impl Into<String>);  .with_lendable(impl Into<String>);
.with_exclusive_leases(bool);  .with_provider_action(name: impl Into<String>, input: Option<Value>);  .with_places(writes: bool)
```

`Setup` says what the provider under test is: `host` is the host the suite lends it on every call (default
`NoHost`; a provider that runs programs or talks to a server names its stand-in), except in `why_never_quotes_a_programs_output`, which
always passes the host it is given; `password` unlocks a provider that starts locked; `unlocks_without_secret` says the system opens it with its own
window instead (no password, `lock` may be unsupported): the suite then asks an unattended `unlock` for `Locked` with
`needs_person` and an attended one for `Waiting` or done within seconds, and runs that check first, while the
provider is still locked; `lendable` names an
item that can be checked out (its first action leases it, the action it then offers gives it back; needed when
`describe` says `can_act` and items offer actions); `exclusive_leases` (default true) says whether a check out is
exclusive, so it changes the item's status, or many leases of one item stand at once; `provider_action` names an action of the provider itself, with
its input, that is safe to run; `places` and `writes_places` (`with_places`) are what `describe` must say in
`can_place` and `can_write_places`.

`testing::suite` has one function per rule, each `fn(&dyn SecretProvider, &Setup)` (`describe_is_stable` takes the provider alone) that panics when broken (the last
also takes a `&dyn Host`), and `run_all(provider: &dyn SecretProvider, setup: &Setup)` runs them all:

| Function | Asserts |
| --- | --- |
| `describe_is_stable` | the same description every call, with a title |
| `capability_flags_agree_with_the_slots` | each `can_*` flag is true exactly when its slot does not answer unsupported (`places` with `can_place`); `can_place` and `can_write_places` are what the setup says |
| `an_unknown_item_reads_as_missing` | `Missing`, never an error, with no fields |
| `a_locked_provider_answers_locked` | when `can_lock` and the setup names no system window: `Locked` from every slot (`places` too), without `needs_person` for a provider that takes a secret; a wrong secret is `Refused` as data; no secret is not done; the right one opens it |
| `a_write_then_a_read_returns_the_fields` | fields in the order asked, the ones there are; an empty value is there; unnamed fields stay; `Written::item` |
| `a_read_that_names_no_field_reads_the_main_field` | at most one main field, and an unnamed read gives exactly it |
| `the_main_field_is_never_a_seed_or_a_key` | no main field of kind `totp_seed` or `key`, and an unnamed read never answers one |
| `an_item_with_no_main_field_reads_no_field` | an unnamed read of an item with no main field is done with no fields |
| `a_new_item_with_no_id_is_named_by_the_provider` | an id, title, kind and hosts kept; two new items, two ids |
| `create_only_conflicts_when_the_item_is_there` | `Conflict`, value left |
| `hosts_are_left_replaced_or_cleared` | `hosts` absent leaves them, a list replaces them, an empty list clears them |
| `an_encoded_field_comes_back_as_it_was_written` | a `base64` field comes back with the same text and encoding |
| `drop_takes_fields_away` | dropped fields are gone, a name not there is no fault |
| `a_stale_revision_conflicts_and_leaves_the_value` | `Conflict` for write and remove, with the revision held |
| `two_writers_at_once_leave_one_done_and_one_conflict` | two threads with one `expect`, and two with `create_only`: one done, one `Conflict` |
| `a_revision_is_never_a_digest_of_the_value` | revisions do not tell that two items have one value; one value written twice changes it |
| `unchanged_answers_when_the_item_is_at_the_revision` | `unchanged` with no fields, then the fields after a write |
| `removing_what_is_not_there_answers_missing` | `Missing`, also the second time |
| `a_listing_never_holds_a_value_and_pages` | pages through `next` hold each item once; a query keeps what holds it; a user name it says is the value of a public field |
| `a_listing_by_host_matches_the_whole_name_only` | case-insensitive equality; a longer or a sub host and a near miss do not match |
| `look_answers_one_item_without_a_value` | the item by its id, `Missing` for one not there |
| `items_are_listed_by_their_place` | an item written into a place is listed under it, not under a sibling or a sibling named with the same start (`Work`, `Workshop`); `deep` reaches beneath |
| `places_answers_each_place_and_its_parents` | the item's place and each above it, each once; directly beneath without `deep`, all beneath with it, never the place asked |
| `a_write_moves_an_item_between_places` | `places` absent leaves, a list moves, an empty list moves to the top |
| `an_item_in_two_places_is_listed_under_both` | listed under each, both said, the main one first |
| `a_segment_holding_a_slash_comes_back_whole` | a segment with `/` or `\` comes back whole and is one place |
| `every_place_of_a_listed_item_is_a_place` | for any provider that keeps places: each place of a listed item and its parents are named by `places`, and the item is listed under it |
| `an_action_in_a_listing_runs_and_changes_the_status` | the first action runs and answers a lease, a read under it works; exclusive: the status changes and checking in is done twice; not exclusive: two leases stand, the status stays, and one checked in leaves the other reading |
| `a_provider_level_action_runs` | the action is named in `state().actions` and runs with no item |
| `one_at_a_time_renews_an_item` | with `can_hold`: a second to renew is `Waiting`, as is a write that names no hold; a hold that ended is a `Conflict`; freeing ends one |
| `an_item_says_how_many_use_it_at_once` | `uses_at_once` 2: the third is `Waiting` until one is released; an item made anew has no holds |
| `two_that_take_an_item_at_once_leave_one_holding_it` | two threads: one `Done`, one `Waiting` |
| `a_watch_tells_which_item_changed` | with `can_watch`: nothing while nothing changed, then the one item, then that it is gone |
| `a_key_that_signs_says_its_public_key` | with `can_sign`: `Missing` for an unknown item; each listed `key` item says `public_key`, signs, and refuses `ssh-rsa` and `ssh-dss` |
| `a_slot_the_provider_does_not_offer_answers_unsupported` | every slot a `can_*` flag denies answers unsupported |
| `why_never_quotes_a_programs_output(p, host, setup)` | with `NoisyHost`, no answer or error message holds `PROGRAM_SECRET` |
| `open(p, setup)` | unlocks a locked provider; the helper each function starts with |

Each function leaves the provider unlocked and holding nothing it made (ids begin `guacara-suite/`). The suite
names the caller `guacara-suite`. A function whose capability the provider lacks returns, and
`a_slot_the_provider_does_not_offer_answers_unsupported` holds the lack.

## Gotchas

- Models are `#[non_exhaustive]`: outside this crate build them with their constructors, `Default` where they have
  one, and assign fields; a struct literal does not compile.
- Renaming a model type in this crate changes a kind's hash, as does any spelling change of a signature.
- A host passes a `&dyn Host` to every call; a provider that needs a program starts it through `Host::run`, and one
  that needs a server reaches it through `Host::fetch` (unsupported from a host that offers no network).
