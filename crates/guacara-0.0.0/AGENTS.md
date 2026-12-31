# `guacara` — API header

Header-file-style reference for the `guacara` crate: every public item with its signature, contract and gotchas, so
the crate can be used without reading its source. It ships inside the package and is self-contained.
Development documentation lives with the source at <https://github.com/Boriken-Dev/guacara>.

| Feature | Adds | Default |
| --- | --- | --- |
| `cache-file` | the cache's offline copy (`cache.file`; `guacara-sealed`) | off |
| `http` | `ProcessHost::fetch` (`ureq` through `coqui-syshttp`: system proxy, OS certificate verifier) | off |
| `routes` | `Settings::routes`: an instance's requests by a route of its own, such as a proxy (`batey-net`); implies `http` | off |
| `installation` | `Builder::installation`: the id a server knows this installation by, kept in a file (`getrandom`) | off |
| `config-file` | `Settings::{default_path, from_file, from_slice}` (TOML, JSON; `anycfg`, `guatiao-serde`) | off |
| `inject` | `guacara::inject`: run a program with secrets handed to it and its output masked, and generate a value (`getrandom`) | off |
| `mcp` | `guacara::mcp`: the tool server for agents (the Model Context Protocol over a reader and a writer; JSON through `guatiao-serde`); implies `inject` | off |
| `rest` | `guacara::rest`: the vaults, and the tools for an agent, over HTTP, for programs with a key (axum, tokio); implies `serve` and `mcp` | off |
| `sign` | `Guacara::sign` with the key an item holds, `Guacara::public_keys`, `KeyInfo` (`ssh-key`, `rsa`) | off |
| `ssh-agent` | `guacara::ssh_agent`: the SSH agent protocol over those keys, on a Unix socket or a Windows named pipe (`ssh-agent-lib`, `ssh-encoding`, `coqui-transport-pipe`); implies `sign` | off |
| `peers` | `guacara::peers`: what paired machines may use, served over `guacara-link`; implies `ssh-agent` and `share` | off |
| `serve` | `guacara::serve`: letting programs in and serving, over a `Keeper` the host gives; implies `peers` (`sysinfo`) | off |
| `near` | `guacara::near`: announcing on the local network and hearing who does (mDNS; `batey`, `mdns-sd`, `sysinfo`) | off |
| `share` | `Builder::shares`: an instance that is locked here is read through the desktop app of this user (`guacara-link`) | off |

MSRV 1.89, edition 2024. A default build depends on `guacara-api`, `guatiao` (feature `load`) and `tracing`. The crate
forbids `unsafe`.

Imports: the root re-exports `Guacara`, `Builder`, `Library`, `Settings`, `InstanceSettings`, `CacheSettings`,
`CacheFileSettings`, `CacheState`, `Asker`, `Ask`, `Asked`, `ProcessHost`, `Report`, `Line`, `ProviderEntry`, `InstanceInfo`, `Error`, `SshAgentSettings`, `PeerSettings`, `ProgramSettings`, `Access`, `ServeSettings`, `field_of`, with `sign` `KeyInfo`, with `http` `fetch_through`, with `share` `Identity` and `PeerId` of `guacara-link` (`Identity::open_or_create(path)?.peer_id()` is the id another machine knows this one by), and the crate
`guacara_api` (which re-exports `guatiao`). The module `view` describes an item
without its values but a public user name; an agent (`mcp`) and a paired machine (`peers`) are not given that either
(`view::without_username`). The library reads no environment variable of its own.

## Guacara

```rust
Guacara::builder() -> Builder
Builder::registry(self, Registry) -> Self        // the caller's registry; without one an empty one is made
Builder::lends(self, Arc<Registry>) -> Self      // looked in too, after its own; the caller keeps using it, nothing is added to it
Builder::library(self, name, Library) -> Self    // a library linked into the program; may be repeated
Builder::libraries(self, impl IntoIterator<Item = (name, Library)>) -> Self
pub type Library = fn(guatiao::library::Host) -> Option<LibraryParts>;   // what `guatiao::local_providers!` writes
Builder::settings(self, Settings) -> Self
Builder::host(self, impl Host + 'static) -> Self // default: ProcessHost
Builder::asker(self, impl Asker + 'static) -> Self   // optional
Builder::waits_for_window(self, Duration, impl Fn(&str) + Send + Sync + 'static) -> Self  // see 3. of a locked answer; without it nothing waits
Builder::shares(self, identity: impl Into<PathBuf>) -> Self   // feature `share`; see "Other programs of this computer"
Builder::installation(self, file: impl Into<PathBuf>) -> Self   // feature `installation`: a UUID made there once, given to instances whose provider marks a setting `installation_id` and whose settings leave it out
Builder::reads_settings(self, impl Fn(&str) -> Result<Secret<String>, String> + Send + Sync + 'static) -> Self  // what the program's own reference (`file:…`) in a sensitive setting stands for; the error never quotes it
Builder::clock(self, impl Fn() -> Instant + Send + Sync + 'static) -> Self  // what the cache counts with; for tests
Builder::build(self) -> Result<Guacara, Error>   // Error::Loop only
```

The crate depends on no provider and names none. `build` registers the libraries `Builder::library` gave, in that order,
which `Guacara::providers` keeps, then scans `Settings::libraries`
(only libraries that declare the kind `guacara_secrets`, or `network_route` with the feature `routes`), then checks that no instance needs itself. A library that
fails to load never fails the build: see `Guacara::report`. `Guacara` is `Send + Sync`; instances are built the first
time they are used, since building one may need a secret from another.

Every operation blocks, takes the caller, and answers the provider's own model; what the provider says is not done
(locked, missing, refused, ...) is its `Outcome`, never an `Error`. The library starts no runtime, keeps no
process-wide state, installs no logger, prints nothing and never exits. It emits `tracing` events and never puts a
value in one.

```rust
Guacara::load_libraries(&mut self, place: &Path) -> Result<Report, Error>   // a file or folder, into the running library
Guacara::resolve(&self, &Reference, &Caller) -> Result<Read, Error>
Guacara::read(&self, instance: &str, Reading) -> Result<Read, Error>
Guacara::list(&self, instance: &str, Listing) -> Result<Listed, Error>
Guacara::look(&self, instance: &str, Looking) -> Result<Looked, Error>
Guacara::find(&self, instance: &str, item: &str, &Caller) -> Result<Looked, Error>  // by its stored id exactly, else Missing
Guacara::places(&self, instance: &str, Placing) -> Result<Placed, Error>
Guacara::write(&self, instance: &str, Writing) -> Result<Written, Error>
Guacara::remove(&self, instance: &str, Removing) -> Result<Written, Error>
Guacara::act(&self, instance: &str, Acting, &Caller) -> Result<Acted, Error>
Guacara::sign(&self, instance: &str, Signing) -> Result<Signed, Error>   // see "Signing"
Guacara::public_keys(&self, instance: &str, item: Option<&str>, &Caller) -> Vec<KeyInfo>     // feature sign
Guacara::state(&self, instance: &str, &Caller) -> Result<Lock, Error>
Guacara::unlock(&self, instance: &str, Unlocking) -> Result<Unlocked, Error>
Guacara::lock(&self, instance: &str, &Caller) -> Result<Lock, Error>
Guacara::instances(&self, &Caller) -> Vec<InstanceInfo>
Guacara::providers(&self) -> Vec<ProviderEntry>
Guacara::report(&self) -> &Report
Guacara::changes(&self) -> Changes   // Changes::count(&self) -> u32: the items written and removed by any handle; only grows
Guacara: Clone                                             // another handle on the same library, for another thread or asker
Guacara::with_asker(self, impl Asker + 'static) -> Self    // this handle asks a person through it
Guacara::without_unlocking(self) -> Self                   // this handle opens nothing: a locked instance answers Locked
Guacara::cache_state(&self) -> CacheState                  // Off, Locked or Open; never opens it
Guacara::cache_unlock(&self, password: Option<&Secret<String>>, &Caller) -> Result<Outcome, Error>
Guacara::cache_lock(&self)                                  // wipes every entry, closes the file
Guacara::cache_clear(&self) -> Result<(), Error>            // every entry, and the file's when open
#[non_exhaustive] pub enum CacheState { Off, Locked, Open }
field_of<'a>(&'a Read, &Reference) -> Result<&'a Field, Error>
```

- `resolve` reads the field the reference names, or the item's main field when it names none, and answers a `Read`
  with only that field. When the answer is done and the field is not in it (an item with no main field, a field
  that is not there) it is `Error::NoField`, never an empty value. `field_of` is that check, for a caller that
  reads through `read`.
- A locked answer is handled for `resolve`, `read`, `list`, `look`, `places`, `write`, `remove` and `act`, in this order:
  1. the instance has `unlock_with`: its secret is resolved through the other instance (which is unlocked the same
     way), the instance is unlocked with it and the call is made once more. Nobody is asked. If the other instance
     cannot give it the answer stays `Locked` with `needs_person` as the other said; a secret the provider refuses
     answers `Refused` with no `needs_person`. A secret that was refused or met a second step is
     not sent again until it is another, or `unlock` is called.
  2. `Lock.takes_secret` and an attended caller and an `Asker`: the person is asked once (`Ask.wants` is a Guatiao
     schema: a sensitive string); text answers the secret, an object answers `Unlocking::input`.
     Declined, cancelled, timed out and nobody answer `Locked` with `needs_person`.
  3. not `takes_secret` and an attended caller: `unlock` is called once with no secret (the system shows its own
     window) and its `Waiting` is returned at once with no `needs_person`; `Done` repeats the call. With
     `waits_for_window` the closure is told the instance and the calling thread waits, at most that long, looking at
     `state` twice a second and never calling `unlock` again; once it is open the call is repeated. `Guacara::unlock` with
     nothing given waits the same way.
  4. otherwise, and for every unattended caller (`Caller.attended == false`): `Locked` with `needs_person`, and no
     provider call beyond `state`.
  `needs_person` on a returned answer is the library's word whatever the provider set.
- `read` of at most one field with no `lease` and no `unless_revision` goes through the cache when it is on.
  `list`, `look` and `places` never do.
- `places` is the provider's answer as it is: a provider that keeps no places is `Error::Fault` with `unsupported:
  true` (see `ProviderInfo::can_place`). A reference never names a place; an item is found by its id wherever it
  sits.
- `hold(&self, instance: &str, &Holding, wait: Duration) -> Result<Held, Error>` asks again while others hold the item, for `wait`.
- `watch(&self, instance: &str, Watching) -> Result<Watched, Error>` returns when an item changed or `wait_ms` is over, and drops what
  the cache held of it. It opens nothing and asks nobody. A provider that does not tell of changes is looked at every 3 seconds,
  and at once when this library wrote. In a browser neither call waits.
- `write` and `remove` drop what the cache held of the item; `lock` drops what it held of the instance, and an
  instance seen answering `Locked` is dropped too.
- `lock` of a provider that cannot lock, and any slot a provider does not offer, is `Error::Fault` with
  `unsupported: true`.
- `instances` builds each instance without asking a person (it clones the caller with `attended = false`); one that
  cannot be built is listed with `why` and no state. It never shows a setting.
- `providers` lists what the registry offers of the kind, available or not, with the reason; a provider whose table
  does not fit the kind is listed unavailable.

Changing instances while the library runs, for a host that edits the configuration (the desktop app):

```rust
Guacara::settings_schema(&self, provider: &str) -> Option<Value>       // the provider's settings schema; None if not offered
Guacara::instance_settings(&self, instance: &str) -> Option<&InstanceSettings>
Guacara::vaults(&self, instance: &str, &Caller) -> Result<Vaulted, Error>          // unlocks nothing, asks nobody; from `state` where the provider does not tell
Guacara::ways(&self, &Caller) -> Vec<Vec<Way>>    // the vaults with more than one way: same id and revision; own instances first; asks other machines over their link
pub struct Way { pub instance: String, pub within: String /* "" for an instance that is one vault */ }   // non_exhaustive
Guacara::describe(&self, instance: &str, &Caller) -> Result<ProviderInfo, Error>   // builds it if needed
Guacara::check_instance(&self, name: &str, &InstanceSettings) -> Result<(), Error>
Guacara::set_instance(&mut self, name: &str, InstanceSettings) -> Result<(), Error>
Guacara::remove_instance(&mut self, name: &str) -> Result<InstanceSettings, Error>   // UnknownInstance if absent
```

- `check_instance` refuses an empty name, an `unlock_with` naming the instance itself, a provider not offered or not
  available, settings the provider's schema refuses, and **every sensitive setting that is not a reference** to
  another instance (`Error::Settings`, naming the setting, never its value). So settings saved this way never hold a
  secret; a file written by hand still may.
- `set_instance` checks, adds or replaces the instance (built again at its next use) and refuses a circle of
  references (`Error::Loop`) leaving the old one in place. Neither writes a file: see `Settings::write_file`.

## Routes to the network (feature `routes`)

```rust
Guacara::route_kinds(&self) -> Vec<RouteKind>
Guacara::routes(&self) -> &BTreeMap<String, RouteSettings>
Guacara::check_route(&self, name: &str, &RouteSettings) -> Result<(), Error>          // sends nothing, reads no secret
Guacara::set_routes(&mut self, BTreeMap<String, RouteSettings>) -> Result<(), Error>  // all of them; changes nothing on an error
pub struct RouteKind { pub id, pub title: String, pub description: Option<String>, pub settings: Option<Value> /* schema */,
                       pub references: Vec<String> /* settings that take a reference */, pub ready: bool /* needs no settings */ }   // non_exhaustive
```

- `InstanceSettings::route` names one of `Settings::routes`, or a kind that is `ready` (`direct`, `system`). Every `Host::fetch` of
  that instance's provider then goes by it; `run`, `carry` and `file` are the host's as before. Absent, the host's own `fetch`.
- A route that is unknown, cannot be opened or whose proxy does not answer is an `unreachable` fault: **no other way is tried**.
- A route is opened at its first request and shared by the instances that name it. A password is not a setting: `password_env` names an
  environment variable, `password_secret` a reference (`secret:<instance>/<item>#<field>`), read for whoever asks first. A route
  whose password is behind itself is a circle (`Error::Loop`).
- A provider that connects by itself (`SettingUse::MachineAddress`) is refused a route by `check_instance` and `set_instance`.
- Without the feature a `route` is refused by `check_instance`, and an instance that names one reaches nothing.
- Libraries in `Settings::libraries` that declare the kind `network_route` (`batey-net`) add kinds.

## Using a secret without reading it (feature `inject`: `guacara::inject`)

```rust
pub enum Target { Env(String), Stdin, File(String) }
pub struct Binding { pub target: Target, pub reference: Reference }
pub fn resolve(&Guacara, &[Binding], &Caller) -> Result<Resolved, ResolveError>
pub enum ResolveError { Invalid(String), NotDone { reference, outcome, why, needs_person }, Failed { reference, error: Box<Error> } }
Resolved::short_values(&self) -> usize          // values under MIN_MASKED (4) bytes, which are not masked

#[non_exhaustive] pub struct Program { pub program: String, pub args: Vec<String>, pub timeout: Option<Duration>,
                                       pub mask: bool /* true */, pub inherit_stdin: bool /* false */,
                                       pub not_from_current_dir: bool /* false; Windows */ }
Program::new(program, args) -> Program
pub fn launch(&Program, Resolved, interrupt: &AtomicBool, sink: &mut dyn FnMut(Stream, &[u8]) -> bool)
    -> Result<Ended, LaunchError>
pub enum Stream { Out, Err }
pub enum Ended { Exited(i32), TimedOut, Interrupted, Stopped }
pub enum LaunchError { Scratch, Start(String), Wait }

pub struct Patterns; Patterns::new(values) -> Patterns; Patterns::masker() -> Masker   // Masker::{push, finish}
pub const MASK: &[u8] = b"****"; pub const MIN_MASKED: usize = 4;
pub fn generate(length: Option<usize>, charset: Option<&str>) -> Result<Secret<String>, GenerateError>
pub fn charset(name: &str) -> String            // alnum alpha lower upper digits hex symbols; else the characters themselves
pub const DEFAULT_LENGTH: usize = 24; pub const MAX_LENGTH: usize = 4096;
```

- `resolve` reads each binding with `Guacara::resolve` (the unlocking rules above) and stops at the first that is not
  done. An environment variable name twice, an empty one, one with `=`, or two for standard input is `Invalid`.
  Nothing it returns prints a value.
- `launch` runs the program over the calling process's environment plus the named variables, never an argument. A
  value for `Stdin` is written to a pipe that is then closed; without one the program's input is null, or this
  process's own with `inherit_stdin`. A `File` value is written to `secret-<n>` in a new directory (`0700`; files
  `0600` on Unix; on Windows the user's own temporary directory's permissions) whose path is the value of the
  variable; the directory is removed when `launch` returns. Output goes to `sink` in the order it arrives, masked
  when `Program::mask`: every value of 4 bytes or more, longest first, also when split across reads (a value is held
  back only while it could still become one). `sink` answering `false` ends the program.
- The program and everything it started (a job object on Windows, a process group on Unix) end at the time limit,
  when `interrupt` is raised, or when `sink` says stop. `Exited` is the code, or 128 plus the signal on Unix. A
  program that exits but leaves a process holding its output is waited for until that ends or a limit passes.
- Not promised: a value printed in another encoding is not masked; files stay after a hard kill of the calling
  process (owner-only).
- `generate` draws evenly (no modulo bias) from the operating system's random source; a charset of fewer than two
  different characters, or a length of 0 or over 4096, is refused.

```rust
pub enum Source { Reference(Reference), Generate { length: Option<usize>, charset: Option<String> }, Public(String),
                  Value(Secret<String>) }                       // #[non_exhaustive]
pub struct FieldSpec { pub name: String, pub source: Source }
pub fn build_fields(&Guacara, &[FieldSpec], &Caller) -> Result<Built, ResolveError>
pub struct Built { pub fields: Vec<Field>, pub generated: Vec<(String, Secret<String>)> }
```

- `build_fields` makes the fields of a `Writing`: a `Reference` is read inside the process with the unlocking rules
  of `resolve` (its kind and encoding come along; one that is not done is `NotDone`, naming it), a generated value is
  also given back in `generated` for a caller that may show it, `Public` marks the field public. A name empty or
  used twice, or a value that cannot be generated, is `Invalid`.

## Tools for agents (feature `mcp`: `guacara::mcp`; `guacara mcp`)

```rust
pub fn serve(&Guacara, &AgentSettings, interrupt: &AtomicBool, input: impl BufRead, output: impl Write)
    -> std::io::Result<()>          // until `input` ends
pub const REVISIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
```

The Model Context Protocol, `tools` only, as newline-delimited JSON-RPC 2.0 (what an agent host starts as a
subprocess), one request at a time, JSON read and written with `guatiao-serde`. `initialize` is answered with the
client's revision when it is in `REVISIONS`, else the first; `ping`, `tools/list` and `tools/call` are served;
notifications get no answer; a bad line is a `-32700` answer and the server goes on; an unknown method is `-32601`
and an unknown tool `-32602`. Nothing but protocol messages is written to `output`. Every tool call is made as the
caller `who = "mcp"`, `on_behalf` = the client's `clientInfo` (`name version`), `attended = false`, `purpose` = the
call's `purpose` argument; the server never prompts, so a locked instance answers `locked` with `needs_person`.

A result is `content` (the document as text) and `structuredContent` (the same document), with `isError` true for
any outcome that is not done. The document always has an `outcome` word (`done`, `missing`, `locked`, `refused`,
`conflict`, `unavailable`, ..., or `invalid` for arguments that do not fit) and, when it is not done, a `why`; no
error carries a value.

| Tool | Arguments (all take `purpose`) | Result |
| --- | --- | --- |
| `list_instances` | none | `instances`: name, provider, title, state |
| `state` | `instance` | `state`; `needs_person` when locked |
| `list_items` | `instance`, `query?`, `host?`, `under?`, `deep?` | `items` (at most 500, `truncated`): fields by name, kind and `public`, and `places`, never a value |
| `list_places` | `instance`, `under?`, `deep?` | `places`: `place` (as people write it), `segments`, `title`, `kind`, `writable`, `items` |
| `look_item` | `reference` | `item` as above |
| `add_item` | `instance`, `item?`, `title?`, `kind?`, `hosts?`, `places?`, `fields[]` | `item`, `revision`, `generated` (names only); a conflict when the item is there; only where `agents.write` names the instance |
| `update_item` | as `add_item` plus `drop[]`, `expect?`; `item` required | as `add_item`; `missing` when no item is stored under exactly that id; only where `agents.write` names the instance or the item |
| `use_secret` | `program`, `args[]`, `env{NAME: ref}`, `stdin: ref`, `files{NAME: ref}`, `timeout_seconds` (1 to 600, default 60) | `exit_status` (or `timed_out`/`stopped`), `stdout`, `stderr` masked and at most 64 KiB each (`output_limit_reached`) |
| `read_secret` | `reference` | `field` and `value`, only where `agents.reveal` names it |

A field of `add_item` and `update_item` is `{name}` plus exactly one of `reference` (another secret, read inside the
server), `generate` (`{length?, charset?}`, a new random value never returned), `public` (text, kept public) or
`value` (a plain secret, accepted only with `agents.accept_values`). A place is text as people write it
(`Work/Servers`, `\/` for a slash inside a name, `/` the top); `places` replaces where the item sits, `[]` is the
top.

The `agents` settings (all refuse by default; unknown keys are refused; a tool they refuse stays listed and answers
`refused` with the setting's name). The other tools change nothing:

| Setting | Default | Allows |
| --- | --- | --- |
| `agents.accept_values` | `false` | a plain secret value in an `add_item`/`update_item` call; refused, the answer says to use a reference or `generate` |
| `agents.run` | `"never"` | `use_secret` to run a program: `"allowlist"` (only the strings in `agents.programs`, matched exactly as the agent names the program) or `"any"`; refused, the answer names the setting |
| `agents.programs` | `[]` | with `run = "allowlist"`, the programs: a bare name, looked for in the absolute folders of the server's own `PATH` and never in the current directory (on Windows a `.bat` or `.cmd` with its extension), or an absolute path. The file found is what starts |
| `agents.variables` | `[]` | with `run = "allowlist"`, the names `env` and `files` may use, exactly (on Windows in any letter case); with `"any"`, every name |
| `agents.reveal` | `[]` | `read_secret` to give a value: `"<instance>"` or `"<instance>/<item>"` entries, the item by its stored id letter for letter, or `"<instance>/<vault>/"` for all of one vault of another machine's; refused, the answer names the setting and suggests `use_secret`. Once it names anything, a `reference` in `add_item` and `update_item` is accepted only for what it names, wherever the copy goes |
| `agents.write` | `[]` | writing: `"<instance>"` (`add_item`, and `update_item` of any item) or `"<instance>/<item>"` (`update_item` of the item stored under exactly that id), or `"<instance>/<vault>/"` (`update_item` of any item of that vault of another machine's) |
| `agents.hosts` | `false` | `hosts` in `add_item` and `update_item`, also an empty list: an item's hosts decide which sites its login is filled in on |

The command's `mcp` subcommand serves on standard input and output with the configuration's `agents` settings; an
interrupt or termination ends a running program, removes its files and ends the server one second later. A program
`use_secret` runs has the server's environment and current directory plus the named variables, and its output is masked
as `run` masks it; with an allowlist, on Windows, `NoDefaultCurrentDirectoryInExePath` too. Allowing a program allows
everything its arguments, its configuration and the files of the current directory can make it do: an allowlist does
not hold back a shell, an interpreter or a program that starts others (`git -c alias.x=!…`).

## Settings (`guacara::Settings`)

```rust
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Default)]   // unknown keys refused
pub struct Settings { pub instances: BTreeMap<String, InstanceSettings>, pub cache: CacheSettings, pub agents: AgentSettings,
                      pub ssh_agent: SshAgentSettings, pub peers: BTreeMap<String, PeerSettings>,
                      pub serve: ServeSettings, pub programs: BTreeMap<String, ProgramSettings>, pub libraries: Vec<PathBuf>,
                      pub routes: BTreeMap<String, RouteSettings> }
pub enum Access { None /* default */, Read, Modify, Full }              // Ord: each gives what the one before gives
pub struct PeerSettings { pub id: String, pub address: Option<String>, pub certificate: Option<String>, pub access: Access, pub keys: Vec<String> /* [] */,
                          pub secrets: Vec<String> /* [] */, pub write: Vec<String> /* [] */, pub rules: Vec<Rule> /* [] */,
                          pub confirm: bool /* true */ }
// An entry of `keys`, `secrets` or `write`, and `on`: `<vault>`, `<vault>/<item id>`, or `<vault>/<path>/` for all beneath, such as one vault of another machine's
pub struct Rule { pub on: String, pub place: Option<String> /* none: all of `on` */, pub allow: Vec<String> /* [] */, pub deny: Vec<String> /* [] */ }
pub struct ProgramSettings { pub id: String, pub by_key: bool /* false: over the link */, pub runs_programs: bool /* false */, pub path: Option<String>, pub access: Access, pub secrets: Vec<String> /* [] */,
                             pub write: Vec<String> /* [] */, pub rules: Vec<Rule> /* [] */,
                             pub confirm: bool /* true */ }   // as_peer(&self) -> PeerSettings
pub struct ServeSettings { pub listen: Option<String> /* none */, pub certificate: Option<PathBuf>, pub certificate_key: Option<PathBuf> /* the same file */, pub browser_origins: Option<Vec<String>> /* guacara_link::EXTENSION_ORIGIN; "*" any */, pub announce: bool /* false */, pub http: Option<String> /* none */, pub http_in_app: bool /* false */, pub http_hosts: Vec<String> /* [] */, pub http_origins: Vec<String> /* [] */, pub identity: Option<PathBuf>,
                           pub most_through: Option<u32> /* 3 */, pub most_links: Option<u32> /* 32 */, pub most_links_of_one: Option<u32> /* 4 */,
                           pub in_app: bool /* false */,
                           pub programs_in_app: bool /* false */, pub door: Option<String>,
                           pub programs_id: Option<String> /* the app's id, written by the app */ }
pub struct SshAgentSettings { pub keys: Vec<String> /* [] */, pub confirm: Vec<String> /* [] */,
                              pub endpoint: Option<PathBuf>, pub in_app: bool /* false */ }
pub struct InstanceSettings { pub provider: String, pub settings: Map, pub unlock_with: Option<Reference>,
                              pub route: Option<String> /* the host's own way */, pub passes_on: bool /* false */, pub passes_on_keys: bool /* false */, pub signs_sha1: bool /* false */ }
pub struct RouteSettings { pub provider: String /* system, direct, manual, pac, or a library's */, pub settings: Map }
pub struct CacheSettings { pub enabled: bool /* false */, pub ceiling: u64 /* 300 s */,
                           pub serve_when_unreachable: bool /* false */, pub max_entries: u32 /* 1024 */,
                           pub file: Option<CacheFileSettings>, pub file_allowed: bool /* true */,
                           pub serve_fresh_from_file: bool /* false */ }
pub struct CacheFileSettings { pub path: PathBuf, pub key: Option<Reference> /* text */, pub ask: bool /* false */ }
pub struct AgentSettings { pub accept_values: bool /* false */, pub run: RunPolicy /* never */,
                           pub programs: Vec<String> /* [] */, pub variables: Vec<String> /* [] */, pub reveal: Vec<String> /* [] */,
                           pub write: Vec<String> /* [] */, pub hosts: bool /* false */ }
pub enum RunPolicy { Never, Allowlist, Any }          // "never" | "allowlist" | "any" in a file
AgentSettings::check_value(&self) -> Result<(), Denied>
AgentSettings::check_run(&self, program: &str) -> Result<String, Denied>   // what to start: with an allowlist an absolute file
AgentSettings::check_variable(&self, name: &str) -> Result<(), Denied>     // a name in `env` or `files`
AgentSettings::check_reveal(&self, instance: &str, item: &str) -> Result<(), Denied>
AgentSettings::check_copy(&self, instance: &str, item: &str) -> Result<(), Denied>   // of a `reference` source
AgentSettings::check_write(&self, instance: &str, item: Option<&str>) -> Result<(), Denied>   // no item: adding one
AgentSettings::check_hosts(&self) -> Result<(), Denied>
pub struct Denied { pub why: String }                 // names the setting that would allow it; never a value
// feature config-file
Settings::default_path() -> Result<PathBuf, Error>        // guacara/guacara.cfg in %APPDATA%; $XDG_CONFIG_HOME, else ~/.config
Settings::from_file(&Path) -> Result<Settings, Error>     // .cfg: TOML, or what a first line names (#!json); .toml; .json. Relative `libraries`,
                                                          // `cache.file.path`, `serve.identity`, `serve.certificate(_key)` and a `unix:` path in `serve.door` are made relative to the file's directory
Settings::from_slice(&[u8], name: &str) -> Result<Settings, Error>   // `name` is the file's: its extension and the first line choose the format
Settings::to_text(&self, name: &str) -> Result<String, Error>        // JSON for a `.json` name, else TOML; LF, trailing newline
Settings::write_file(&self, &Path) -> Result<(), Error>              // makes the folder and replaces the file by a rename, under a lock on
                                                                     // `.<name>.lock` beside it. Keeps the format of the file there, the first line that
                                                                     // names it and the paths it writes relative, while they are the same place. TOML:
                                                                     // only what differs is written, comments and order stay; JSON is written whole.
                                                                     // A new file is 0600 on Unix; one that is there keeps its mode
Settings::change_file<T>(&Path, impl FnOnce(&mut Settings) -> T) -> Result<T, Error>   // read, changed and written under that lock; no file: the
                                                                     // defaults; a file that cannot be read is an error and stays
Settings::make_absolute(&mut self, dir: &Path)                       // the paths `from_file` makes relative to the file's directory, made so for a file in `dir`
```

`InstanceSettings::settings` is the provider's own settings: they are checked against the provider's schema before it
is built, and an unknown key is refused. `unlock_with` is a reference in text (`secret:keys/master#password`). A
setting the provider's schema marks sensitive (at any depth) may be written as a reference and is resolved through
that instance before the provider is built; a text there that begins `secret:` must parse as a reference
(`Error::Settings` otherwise), so a literal secret that begins `secret:` cannot be written there. `Debug` of
`InstanceSettings` and `Settings` never prints a provider's settings. A secret written literally in a file is as
safe as the file.

The cache (`CacheSettings`): entries are keyed by instance, item and field and hold their fields as `Secret` values,
wiped when dropped. An entry ends at the sooner of the read's `expires_in`, any field's `expires_in` and `ceiling`
(none of them zero); until `ask_again_in` it answers without a call; past it the provider is asked with
`unless_revision` and an `unchanged` answer keeps the entry (its times counted again), a new revision replaces it.
A provider answering `Unreachable` past `ask_again_in` is answered from the entry only with
`serve_when_unreachable` and only before the entry's end; any other outcome drops the entry. A read under a lease
(asked or answered) is never kept. A full cache (`max_entries`) keeps what it has.

The offline copy (`cache.file`, feature `cache-file`): a `guacara-sealed` file the entries are also written to while it
is open, whole, on every change (each entry's end and `ask_again_in` in seconds since the Unix epoch), so they
outlive the process. It is off (`CacheState::Off`) unless `enabled`, `file` and `file_allowed` are all set and the
feature is on. It opens by `cache_unlock` with a password (a password slot `passphrase`) or with none by the key
`file.key` names (32 bytes in base64, read without the cache and never kept in it; a key slot `key`); a file
that is not there is made with that one slot, and a wrong password or key is `Outcome::Refused`. With `key` it
also opens by itself, once, the first time a read goes through the cache; a failure is logged and leaves it
locked. Opening loads what it holds that has not ended (its life cut to `ceiling`), beside what memory holds,
which wins. With `ask` (off by default) an attended caller's person is asked for the password, once and at most three
times in a row, at the first read through the cache, when the file is there and no key opened it. An entry loaded from it answers only when its provider answers `Unreachable` and
`serve_when_unreachable` is on, or, with `serve_fresh_from_file`, until its `ask_again_in`; once the provider
answers, it is an ordinary entry. `cache_lock` wipes every entry and closes the file, and the key opens it again
only through `cache_unlock`. A write that fails closes the file and is logged; the cache answers all the same.
An older copy of the file put in its place while it is open drops what the file had given the cache, closes it and
logs a warning; the cache goes on from memory. A write that cannot take the file's lock within 5 seconds is skipped
and logged. Two processes on one file: a write over what the other wrote first takes over what that one added, changed and
forgot, except an entry this process changed itself since its last write. What the other added counts as loaded from the
file. Until its next write a process does not see the other's changes.

## Signing (`Guacara::sign`; feature `sign`: `Guacara::public_keys`, `guacara::KeyInfo`)

```rust
#[non_exhaustive] pub struct KeyInfo { pub instance: String, pub item: String, pub title: Option<String>,
                                       pub public_key: String /* one OpenSSH line */ }
```

`sign` asks a provider that signs itself (`can_sign`). For any other, with the feature `sign`, the item is one of kind
`key` whose field of kind `key` (`private_key` when several are) is an OpenSSH private key: Ed25519, ECDSA over P-256,
P-384 or P-521, RSA with SHA-256 or SHA-512 (the default). The field is read past the cache for each signature, wiped
after it and never in an answer. `Refused`: an algorithm the key does not have, one that hashes with SHA-1
unless the instance's `signs_sha1` is on (whoever signs), a key under a passphrase, an item that is no key. Without the feature: `Fault` with `unsupported`.

`public_keys` answers the items of kind `key` an instance holds (or the one item), each with its public key: the
item's public field `public_key`, else worked out from the private key, read once for each revision of the item. What
does not answer gives none, and a warning in the log says why.

## The SSH agent (feature `ssh-agent`: `guacara::ssh_agent`; `guacara ssh-agent`)

```rust
pub struct SshAgent<'a>;                                              // Debug
SshAgent::new(&'a Guacara, SshAgentSettings, Caller) -> SshAgent<'a>
SshAgent::without_relaying(self) -> Self                              // offers no key of an instance that `relays`
SshAgent::confirming_every_use(self, every: bool) -> Self             // asks about every key, whatever `confirm` names
SshAgent::answer(&self, from: &str, request: &[u8]) -> Vec<u8>        // one message in, one out, both without their length
pub fn listen(endpoint: Option<&Path>) -> Result<Listener, Error>     // coqui_transport_pipe::Listener; None: this user's own
pub fn serve(&Listener, stop: &AtomicBool, answer: &(dyn Fn(&str, &[u8]) -> Vec<u8> + Sync))   // blocks until `stop`
pub fn failure() -> Vec<u8>                                           // SSH_AGENT_FAILURE
pub fn is_answered(request: &[u8]) -> bool                            // listing or signing
pub const MAX_MESSAGE: usize = 256 KiB; MAX_CONNECTIONS: usize = 32;
```

It answers `SSH_AGENTC_REQUEST_IDENTITIES` and `SSH_AGENTC_SIGN_REQUEST`; every other request, a malformed one and one
past `MAX_MESSAGE` is `SSH_AGENT_FAILURE`, decided by its number before anything is decoded. `keys` and `confirm` name
an instance (`vault`: every item of kind `key`) one item (`vault/github`, its id letter for letter as it is stored), or one vault of another machine's (`desk/lab/`);
an identity's comment is `<instance>/<item>`. A `keys` entry a provider finds by a title or another spelling offers
nothing, and the log names the stored id. A `confirm` entry that is no stored id asks about every key of its instance,
one that names no instance, or one that is locked or does not answer, about every key, and a key two entries hold is
asked about when either says so. A key in `confirm` is used only when `caller.attended`, the library has an `Asker` and it answers
`true`, asked at every use; otherwise refused. An RSA key signs with SHA-256 or SHA-512 as the request's flags say, and
a request with neither is SHA-1, made only where the instance's `signs_sha1` is on; one with a flag it does not know is refused. A certificate is not offered.

With no endpoint named it is `$XDG_RUNTIME_DIR/guacara-ssh-agent.sock` (or in `$TMPDIR`), and on Windows, where all users
share the names, `\\.\pipe\guacara-ssh-agent-<SID>` with this user's SID: read it from `Listener::name`, or from the line
the command prints. The endpoint opens to this user alone: a socket of mode 0600, refused in a directory others write to, or a pipe whose
descriptor names this user and takes no client of another machine; a connection whose user is not this one is closed.
A message has ten seconds to come in once it began. Every request leaves a `tracing` event at `info` with the target
`guacara::served`: `from`, `instance`, `item`, `outcome`, `why`; never the data or the signature.

## Announcing and finding (feature `near`: `guacara::near`)

```rust
pub const SERVICE: &str = "_guacara._tcp";
near::announce(at: SocketAddr, &Network) -> Result<Announced, near::Error>   // where it listens; announced until the Announced is dropped
near::look(&Network) -> Result<Look, near::Error>;  Look::next(&mut self, wait: Duration) -> Result<Option<Change>, near::Error>
// batey::near's: Announced, Change { Here(Near), Gone(id), More }, Error, Look, MOST, Near { id, name, port, addresses, words }, Network
```

The host decides when: nothing here reads `ServeSettings::announce`. Announced are this computer's name, the port and `v=1`; no
vault and no id. What is heard proves nothing: pair with it, or dial it with the id pairing gave. `Error::OnlyHere` for a loopback address.

## Sharing from a program (feature `serve`: `guacara::serve`)

```rust
pub trait Keeper: Send + Sync {                                       // what the host gives; called from any thread
    fn now(&self) -> (Guacara, Settings);                             // instances, peers, programs, ssh_agent as they are; quick
    fn change(&self, change: &mut dyn FnMut(&mut Settings) -> Result<(), String>) -> Result<(), String>;  // whole or not at all
    fn ask(&self, question: Question, stands: &dyn Fn() -> bool) -> Verdict;   // blocks; holds no lock `now` needs
}
pub struct Shares;                                                    // Clone, Debug; clones share what is remembered
Shares::new(name: &str, Arc<dyn Keeper>) -> Shares                    // callers: <name>-ssh-agent, <name>-machines, <name>-programs
    .serve_programs(&self, &pipe::Listener, &Identity, &Arc<AtomicBool>)       // guacara_link::door::listen; each blocks until the flag
    .serve_machines(&self, &guacara_link::Listener, &Identity, &Arc<AtomicBool>)
    .serve_keys(&self, &pipe::Listener, &Arc<AtomicBool>)                      // ssh_agent::listen
    .serve_http(&self, TcpListener, &Arc<AtomicBool>) -> Result<(), Error>     // feature `rest`, below: the programs with `by_key`
    .forget_program(&self, path: Option<&str>)                        // may be asked about again at once
pub enum Wants { Sign, Read, Add, Change, Remove, Allow }
pub struct Question { id: u32, wants, machine, machine_id: Option<PeerId>, program, program_id: Option<PeerId>, program_path,
    asked_first: Option<PeerId> /* of a request who asks passes on, as it told */, instance: String, item: String, title, renamed, sites, becomes, kind, fields, dropped, private_key: bool }   // non_exhaustive
pub enum Verdict { Yes, Allowed(Given), No, TimedOut, Withdrawn }     // non_exhaustive
pub struct Given { pub access: Access, pub confirm: bool }
pub struct Questions;                                                 // Default, Debug: a queue a Keeper may ask through
Questions::{ask(&self, Question, stands) -> Verdict, shown(&self) -> Option<Shown>, answer(&self, id, yes), allow(&self, id, Given),
    refuse_all(&self, id), look_again(&self)}
pub struct Shown { pub question: Question, pub behind: u32, pub same: u32 }
```

- The host's settings are its own: nothing here reads or writes a file. `change` is called once for each program the person was
  asked about, a refused one too (`Access::None`); one that could not be kept gets nothing.
- `Wants::Allow` is answered by `Verdict::Allowed` alone, with what the program may use; a plain yes gives nothing.
- After a no, programs that run from the same place are not asked about for a minute, longer after each that follows, a day at most;
  four are asked about at once. A program is told apart by its key; where it runs from is what the system said, to be shown.
- `Questions` shows one at a time, of another machine or program than the last when one waits, for two minutes; an answer counts only
  for the one shown. Raise the flag of what is served, then call `look_again`, and what waits ends.
- A question's texts were written by a vault, a program or another machine: draw them as plain text.

## Over HTTP (feature `rest`: `guacara::rest`; `guacara serve --http`, `guacara clients`)

```rust
pub const KEY_PREFIX: &str = "guacara_";
rest::new_key() -> Result<(Secret<String>, PeerId), Error>            // the key, kept nowhere, and the id to keep for it
pub struct Reach { pub hosts: Vec<String> /* [] */, pub origins: Vec<String> /* [] */ }   // Default, non_exhaustive; Reach::of(&ServeSettings)
pub type Runs = Box<dyn Fn(&PeerId) -> Option<AgentSettings> + Send + Sync>;   // what a key may run
rest::may_run(&Settings, &PeerId) -> Option<AgentSettings>            // None without the program's runs_programs
rest::serve(TcpListener, Arc<dyn guacara_link::Serving>, Reach, Runs, &Arc<AtomicBool>) -> Result<(), Error>   // blocks; any address
```

| Request | Answer |
| --- | --- |
| `GET /v1/vaults` | `Vaulted` |
| `GET /v1/items?query=&host=&under=&deep=&after=&limit=` | `Listed` |
| `POST /v1/items` with a `Writing` | `Written` |
| `GET /v1/items/ID` | `Looked` |
| `PATCH /v1/items/ID` with a `Writing` | `Written` |
| `DELETE /v1/items/ID?expect=` | `Written` |
| `GET /v1/items/ID/fields?name=&unless_revision=` | `Read`, with the values; `name` once for each field |
| `POST /mcp` with a message of the Model Context Protocol | its answer; 202 for one that takes none |

- For a script with neither this library nor the link. `Authorization: Bearer KEY`; `ID` is the id a listing gives, its `/` as `%2F`.
  Bodies are the models as JSON. The status: 200 done, 202 waiting, 400 not understood, 401 no known key, 403 refused, 404 missing,
  409 conflict or ambiguous, 422 needs input, 423 locked, 429 more than 4 of one key or 32 in all wait, 502 unreachable, 503 unavailable.
- A key is a program of the settings with `by_key = true`: its grants, rules and `confirm` count as for any other. Its id is made from
  the key in a way of its own, so an id on the link is good for nothing here, nor the other way round.
- The defaults are for this computer, and each can be changed. A web page is answered when `serve.http_origins` names where it is from
  (`*` any), with what its browser asks for first. A `Host` that is a name other than `localhost` is answered when `serve.http_hosts` has
  it (`*` any); an address always is, since a page that points its own name here cannot name one.
- `/mcp` is for an agent: `list_vaults`, `list_items`, `look_item`, `read_secret`, `add_item`, `update_item`, `remove_item`, over the
  same requests, so the key's grants decide and the `agents` settings, which are for `guacara mcp`, do not.
  A key with `runs_programs = true` (off by default) has `use_secret` too: a program runs here, as this user, when `agents.run`,
  `agents.programs` and `agents.variables` allow it, with values read as every read of the key is. A person is asked about the
  values, not about the run. An item is `<vault>/<item>`; a
  field to write takes one of `generate`, `public` and `value`. It has no session and no stream (`GET` is 405).
- HTTP is not encrypted. On `127.0.0.1` nobody else is on the way. On an address other machines reach, whoever is reads keys and values:
  the command warns and serves; put something that encrypts in front of it (a TLS proxy, an SSH tunnel), or use the link, which is
  encrypted. Whoever listens on the port first, another user of this computer too, is sent the key: keep the port the same.

## Paired machines (feature `peers`: `guacara::peers`; `guacara serve`, `guacara peers`)

```rust
pub struct Peers;                                                     // Debug; impl guacara_link::Serving
Peers::new(Arc<Guacara>, Caller, now: impl Fn() -> BTreeMap<String, PeerSettings> + Send + Sync + 'static) -> Peers
Peers::programs(Arc<Guacara>, Caller, now: impl Fn() -> BTreeMap<String, ProgramSettings> + Send + Sync + 'static) -> Peers
pub const KEPT_FOR: u64 = 300;                                        // seconds
/// Each field once: the secret ones the item holds first, then those it does not say it has, then the public ones.
pub fn fields_in_question(item: &ItemInfo, fields: &[String]) -> Vec<String>;
pub const MAX_SITES: usize = 10;                                      // new ones in a change that is asked about
/// Each site of a change once, by its host: those the item does not have first, and how many those are.
pub fn sites_in_question(item: Option<&ItemInfo>, sites: &[String]) -> (Vec<String>, usize);
pub fn reads_private_key(item: &ItemInfo, fields: &[String]) -> bool; // no fields: the main one; kind `key`, public or not
```

`guacara_link::serve(&listener, &identity, &(Arc::new(Peers::new(..)) as Arc<dyn Serving>), &stop)` serves them. `now` is
called for every request and once a second while one runs, so it should answer from what is true then. A peer is the one entry whose `id` is the
key its link proved; two entries with one id are refused both.

- `Peers::programs` is the same for other programs of this user, over `guacara_link::serve_door`: one set of rules decides both,
  and a program signs only with `Full`. An entry that may use nothing is one that was refused.
- A host that makes a `Peers` for each request gives them one `Memory` (`Default`, `Clone`) with
  `Peers::through_at_most(self, usize) -> Self` (3), `Peers::remembering(self, &Memory) -> Self`. It holds where listings go on, the question that waits of each peer (one at a
  time; several with `Memory::queueing()`, for an `Asker` that queues them itself; of 16 peers at most at once), and how the
  last ones ended: after three in a row without a yes the peer is refused unasked for 10 s, twice as long after each that
  follows, at most 10 minutes.
- `access` is over every instance, those added later too. `Read`: list, look and read, but no private key. `Modify`: add
  and change items as well. `Full`: remove items, read private keys and sign with them as well. `keys`, `secrets` and
  `write` give more, each where it names; a removal needs `Full`.
- `rules` are exceptions about one instance or one item by its id, nearer than all of these: the item's over the instance's, the
  instance's over `access`, and of two about the same a deny over an allow. They name `read`, `modify`, `full` or the acts
  `item.see`, `item.read`, `item.add`, `item.change`, `item.remove`, `key.read`, `key.use`, and four that are in no level: with `session.use` the others hold for items of kind
  `session`, and of no kind, too; `item.place` takes a write's `places`, `item.options` its `options`, and `item.lease` a read under a
  lease, which is told back. With one that cannot be read (an unknown
  act, an `on` that names neither, nothing allowed or denied) the peer may do nothing, and the log says which. An item kept back
  is refused by its id, and by its title it is `Missing`, as one that is not there.
- A rule with a `place` (`on = "work", place = "Operations/Mail"`, a folder or a collection as `Place::parse` reads it) is about what sits
  there and beneath: nearer than one about the vault, farther than one about the item. The deeper place is nearer; what one of an
  item's places denies is denied, whatever another allows. For whoever has only such a rule, an item elsewhere in the vault is
  `Missing`, as one that is not there, and a watch of one that left the place says `gone`. A new item is judged by each of the
  `places` its write names, which needs no `item.place` where the rule that lets it add there is about that place. The rule goes by the
  place's name: after the place is renamed it holds for nothing.
- `write` names an instance (its items and new ones) or one item (changes of it only). It shows those items and reads
  none. A change is written with `create_only` when it is a new item, so nothing that came meanwhile is replaced. Refused:
  a write with `options` without `item.options` or with `places` without `item.place` (a place may share an item), one of kind `session` or of an empty kind without `session.use`, one that names no instance
  while several could take it.
- A change or removal names the revision of the item it was decided on (`expect`), so one that changed since is a
  `Conflict`; after a question the item is looked at again, and one that is not as it was is `Refused`. So is a read of an
  item whose kind or title changed meanwhile.
- A hold to use an item, and seeing who holds it, goes with `item.read`, one to renew it with `item.change`, and ending another's with
  `item.remove`. Its holder is shown as `<name it gives> on <name of the machine>`. A watch goes with `item.see`; an item among those
  it names that may not be seen has the whole refused.
- An instance whose name holds a `/` is not served: a peer names an item `<instance>/<item>`.
- `keys` and `secrets` name an instance or one item (`vault/github`) by its id letter for letter as it is stored: an item
  a provider finds by its title or another spelling is refused, with a warning that names the stored id. `keys` opens
  signing only, `secrets` reading only, and every field of it.
- Not granted, not there and not a name are one answer, `Refused`. Also refused: an instance whose `describe` says
  `relays` (or that cannot be described) and whose `passes_on` is off, an item of kind `session` or whose kind its vault leaves empty without `session.use`, a read that names a lease without `item.lease`, over 32 fields.
- `passes_on` (off): an instance over another machine or program is served like one of this machine's own, its items as
  `<instance>/<their vault>/<item>`, within what is granted here and what the other side gives this machine. Its keys
  sign with `passes_on_keys` (off), and the other machine is not told for whom. `Caller::through` and `Asking::through` carry the ids a request came through, who asked first at the front, which a question names
  and the record keeps (`first`); only the machine that asks is proven, the rest is what it told. A request that came through
  the machine it reaches, or through more than `serve.most_through` (3), is refused. What a rule denies of a path (`desk/personal`) it
  denies of all beneath it, unless a rule about the item allows it; an allow is about its path alone.
- `confirm`: asked through the `Asker` at every signature, read, change and removal, naming the machine, its id, the item
  and the fields (`fields_in_question`), and of a change every field it sets or
  removes, its new kind and title and its sites, by host; one with over `MAX_SITES` new sites is refused unasked; refused unless the answer is
  `true`, and at once when `caller` is not attended. A read
  of so many names the item does not say it has that the question could not name each is refused unasked. Listing and
  looking, which give no value, ask nobody, not to unlock either: they are made for an unattended caller. An instance with
  `unlock_with` is opened by that secret for any request, asking nobody; a library made `without_unlocking` opens none. For a read or
  a signature the instance may ask to be unlocked, for an attended caller, by `unlock_with` or the `Asker`, whose `why`
  then says for whom.
- One question waits for each peer, of any kind and over all its links: until it is answered, a request of that peer that
  needs another is refused (`Asked::Busy`), and one that needs none is answered.
- A peer's settings changed while a request ran give nothing.
- A `Read` done carries `expires_in`: at most `KEPT_FOR`, and 0 when it was confirmed. Its lease is never passed on. The
  library's own cache may answer it.
- A peer sees an item as `<instance>/<item>`, without actions. A page of `list` may be short or empty and have a `next`: a
  number that counts for that peer only, for its last 32 pages and as long as this `Peers` lives.
- Every request leaves an event at `info`, target `guacara::served`: `peer`, `request`, `item`, `outcome`, `why`.

`serve.programs_in_app` (off) has the desktop app answer programs, at `serve.door` (`pipe:NAME`, or `unix:PATH` where there
are sockets; absent, this user's own). It keeps the programs of one user from having to unlock the same vaults each for
itself. It is no wall between programs of one user: any of them can read another's key.

### Other programs of this computer (feature `share`)

A program built with `Builder::shares(IDENTITY)` asks the app for what is locked here, before `unlock_with`, the `Asker` or
a window of the system. IDENTITY is the file with the program's own key, made on first use. The first time, the app asks the person about the
program, and the call waits for the answer.

- Only `read`, `look` and `list` go there, and only for an attended caller. A read with a lease does not, nor does an instance with `/`
  in its name. A write, an action or a signature opens the vault here, as without it.
- An answer of the app is for that call alone: it has `expires_in` 0 and is in no cache, so a vault locked in the app, or a program
  refused there, is so at once.
- It knocks only where `serve.programs_in_app` is on, and speaks only with the key `serve.programs_id` names. The app writes that
  id when the person turns this on; an app that is closed or says no leaves everything as it was, and is asked again after 5 s.
- A page of `list` from the app may be short or empty and have a `next`, which only the app can go on with: once it is closed the
  answer is `Unavailable`, and the listing starts again.
- `Guacara::without_sharing(self) -> Self` is a handle that never asks the app. `Peers::new` uses one: what the app gave this program is
  not given to a paired machine. A program that serves others in another way does the same.

## Asking a person (`guacara::{Asker, Ask, Asked}`)

```rust
pub trait Asker: Send + Sync { fn ask(&self, ask: Ask) -> Asked; }
#[non_exhaustive] pub struct Ask { pub title: String, pub wants: Value, pub instance: String,
                                   pub item: Option<String>, pub why: Option<String> }
#[non_exhaustive] pub enum Asked { Answered(Value) /* sensitive */, Declined, Cancelled, TimedOut, Busy, Nobody }
```

`title` and `why` hold no control, format or line separator character, whatever an item's title, a provider or a machine
says (`guacara_api::question::plain`), each such part at most 200 characters; `item` is the id as it is stored.
Called from the calling thread, for an attended caller only, and the call waits for the answer. `wants` is a schema: a
sensitive string for a secret, an object for a form, or a boolean for a yes or no (the use of a key marked for
confirmation), where only `Answered(true)` is a yes. A host that serves is asked from several threads at once. An asker
ends a question nobody answers by itself (`TimedOut`) and lets nothing typed before it was shown answer it; `Busy` is
for one that was not put, since whoever it is for has one waiting.

## The host (`guacara::ProcessHost`)

`ProcessHost` is a `Host` (`Debug, Clone, Copy, Default`): its base environment is the calling process's own, plus
`Run.env` minus `Run.remove_env`; a service supplies its own `Host` with the minimal environment it wants. It
writes `Run.input` to its standard input, and answers a `Ran` in wiped memory. `timeout_ms` ends the program and every process it started (a job object on Windows, a process group on Unix) and
answers a `Ran` with no status; output past `output_limit` is a fault (the output is wiped, the message quotes
nothing): standard output ends them at once, standard error is told once the program has ended; a program that cannot
start is a fault. What a program leaves behind has half a second to finish its output, and is then ended. On Windows it
has no console window. It does not end a process that left the group on its own (a daemon in its own session) once the
program is gone, search anywhere but the calling process's `PATH`, or limit what the program may touch. The Unix behaviour ran on Linux and macOS: both limits end the program and a sleeper it started, and no process is left.

With the feature `http`, `fetch` makes one exchange with `ureq` through `coqui-syshttp`: the system's proxy and the
operating system's certificate verifier. It refuses an `http` URL unless `Fetch::allow_http` is set, follows at most
five redirects and only within the URL's origin (scheme, host and port; another origin's redirect comes back as the
answer), and applies `timeout_ms` (default 60 s) to the whole exchange and `max_response_bytes` (default 64 MiB) to
the body. A name that does not resolve, a refused connection, a proxy or certificate failure is `error::unreachable`;
the time limit is `timed_out`; the size limit is `too_large`; no message quotes the server. Any status is an answer.
`guacara::fetch_through(&ureq::Agent, Fetch) -> Result<Value, ProviderError>` does the same through an agent of the program's own
(`ureq` 3), for a `Host` with its own proxy or certificates: the agent's are used, its limits of time and redirects are not.
It starts no async runtime. `ureq` hands every byte it sends and receives, passwords and tokens included, to the `log`
crate at level `trace`: a host that forwards `log` records (`tracing-log`, `env_logger`) must leave out the target
`ureq_proto`, whatever level its user asks for. Without the feature, `fetch` is the kind's default: unsupported.

## Reports (`guacara::{Report, Line, ProviderEntry, InstanceInfo}`)

```rust
pub struct Report { pub loaded: Vec<Line>, pub skipped: Vec<Line>, pub failed: Vec<Line> }   // Report::is_clean()
pub struct Line { pub source: String, pub what: String }
#[non_exhaustive] pub struct ProviderEntry { pub id: String, pub name: String, pub version: String,
                                             pub library: Option<String>, pub available: bool, pub why: Option<String> }
#[non_exhaustive] pub struct InstanceInfo { pub name: String, pub provider: String, pub title: Option<String>,
                                            pub state: Option<LockState>, pub why: Option<String>,
                                            pub unlock_with: Option<String> }
```

## Errors (`guacara::Error`)

`#[non_exhaustive]`, `Debug, Clone, PartialEq, Eq, Display, std::error::Error`. No message holds a value.

| Variant | When |
| --- | --- |
| `UnknownInstance { name }` | no instance of that name is configured |
| `Loop { instances }` | instances need each other in a circle; the names, the first repeated at the end |
| `UnknownProvider { instance, provider }` | the registry does not offer the provider |
| `ProviderUnavailable { instance, provider, why }` | offered, but not available here or its table does not fit the kind |
| `Settings { instance, why }` | the settings fail the provider's schema or the provider refuses them; `why` names a key |
| `Route { route, why }` | the route is not there, or its settings are refused; `why` names a setting |
| `NotGiven { instance, why }` | a setting's reference could not be read (locked, missing, ...) |
| `NoField { instance, item, field }` | the answer is done and has no such field (`None`: no main field to give) |
| `Fault { instance, unsupported, message }` | a provider's fault |
| `Config { why }` | the configuration could not be read: path and position, never a line |
| `Serve { why }` | an endpoint could not be made: its name is taken, is no endpoint or is in a shared directory |
| `Cache { why }` | the cache's offline copy is off (the reason), locked when clearing, or cannot be read, made or verified |

## Gotchas

- The models of `guacara_api` are `#[non_exhaustive]`: build a request with `Default` or its constructor and assign
  its fields.
- A `Caller` is the host's claim; `attended` is whether a person can be asked, and the library believes it.
- Two libraries offering one provider id load once; the rest is in `Report::skipped`.
- Keep the plugin libraries' directory out of the working directory's reach: a relative `libraries` path read from
  a file is relative to that file.
- The library holds the registry behind a lock only to find an offer; provider calls run outside it.
