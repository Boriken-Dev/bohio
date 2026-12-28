# `coqui-access-acl` — API header

Header-file-style reference for the `coqui-access-acl` crate: every public item with its
signature, contract and gotchas, so the crate can be used without reading its source. It
ships inside the package and is self-contained. Development documentation lives with the
source at <https://github.com/Boriken-Dev/coqui-access>.

No Cargo features. MSRV Rust 1.89. A default build depends on `coqui-access` (guatiao
through it) and `coqui-builder`; no format crate. Everything is re-exported at the root; the modules are
private. No `unsafe` code (`#![forbid(unsafe_code)]`).

The consumer stores items and their ACLs (read from any format through `coqui_builder::Partial`); this
crate evaluates them. It defines no plugin kind.

## Rights (`Rights`, `RightsSchema`)

```rust
pub struct Rights;                       // Clone, Default, Eq, Hash; Debug {bits}
impl Rights {
    pub const fn new() -> Self;
    pub fn contains(&self, bit: usize) -> bool;
    pub fn insert(&mut self, bit: usize) -> bool;     // true when new
    pub fn remove(&mut self, bit: usize) -> bool;     // true when it was there
    pub fn is_empty(&self) -> bool;  pub fn len(&self) -> usize;
    pub fn is_subset(&self, other: &Rights) -> bool;
    pub fn is_disjoint(&self, other: &Rights) -> bool;
    pub fn iter(&self) -> impl Iterator<Item = usize> + '_;   // lowest first
}
// FromIterator<usize>, Extend<usize>; &a | &b, &a & &b, &a - &b; |=, &=, -= with &Rights

pub struct RightsSchema;                 // Debug, Clone, Default
impl RightsSchema {
    pub fn builder() -> RightsSchemaBuilder;
    pub fn len(&self) -> usize;  pub fn is_empty(&self) -> bool;   // rights, not aliases
    pub fn bit(&self, name: &str) -> Option<usize>;               // rights only
    pub fn all(&self) -> Rights;
    pub fn cancels(&self, name: &str) -> bool;
    pub fn rights<I, S: AsRef<str>>(&self, names: I) -> Result<Rights, AclError>;  // union
    pub fn names<'a>(&'a self, rights: &Rights) -> Vec<&'a str>;
}
pub struct RightsSchemaBuilder;          // must_use
impl RightsSchemaBuilder {
    pub fn right(self, name) -> Self;  pub fn rights(self, names) -> Self;   // next bits, in order
    pub fn alias(self, name, members) -> Self;    // members: rights or earlier aliases
    pub fn cancel(self, name) -> Self;            // grants nothing, cancels everything
    pub fn limits(self, limits: Limits) -> Self;  // only `rights` applies
    pub fn build(self) -> Result<RightsSchema, AclError>;
}
```

- A right is one bit, numbered by definition order: keep the order stable, or stored
  bits change meaning. Entries store names, not bits, so they survive a reordering.
- An alias names rights and earlier aliases; it is a Windows generic right, an NFSv4 basic
  permission or a Proxmox role. An alias over a cancelling name cancels too.
- `build` refuses an empty or control-character name (`InvalidName`), a name defined twice
  (`DuplicateName`), an alias member not defined before it (`UnknownRight { entry: None,
  at }`), and more rights than `Limits::rights` (default 1 024; `None` lifts it).

## Entries and lists (`Principal`, `Entry`, `Acl`, `ItemAcl`)

```rust
#[non_exhaustive]
pub enum Principal { Subject(Subject), Everyone, Authenticated, Owner, OwnerGroup, Mask }
impl Principal { pub fn matches(&self, person: Option<&Person>, owner: Option<&Subject>, owner_group: Option<&Subject>) -> bool; }
// FromStr/Display: "everyone" "authenticated" "owner" "owner_group" "mask", or a Subject's text
// ("account:<name>", "person:<id>", "group:<name>", "any:signed-in"); From<Subject>. Err = PrincipalError.

pub enum Effect { Allow /* default */, Deny }                      // "allow" | "deny"
#[non_exhaustive]
pub struct Inherit { pub items: bool, pub containers: bool, pub no_propagate: bool, pub inherit_only: bool }
impl Inherit { pub const fn new(items: bool, containers: bool) -> Self;
               pub const fn no_propagate(self) -> Self; pub const fn inherit_only(self) -> Self;
               pub const fn passes(&self) -> bool; }               // items || containers

#[non_exhaustive]
pub struct Entry {
    pub principal: Principal,      // as text
    pub effect: Effect,            // default allow
    pub rights: Vec<String>,       // right and alias names
    pub inherit: Inherit,          // default none
    pub inherited: bool,           // default false
    pub condition: Option<String>,
}
impl Entry { pub fn allow(principal: impl Into<Principal>, rights) -> Self; pub fn deny(..) -> Self;
             pub fn inherit(self, Inherit) -> Self; pub fn inherited(self, bool) -> Self;
             pub fn condition(self, impl Into<String>) -> Self; }

#[non_exhaustive]
pub enum Mode { Ordered, FirstMatch, DenyOverrides /* default */, Additive, Posix, MostSpecific }  // snake_case
#[non_exhaustive]
pub struct Acl { pub entries: Vec<Entry>, pub protected: bool, pub mode: Mode }   // Extend<Entry>
impl Acl {
    pub fn new(mode: Mode) -> Self;  pub fn entry(self, Entry) -> Self;  pub fn protected(self, bool) -> Self;
    pub fn canonicalize(&mut self);                     // explicit deny, explicit allow, inherited (stable)
    pub fn non_defaults(&self) -> Vec<NonDefault>;     // every effective Everyone allow
    pub fn validate(&self, schema: &RightsSchema, options: &Options) -> Result<(), AclError>;
    pub fn check(&self, context: &Context<'_>, wanted: &Rights) -> Result<Decision, AclError>;
}
#[non_exhaustive]
pub struct ItemAcl { pub acl: Acl, pub owner: Option<Subject>, pub owner_group: Option<Subject> }
impl ItemAcl { pub fn new(Acl) -> Self; pub fn owner(self, Subject) -> Self; pub fn owner_group(self, Subject) -> Self;
               pub fn check(&self, context: &Context<'_>, wanted: &Rights) -> Result<Decision, AclError>; }
```

Every type above derives `coqui_builder::Describe` (`Effect` and `Mode` derive `Leaf`); principals and
subjects cross as their text, structs refuse unknown keys. An ACL as configuration:

```json
{ "mode": "ordered", "protected": false,
  "entries": [ { "principal": "group:staff", "effect": "deny", "rights": ["write"],
                 "inherit": { "items": true, "containers": true } } ] }
```

## Checking (`Context`, `Decision`)

```rust
pub struct Context<'a>;                  // Clone; Debug shows no identity
impl<'a> Context<'a> {
    pub fn new(schema: &'a RightsSchema) -> Self;      // nobody signed in, no owner, defaults
    pub fn person(self, &'a Person) -> Self;
    pub fn owner(self, Option<&'a Subject>) -> Self;   pub fn owner_group(self, Option<&'a Subject>) -> Self;
    pub fn owner_rights(self, Rights) -> Self;         // standing owner rights, default none
    pub fn conditions(self, &'a dyn Conditions) -> Self;
    pub fn item(self, &'a str) -> Self;                // what conditions are told
    pub fn options(self, Options) -> Self;
}
#[non_exhaustive]
pub struct Decision { pub allowed: bool, pub wanted: Rights, pub granted: Rights,
                      pub denied: Rights, pub deciding: Option<usize>, pub cancelled: bool }
```

`check` first compiles every entry, refusing (`Err`, never a denial): more entries than
`Limits::entries` (default 1 024), a name the schema lacks (`UnknownRight { entry: Some(i),
at }`), a deny in `Additive`, `Posix` or `MostSpecific` (`Ordered`, `FirstMatch` and `DenyOverrides` take denies) (`DenyNotAllowed`), `Mask` outside
`Posix`, a second `Mask` in force (or a second inherit-only one, the default ACL's), or
`Authenticated` in `Posix` (`PrincipalNotAllowed`). Then:

- An entry applies when its principal matches and it is not `inherit_only`. A condition
  must come to `Truth::True` for an allow and anything but `False` for a deny.
- An applicable entry naming a cancelling name refuses everything (`cancelled`, `granted`
  empty, `denied` = every right), in every mode; in `MostSpecific` only where its level
  is in force.
- `Ordered`: each right is decided by the first applicable entry naming it; an allow before
  a deny wins that right. `deciding` is the deny that refused a wanted right, or the allow
  that completed the grant.
- `FirstMatch` (a rule table, as `coqui-roles` uses it): the first applicable entry decides every
  right. An allow grants the rights it names and refuses all the others, a deny grants nothing
  (its `rights` do not narrow it), and no later entry is read. `granted` is the entry's rights
  plus the owner's standing rights, `denied` every other right, `deciding` that entry; with no
  applicable entry nothing is granted and `deciding` is `None`. It differs from `Ordered`, which
  decides each right by the first entry naming it and so lets a later entry grant what an earlier
  matching one left out. The default mode stays `DenyOverrides`.
- `DenyOverrides`: any applicable deny refuses its rights, whatever the order; the allows
  are unioned. `Additive`: the union of the allows.
- `Posix` (acl(5)): the owner gets the `Owner` entry; else the first matching named user
  (`account:`/`person:`) gets its entry capped by the mask; else, among `OwnerGroup` and
  matching `group:` entries, access needs ONE entry holding every wanted right after the
  mask (`granted` reports their union); else `Everyone`. The mask comes from the entries
  whoever asks.
- `MostSpecific` on one ACL: the requester's own entries (`account:`, `person:`, `Owner`)
  beat the rest, and the winning tier is unioned. A walk over parents is `AclStore::check`.
- Owner rights: `Context::owner_rights` go to the owner unless an entry names `Owner`; a
  deny does not take them back.
- `allowed` is `wanted ⊆ granted` (Posix: as above); an empty `wanted` is allowed.

## Copied inheritance (`Child`, `Acl::inherited_by`)

```rust
pub enum Child { Item, Container }
impl Acl { pub fn inherited_by(&self, child: Child, explicit: &Acl, creator: Option<&Subject>) -> Acl; }
```

The ACL a new child gets (Windows, NFSv4, POSIX default ACLs): `explicit`'s own entries
first, then this ACL's copies marked `inherited`, in `explicit`'s mode. Entries `explicit`
had inherited are replaced; a `protected` `explicit` is returned as it is. Copies follow
Microsoft's table (`items` = OI, `containers` = CI):

| parent entry | to an item | to a container |
| --- | --- | --- |
| `items` | applies, no flags | inherit-only, keeps `items` |
| `containers` | nothing | applies, keeps `containers` |
| both | applies, no flags | applies, keeps both |
| with `no_propagate` | applies, no flags (if `items`) | applies, no flags (if `containers`), else nothing |

A parent's `inherit_only` entry is copied the same way and the copy applies. With a
`creator`, an `Owner` entry (CREATOR OWNER) becomes an entry for the creator, and a
container also keeps an inherit-only `Owner` copy to pass on; without one, `Owner` stays and
resolves against each item's owner. Nothing walks at check time: store the result.

## Walked inheritance (`AclStore`)

```rust
pub trait AclStore {
    fn acl(&self, item: &str) -> Result<Option<ItemAcl>, ProviderError>;
    fn parent(&self, item: &str) -> Result<Option<String>, ProviderError>;   // None at the root
    fn check(&self, item: &str, context: &Context<'_>, wanted: &Rights)
        -> Result<Decision, AclError>;                                       // provided
}
```

- `check`: an item whose own ACL is not `MostSpecific` is decided by that ACL alone (owner
  from the item). Otherwise the ancestors are collected through `parent` and walked from
  the root down (Proxmox): at an ancestor only entries with `inherit.containers` (Proxmox
  `propagate`) count, at the item every entry but `inherit_only` ones; at each level the
  requester's own entries (`account:`, `person:`, `Owner`) beat groups, `Everyone` and
  `Authenticated`, and the winning tier's rights are unioned (Proxmox unions the user's
  groups at one level); a level where something applies replaces what came from above, a
  level where nothing does leaves it. A cancelling name refuses everything only if its
  level is the one in force: a deeper grant replaces it. Owner rights come from the item's
  ACL.
- No ACL on the item or above it: `Options::on_missing` (`Deny`: nothing; `AllowAll`:
  every right, a NULL DACL).
- Errors: `Store(ProviderError)` when the store fails ("could not find out", never a
  denial); `Cycle` when `parent` loops (always, whatever the limits); `TooDeep` past
  `Limits::depth` levels counting the item (default 64; `None` lifts it); `ModeMismatch` for
  a non-`MostSpecific` ACL met on a walk; what `Acl::check` refuses.

## Combining decisions

```rust
impl Decision {
    pub fn intersect(&self, other: &Decision) -> Decision;          // a token: both must allow
    pub fn union_where_unset(&self, other: &Decision) -> Decision;  // a second parent: a pool
}
```

- `intersect`: granted ∩, denied ∪, `allowed` only if both are, `cancelled` if either is;
  `deciding` is the first refusing side's, else `self`'s. A Proxmox privilege-separated
  token (its own ACL), a NetBox token with `write_enabled` false (an ACL granting `view`).
- `union_where_unset`: rights `self` neither granted nor denied are taken from `other`; a
  cancelled side wins, `self` first (Proxmox: a path's `NoAccess` is kept, a pool's
  `NoAccess` beats the path's grants). `allowed` is recomputed as `wanted ⊆ granted`.

## Authorizer (`AclAuthorizer`)

```rust
pub struct AclAuthorizer<S>;             // Debug shows counts only
impl<S: AclStore> AclAuthorizer<S> {
    pub fn new(store: S, schema: RightsSchema) -> Self;  // default options, no owner rights, no conditions
    pub fn options(self, Options) -> Self;
    pub fn owner_rights(self, Rights) -> Self;
    pub fn conditions(self, impl Conditions + 'static) -> Self;
    pub fn store(&self) -> &S;  pub fn schema(&self) -> &RightsSchema;
    pub fn decide(&self, person: &Person, action: &str, item: &str) -> Result<Decision, AclError>;
}
impl<S: AclStore + Send + Sync> Authorizer for AclAuthorizer<S>;
```

- `authorize`: `resource` is the item, `action` one right or alias name, the person the
  requester (signed in). An action the schema lacks, or one naming no right (a cancelling
  name), is `allowed: false` with no error. Otherwise `AclStore::check`'s decision; `limits`
  is empty.
- A store error is returned as the store's `ProviderError` (its status kept); an ACL the
  schema cannot read is `GUATIAO_ERR_INTERNAL`. Neither is a denial: a host treats them as
  "could not find out".
- A superuser (NetBox superuser, Proxmox `root@pam`) is the caller's check before asking;
  there is no bypass option here.

## Options (`Options`, `Limits`, `OnMissing`, `NonDefault`)

```rust
#[non_exhaustive]
pub struct Limits { pub entries: Option<usize>, pub rights: Option<usize>, pub depth: Option<usize> }
// Default Some(1024), Some(1024), Some(64); DEFAULT_ENTRIES, DEFAULT_RIGHTS, DEFAULT_DEPTH;
// const fn unbounded(); const fn entries(self, Option<usize>), rights(..), depth(..)
pub enum OnMissing { Deny /* default */, AllowAll }
#[non_exhaustive]
pub struct Options { pub limits: Limits, pub on_missing: OnMissing }
impl Options { pub fn new() -> Self; pub fn limits(self, Limits) -> Self;
               pub fn on_missing(self, OnMissing) -> Self; pub fn non_defaults(&self) -> Vec<NonDefault>; }
#[non_exhaustive]
pub enum NonDefault { MissingAllowsAll, EveryoneAllowed { entry: usize } }
```

The limits bound work and memory, not trust: lifting one is not listed.

## Conditions (`Conditions`, `Truth`)

```rust
pub enum Truth { True, False, Unknown }
pub trait Conditions: Send + Sync {
    fn holds(&self, condition: &str, item: &str, person: &Person) -> Truth;
}
```

The condition language is the consumer's. Without `Conditions`, or with nobody signed in,
every condition is `Unknown`: an allow is skipped, a deny applies.

## Errors

`AclError` (`#[non_exhaustive]`, `Error`): `InvalidName`, `DuplicateName`,
`UnknownRight { entry: Option<usize>, at: usize }`, `TooManyRights`, `TooManyEntries`,
`DenyNotAllowed { entry }`, `PrincipalNotAllowed { entry }`, `ModeMismatch`, `TooDeep`,
`Cycle`, `Store(ProviderError)` (its `source`). Messages give positions, never names.

## Gotchas

- The crate matches people (`Subject`, owner, groups), never hosts or addresses. A
  condition about a client address or a certificate is the consumer's `Conditions` to
  decide.

- Bits are positions in one schema: never compare `Rights` from two schemas.
- `Subject` and `Principal` `Debug` show the kind only; `Display` is the full text.
