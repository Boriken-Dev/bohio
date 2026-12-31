# `bohio-api` — API header

Header-file-style reference for the `bohio-api` crate: every public item with its signature, contract and gotchas, so the
crate can be used without reading its source. It ships inside the package and is self-contained. Development documentation lives
with the source at <https://github.com/Boriken-Dev/bohio>.

| Feature | Adds | Default |
| --- | --- | --- |
| `testing` | `bohio_api::testing`: in-memory sources for tests | off |
| `shared-password` | `bohio_api::sign_in`: one account's password shared by the clients that sign in to it (it adds `tokio`'s `sync`) | off |

MSRV Rust 1.89. Depends on `guatiao` (a git revision, feature `provider`), re-exported as `bohio_api::guatiao`.
`#![forbid(unsafe_code)]`: guatiao's macros generate the C shims safely. Version `0.0.0-alpha.0`, not published.

Imports: the root holds the seven source traits (`TerminalSource`, `DesktopSource`, `PowerSource`, `MediaSource`, `ExecSource`,
`FilesSource`, `DiscoverySource`), the object kinds (`Terminal`, `Search`, `DesktopSession`, `SoundSession`, `VideoSession`, `BlockReader`, `Process`, `Directory`, `DirReader`, `File`, `Asker`, `Asked`), the models, `wait_for(future)` (a future's end from a plain call, on any thread), `unavailable(msg)` (the
`ProviderError` a provider answers when its source cannot be used now; `ProviderError::unsupported`, `::not_found` and the rest are guatiao's), `connect_to(text) -> Result<(String, u16), ProviderError>` (a provider's `connect_to` setting, `HOST:PORT` with an IPv6 address in brackets and a port above 0, else `BAD_VALUE`: where to dial in place of its `host` and `port`, which stay what the machine is called and proven by), and `Interval(pub Duration)`, the type of a provider setting that is a length of time: a number of
seconds (`5`) or text with a unit (`500ms`, `30s`, `5m`, `1h`), `Interval::parse`, `.text()`, `.get()`, `from_secs`, `from_millis`. Modules: `terminal`, `desktop`, `clipboard`, `sound`, `video`, `power`, `media`, `exec`, `files`, `discovery`, `ask`, `interval`, `model`, `pixels`, `vocab`, `contract`,
`sign_in` and `testing` (features).

## Kinds

Every method takes `&self` and answers `Result<_, ProviderError>`. A defaulted method is optional and answers `unsupported`.
A kind grows only by appending defaulted methods; each kind's `FLOOR_HASH` is pinned by `tests/kinds.rs`.

```rust
#[guatiao::kind(name = "bohio_terminal")]          pub trait TerminalSource: Send + Sync { fn describe(&self) -> Result<SourceInfo, _>; fn open(&self, TerminalOpen) -> Result<Object<dyn Terminal>, _>;
    #[guatiao(since = 1)] fn open_asking(&self, TerminalOpen, Object<dyn Asker>) -> Result<Object<dyn Terminal>, _> { self.open(request) } }
#[guatiao::kind(object, name = "bohio_terminal_session")]
pub trait Terminal: Send + Sync {
    fn read(&self, dst: &mut [u8], wait_ms: u64) -> Result<i64, _>;   // bytes; 0 = none in time; -1 = ended for good
    fn write(&self, data: &[u8]) -> Result<u64, _>;
    fn kill(&self) -> Result<TerminalExit, _>;                        // ends the program and its tree; a console only lets go
    fn exit(&self) -> Result<Option<TerminalExit>, _>;                // None while it runs
    fn pid(&self) -> Result<Option<u64>, _> { Ok(None) }
    fn resize(&self, cols: u16, rows: u16) -> Result<(), _> { unsupported }
    fn signal(&self, name: &str) -> Result<Delivery, _> { unsupported }
    #[guatiao(since = 1)] fn notices(&self) -> Result<Vec<Notice>, _> { Ok(vec![]) }   // for a person, since last asked
    #[guatiao(since = 2)] fn send_break(&self, millis: u64) -> Result<(), _> { unsupported }     // offer `break`; returns when it is over
    #[guatiao(since = 2)] fn line(&self) -> Result<LineModel, _> { unsupported }                 // offer `line`
    #[guatiao(since = 2)] fn set_line(&self, line: LineModel) -> Result<LineModel, _> { unsupported }   // what is absent stays; the line as it is then
    #[guatiao(since = 2)] fn ending(&self) -> Result<Option<Ending>, _> { Ok(None) }   // why it is over (`vocab::ending`), when the source knows more than an exit; asked after `read` gave -1 and after an exit
}
pub struct LineModel { baud_rate, data_bits, stop_bits: Option<u64>, parity /* none odd even */, flow_control /* none software hardware */: Option<String>, dtr, rts: Option<bool> }   // Default
#[guatiao::kind(name = "bohio_desktop")]           pub trait DesktopSource: Send + Sync { fn describe(..); fn open(&self) -> Result<Object<dyn DesktopSession>, _>;
    #[guatiao(since = 1)] fn open_with(&self, DesktopOpen, Object<dyn Asker>) -> Result<Object<dyn DesktopSession>, _> { self.open() } }
#[guatiao::kind(object, name = "bohio_desktop_session")]
pub trait DesktopSession: Send + Sync {
    fn state(&self) -> Result<StateModel, _>;
    fn frame_size(&self, display: &str, region: Option<RectModel>) -> Result<FrameHeader, _>;
    fn capture(&self, display: &str, region: Option<RectModel>, dst: &mut [u8]) -> Result<FrameHeader, _>;   // RGB into the caller's buffer, once
    fn input(&self, events: Vec<InputModel>) -> Result<u64, _> { unsupported }
    fn cursor(&self) -> Result<Option<InputModel>, _> { Ok(None) }
    fn clipboard_text(&self) -> Result<String, _> { unsupported }
    fn set_clipboard_text(&self, text: &str) -> Result<(), _> { unsupported }
    // since = 1, all of them:
    fn news(&self, wait_ms: u64) -> Result<DesktopNews, _> { unsupported }      // what happened since the last call; the first names every display whole
    fn read_pixels(&self, display: &str, region: Option<RectModel>, format: &str, stride: u64, dst: &mut [u8]) -> Result<FrameHeader, _> { made of `capture` }
    fn pointer_picture(&self, dst: &mut [u8]) -> Result<Option<PointerModel>, _> { Ok(None) }   // rgba8; too small a `dst` is left as it is, the size answered
    fn resize(&self, display: &str, width: u64, height: u64) -> Result<String, _> { unsupported }   // `done`, or `later`: `news` tells
    fn refresh(&self) -> Result<(), _> { unsupported }                          // `news` names every display whole again
    // since = 2, all of them:
    fn clipboard_formats(&self) -> Result<ClipboardFormats, _> { unsupported }
    fn clipboard(&self, formats: Vec<String>, limit: u64) -> Result<ClipboardContents, _> { unsupported }   // at most `limit` bytes together
    fn set_clipboard(&self, items: Vec<ClipboardItem>) -> Result<Vec<String>, _> { unsupported }   // replaces it all; the formats taken
    fn sound(&self, wanted: SoundWanted) -> Result<Object<dyn SoundSession>, _> { unsupported }
    fn video(&self, wanted: VideoWanted) -> Result<Object<dyn VideoSession>, _> { unsupported }   // since = 3
}
#[guatiao::kind(object, name = "bohio_sound_session")]
pub trait SoundSession: Send + Sync { fn format(&self) -> Result<SoundFormat, _>; fn read(&self, wait_ms: u64) -> Result<SoundHeard, _>; }
#[guatiao::kind(object, name = "bohio_video_session")]
pub trait VideoSession: Send + Sync { fn format(&self) -> Result<VideoFormat, _>; fn read(&self, wait_ms: u64) -> Result<VideoSeen, _>; fn want_key(&self) -> Result<(), _> { Ok(()) } }
#[guatiao::kind(name = "bohio_power")]             pub trait PowerSource: Send + Sync { fn describe(..); fn state(&self) -> Result<PowerState, _>; fn act(&self, action: &str) -> Result<PowerState, _>; }
#[guatiao::kind(name = "bohio_media")]
pub trait MediaSource: Send + Sync {
    fn describe(..); fn status(&self) -> Result<Vec<MediaSlot>, _>; fn eject(&self, slot: &str) -> Result<MediaSlot, _>;
    fn insert_url(&self, slot: &str, url: &str) -> Result<MediaSlot, _> { unsupported }
    fn insert_reader(&self, slot: &str, name: &str, reader: Object<dyn BlockReader>) -> Result<MediaSlot, _> { unsupported }
}
#[guatiao::kind(object, name = "bohio_block_reader")] pub trait BlockReader: Send + Sync { fn size(&self) -> Result<u64, _>; fn read_at(&self, offset: u64, dst: &mut [u8]) -> Result<u64, _>; }
```

```rust
#[guatiao::kind(name = "bohio_exec")]
pub trait ExecSource: Send + Sync { fn describe(..); fn start(&self, request: ExecStart) -> Result<Object<dyn Process>, _>; }
#[guatiao::kind(object, name = "bohio_exec_process")]
pub trait Process: Send + Sync {
    fn read(&self, stream: u8, dst: &mut [u8], wait_ms: u64) -> Result<i64, _>;   // exec::STDOUT (1) or exec::STDERR (2); bytes; 0 = none in time; -1 = that stream ended
    fn write(&self, data: &[u8]) -> Result<u64, _>;                               // standard input
    fn close_input(&self) -> Result<(), _>;
    fn wait(&self, wait_ms: u64) -> Result<Option<TerminalExit>, _>;              // None while it runs
    fn kill(&self) -> Result<TerminalExit, _>;                                    // ends the program and its tree; answers the same when repeated
    fn pid(&self) -> Result<Option<u64>, _> { Ok(None) }
    fn signal(&self, name: &str) -> Result<Delivery, _> { unsupported }
}
```

`ExecSource::start` errors carry a `files::word` at the start of the message (`not_found: ...`, `denied: ...`, `io: ...`) so the host maps
a missing program and a refused one apart. The kinds of files (`bohio_files`, `bohio_directory`, `bohio_dir_reader`, `bohio_file`) are in `bohio_api::files`.

A provider's status maps to the wire error a peer sees: `UNSUPPORTED` is `unsupported`, `NOT_FOUND` `not_found`, `BAD_VALUE`
`bad_request`, `BUSY` `busy`, `GONE` `unavailable`, `INTERNAL` `io`.

## Files kind (`bohio_api::files`)

```rust
#[guatiao::kind(name = "bohio_files")]   pub trait FilesSource: Send + Sync { fn describe(..); fn open_dir(&self, path: &str) -> Result<Object<dyn Directory>, _>;
    fn rename_across(&self, from_root: &str, from: &str, to_root: &str, to: &str, overwrite: bool) -> Result<(), _> { unsupported } }
#[guatiao::kind(object, name = "bohio_directory")]
pub trait Directory: Send + Sync {   // a `relative` name is below the handle (`.` is it); a `confined` source refuses one that leaves it
    fn open_dir(&self, relative: &str) -> Result<Object<dyn Directory>, _>;
    fn stat(&self, relative: &str, follow: bool) -> Result<FileStat, _>;
    fn read_dir(&self, relative: &str) -> Result<Object<dyn DirReader>, _>;
    fn open_file(&self, relative: &str, options: OpenModel) -> Result<Object<dyn File>, _>;
    fn create_dir(&self, relative: &str, mode: Option<u32>, parents: bool) -> Result<(), _>;
    fn remove_dir(&self, relative: &str) -> Result<(), _>;  fn remove_dir_all(..);  fn remove_file(..);        // a file or a link
    fn rename(&self, from: &str, to: &str, overwrite: bool) -> Result<(), _>;                                 // both below this handle
    fn hard_link(&self, from: &str, to: &str) -> Result<(), _> { unsupported }
    fn symlink(&self, target: &str, link: &str, to_directory: bool) -> Result<(), _>;  fn read_link(&self, relative: &str) -> Result<String, _>;
    fn set_times(&self, relative: &str, accessed: Option<TimeModel>, modified: Option<TimeModel>) -> Result<(), _>;
    fn set_mode(&self, relative: &str, mode: u32) -> Result<(), _>;  fn set_readonly(&self, relative: &str, readonly: bool) -> Result<(), _>;
    fn statvfs(&self, relative: &str) -> Result<VfsStat, _> { unsupported }
}
#[guatiao::kind(object, name = "bohio_dir_reader")]  pub trait DirReader: Send + Sync { fn next(&self, max: u64) -> Result<Vec<DirEntryModel>, _>; }  // empty = the end
#[guatiao::kind(object, name = "bohio_file")]
pub trait File: Send + Sync { fn read_at(&self, offset: u64, dst: &mut [u8]) -> Result<u64, _>; fn write_at(&self, offset: u64, data: &[u8]) -> Result<u64, _>;
    fn set_len(&self, len: u64) -> Result<(), _>; fn sync(&self) -> Result<(), _>; fn stat(&self) -> Result<FileStat, _>;
    fn set_modified(&self, time: TimeModel) -> Result<(), _>; fn set_mode(&self, mode: u32) -> Result<(), _>; }
```

A failure starts its message with a word (`files::word`: `not_found`, `denied`, `outside_root`, `exists`, `not_a_directory`, `is_a_directory`,
`not_empty`, `invalid`, `unsupported`, `io`, `crosses_devices`): `files::failure(word, text)` makes one, `files::failure_kind` reads it,
`files::io_error` and `files::failure_of` turn it into and from a `std::io::Error` so a host and a source agree on what each word means.
`OpenModel { read, write, create, create_new, truncate, append, mode }` (`append`: every write goes to the end, whatever its offset);
`FileStat { kind, size, modified, accessed, created, mode, readonly, attributes, device, inode, links, owner /* Option<u64>: the user id on Unix, from the SFTP attributes for ssh */ }` (`kind` is `file`, `dir`,
`symlink` or `other`, `vocab::file_kind`); `DirEntryModel { name, stat, unnamed }` (`stat` is absent when the listing does not carry it;
`unnamed` says the name is not text and the host skips it); `TimeModel { secs, nanos }`; `VfsStat`. Offers and lacks (`vocab::files`):
`read`, `write`, `confined`, `symlink`, `hard_link`, `set_times`, `set_mode`, `set_readonly`, `statvfs`, `atomic_replace`, `sync`,
`list_stats`, `posix_paths`. `contract::files(&dyn FilesSource, root, &ContractSettings)` works inside an empty directory the caller made.

## Discovery (`bohio_api::discovery`)

```rust
#[guatiao::kind(name = "bohio_discovery")]        pub trait DiscoverySource: Send + Sync { fn describe(..); fn search(&self, SearchWanted, Object<dyn Asker>) -> Result<Object<dyn Search>, _>; }
#[guatiao::kind(object, name = "bohio_search")]   pub trait Search: Send + Sync { fn next(&self, wait_ms: u64) -> Result<SearchNews, _>; }   // letting go of it ends the search
#[non_exhaustive] pub struct SearchWanted { pub watch: bool, pub for_ms: Option<u64> }          // Default; watching(), .lasting(for_ms)
#[non_exhaustive] pub struct Found { id, name: String, group, detail, state, advice: Option<String>, tags: Vec<String>, ways: Vec<Reachable> }   // new(id, name), .way(address, shows)
pub struct Reachable { address: String, shows, name: Option<String> }                           // vocab::discovery::{TERMINAL, DESKTOP}
#[non_exhaustive] pub struct SearchNews { found: Vec<Found>, gone: Vec<String>, notices: Vec<Notice>, complete: bool, ended: Option<Ending> }
pub fn finds() -> (Finder, Object<dyn Search>);   // a search to answer with, and the end the source's own thread tells what it finds
impl Finder { found(Found); gone(id); notice(Notice); complete(); finish(); end(Ending); wanted_after(Duration) -> bool /* false once the search was let go of */ }
```

- `search` answers before anything is found; one that cannot look at all is `GONE`, never an empty search. A failure beside what was
  found is a notice.
- Something found again takes the place of what has its id. What cannot be opened now has no `ways` and says in `advice` what would help.
- `ended.why` is `exited` when everything was looked at. `contract::discovery(&dyn DiscoverySource, &ContractSettings)` is the suite.

## Questions while opening (`bohio_api::ask`)

```rust
#[guatiao::kind(object, name = "bohio_asker")]   // the host gives it; the provider asks
pub trait Asker: Send + Sync { fn who(&self) -> Result<String, _>; fn answered_by(&self) -> Result<String, _>; fn ask(&self, Question) -> Result<Object<dyn Asked>, _>; }
#[guatiao::kind(object, name = "bohio_asked")]   // letting go of it withdraws the question
pub trait Asked: Send + Sync { fn outcome(&self, wait_ms: u64) -> Result<Option<String>, _>; #[sensitive] fn values(&self) -> Result<Map, _>; }
#[non_exhaustive] pub struct Question { pub kind: String, pub title: String, pub detail: Option<String>, pub said: Option<String>, pub schema: Option<Value>, pub identity: Option<Identity>, pub machine: Option<String>, pub account: Option<String>, pub key: Option<String>, pub again: bool, pub time_ms: Option<u64> }
#[non_exhaustive] pub struct Identity { pub machine: String, pub algorithm: String, pub fingerprint: String /* sha256:HEX */, pub shown: Option<String> }
impl Question { pub const TRUSTED: &str = "fingerprint"; fn new(kind, title); fn identity(title, Identity); fn filling(self, &[(name, title, secret)]) -> Result<Self, _>; fn detail(self, &str); fn said(self, Option<String>); fn at(self, machine, account); fn key(self, path); fn again(self, bool); fn trusts(&self, &Map) -> bool; fn plain(self) -> Self; }
impl Identity { fn new(machine, algorithm, fingerprint); }
pub fn text<'a>(values: &'a Map, name: &str) -> Option<&'a str>;
pub struct Nobody;                                // an Asker whose every question ends at once with `nobody`
```

- `ask` answers before anybody has; the provider waits with `outcome`, `None` while the question stands. The words are in
  `vocab::ask`: kinds `identity`, `password`, `passphrase`, `prompts`; outcomes `answered`, `declined`, `cancelled`,
  `timed_out`, `nobody`; who answers `person`, `program`, `nobody`. A provider takes an outcome it does not know as `declined`.
- `title` and `detail` are the provider's words, `said` the far machine's (and in `prompts` the titles of the fields): a host shows
  those as the machine's own. The host cleans a question with `plain()` before anybody sees it (length, control characters, marks
  that turn the reading direction); a provider hands on what it got.
- What answers from a store goes by `machine` and `account` (or `key`), never by the title, and with `again` set does not give the
  same entry a second time.
- A machine known by another key is refused, never asked about; only an unknown one is a question. No secret is asked for before it
  is settled which machine gets it.
- An identity is accepted by answering with its own fingerprint under `Question::TRUSTED`, never by a yes. The host keeps what was
  accepted for good, if it does; the provider keeps to it while what it opened lasts, and writes nothing down.
- `who()` names whose answers these are, not the machine or link that carries them; a host that cannot tell gives each opening a name
  of its own. What one's answers gave (a login, a trusted key) serves only the same name, and an empty name is equal to none.
- A provider answers `REFUSED` when it needed an answer and got none, and offers `asks` when `open_asking` may ask.

## One password for several clients (`bohio_api::sign_in`, feature `shared-password`)

```rust
#[derive(Clone, Default)] pub struct SharedPassword;   // clones are the same account
impl SharedPassword { fn new(Option<Secret<String>>) -> Self; fn set(&self, Secret<String>) /* the first stays */;
    fn get(&self) -> Option<&Secret<String>>; fn refusal(&self) -> Option<&str>; fn downgrade(&self) -> WeakPassword;
    async fn attempt(&self) -> Result<Attempt<'_>, ProviderError>; }
pub struct WeakPassword;   impl WeakPassword { fn upgrade(&self) -> Option<SharedPassword>; }
impl Attempt<'_> { fn password(&self) -> &Secret<String>; fn accept(self); fn refuse(self, why); fn doubt(self, why); }
```

- A client takes an `Attempt` for each sign-in: one is in flight at a time, and `REFUSED` answers one asked for after a refusal, or
  before any password was set. Letting it go says nothing of the password (the server was not reached, or refused something else).
- `refuse` is for a server that said the password or the account is turned down: no client sends it again. `doubt` is for a refusal
  with no reason: the next client may still try, a second one counts as `refuse`, and none does once the password was accepted.
- `smb`, `winrm` and `rdp` take one through their `with_password`.

## What a desktop tells

- A source that offers `news` is asked for it before its picture, and only what it named is captured; of one that does not the
  whole picture is taken and compared. An area is told once, joined with others while nobody asks, and its pixels are there by then.
- One thread may wait in `news` while other calls go on; every other call comes one at a time. Once `DesktopNews::ended` is set
  each call says so at once.
- `StateModel::lacks` is what this one session cannot do although its source offers it (`input` where the far side lets it watch).
- `pixels::{bytes_per_pixel, layout, write_rgb}`: the sizes of the formats of `vocab::pixels` (`rgb8`, `rgba8`, `bgra8`, in the order
  of their bytes), the check of a buffer and its row distance, and writing a captured RGB picture in one of them.
- `vocab::desktop` has the offers `news`, `pointer_picture`, `resize`, `refresh`, `asks`, `clipboard_formats`, `sound`, `video`; `vocab::ending` why a session is over;
  `vocab::severity` how much a `Notice` matters.

## Clipboard formats and sound (`bohio_api::clipboard`, `bohio_api::sound`)

- `#[non_exhaustive] ClipboardFormats { revision, private, formats: Vec<ClipboardFormat { format, size }> }` (`new(revision, formats)`,
  `.private()`); `#[non_exhaustive] ClipboardContents { revision, private, items: Vec<ClipboardItem { format, data: Bytes }>, left_out }`
  (`ClipboardContents::within(revision, items, formats, limit)` picks what fits). Formats are MIME types, `vocab::clipboard` (`TEXT`,
  `HTML`, `RTF`, `PNG`). `private` is what a password manager asks for: a host does not hand such content out by itself. HTML and RTF
  are another machine's: treat them as untrusted.
- `#[non_exhaustive] SoundWanted { codecs }` (`SoundWanted::of(&[..])`); `SoundFormat { codec, rate, channels, scope }`; `SoundPacket { at_us, frames, data }`
  (empty `data` is silence); `#[non_exhaustive] SoundHeard { packets, dropped, format, ended }`. No packets means that nothing came within the
  wait. `vocab::sound`: `PCM_S16LE`, which every source has, `OPUS`; scopes `COMPUTER` and `SESSION`.

## Video (`bohio_api::video`)

- For a source that has its picture coded already (a phone, a machine with its own encoder): the packets go to the viewer as they are.
  `#[non_exhaustive] VideoWanted { display, codecs }` (`VideoWanted::of(display, &[..])`, the best codec first; `UNSUPPORTED` when it has
  none of them); `#[non_exhaustive] VideoFormat { codec, width, height, framing, length_size, setup, rotation, matrix, range, primaries, transfer }`
  (`VideoFormat::new(codec, width, height)`; what is absent the source does not know); `VideoPacket { at_us, key, data }`;
  `#[non_exhaustive] VideoSeen { packets, dropped, format, ended }`.
- The first packet, the first after `dropped` and the first after another `format` is a `key`. A source keeps a bounded number of packets
  for a slow reader and leaves out everything up to the next key past it, never one packet alone. A still picture sends nothing.
- `vocab::video`: `H264`, `HEVC`, `AV1`, `VP8`, `VP9`; the framings `ANNEX_B` and `LENGTH`.

## Models (`bohio_api::model`)

All derive guatiao's `ToValue`, `FromValue` and `Schema`; an `Option` field is optional on the wire and a model grows by such fields.
`SourceInfo { provider, offers, lacks, available, reason }` (`SourceInfo::new(provider, offers, lacks)`, `.unavailable(reason)`,
`.lacks(word)`); `TerminalOpen { program: Option<ProgramSpec>, cwd, clear_env, env: Vec<EnvVar>, path, on_host_death, cols, rows }` (Default 80x24);
`ProgramSpec { kind, argv, listed }`; `TerminalExit { code, signal }` (`signal` is the numbering of the machine the program ran on, or `model::UNNAMED_SIGNAL`, `-1`, when a signal ended it and the source cannot say which); `Delivery { delivered, ended, message }`;
`StateModel { user, active, locked, displays: Vec<DisplayModel>, name, locks: Option<KeyLocks { caps, num, scroll }>, lacks }`; `DisplayModel`; `RectModel`;
`#[non_exhaustive] DesktopOpen { display, width, height, shared, view_only }`; `#[non_exhaustive] DesktopNews { changed: Vec<ChangedArea { display, area }>, state, pointer, clipboard, bell, notices: Vec<Notice { severity, code, text }>, ended: Option<Ending { why, text }> }` (`is_empty()`);
`PointerModel { width, height, hot_x, hot_y }` (`len()` is `width * height * 4`; width 0 is a hidden pointer); `FrameHeader { width, height }` (`len()` is
`width * height * 3`); `InputModel` (a flat event: `kind` is `move`, `button`, `scroll`, `key` or `text`; a key may carry its X11 `keysym` and PC `scan_code` beside its name); `PowerState { state, done }`;
`MediaSlot { slot, inserted, image, size }`; `ExecStart { argv, shell, script, cwd, clear_env, env, stdin, path, listed, on_host_death, reset_signals /* Option<bool>, absent true: SIGINT, SIGQUIT and SIGHUP start at their default action */, cgroup /* Option<bool>, absent false: the program starts in a cgroup of its own that ends with its tree (Linux) */ }` (`argv` or
`shell` and `script`; `listed`: `argv[0]` is the one found at that name on `path`). Vocabularies are text, as `bohio_api::vocab` names them: a word a host does not know is carried, never refused. `vocab::signal` has the signal words `signal` takes (`interrupt`, `terminate`, `hangup`, `quit`, `user1`, `user2`, `kill`; `ALL`). `bohio-api.kinds.json` types each slot's `value` as `value`, and its `models` object holds the schema of every model a `value` carries (`SourceInfo`, `TerminalOpen`, `ExecStart`, `FileStat`, ...), so a provider in another language reads the fields from it; a test pins it.

## Contract suite (`bohio_api::contract`)

`terminal(&dyn TerminalSource, TerminalOpen, &ContractSettings)`, `desktop`, `power`, `media`, `exec(&dyn ExecSource, &ExecStart, &ContractSettings)` (the
request is a program that prints and ends by itself; a missing program is `NOT_FOUND` at start or a failing exit): panic with a message naming what the source got wrong.
They check `describe` against behaviour: what a source offers it does (a terminal takes `terminal_input` whole, delivers `interrupt` when it offers
`signals` and produces `terminal_output` when one is expected; a desktop takes a pointer move, round-trips clipboard text and names every display in its first `news`; a files source that
offers `symlink` takes one; a media source answers `eject` of an unknown slot `not_found`), what it `lacks` it answers `unsupported` (`resize`,
`signals`, `write`, `input`, `clipboard`, `symlink`, `insert_url`, `eject`, a power action; a console lacking `programs` refuses a program), a missing
display, name or slot is the `not_found` status, `read` returns within its wait plus `slack`, and nothing panics on an argument that is wrong but possible.
`ContractSettings` is `Copy` and every field has a default: `slack` (2 s), `read_wait` (100 ms), `exec_slacks` (5: an exec program's deadline in
slacks), `listing_reads` (100000) and `listing_page` (16) for `files`, `terminal_input` (`echo bohio\n`), `terminal_output` (`None`: only that a read
answers), `terminal_output_wait` (10 s), `search_wait` (30 s) and `power_actions` (empty: the suite takes no power action; a source over a test system lists them, the
in-memory fakes take every one). A desktop run takes real input and sets the clipboard (putting it back), so point it at a desktop a test owns.

## Testing (`bohio_api::testing`, feature `testing`)

`library` (register with `Registry::register_local("bohio-api-testing", testing::library)`) holds providers `fake_terminal`, `fake_desktop`,
`fake_power` and `fake_media`, each configured with the name of an in-memory link a test reaches with `terminal_link(name)`, `desktop_link`,
`power_link` and `media_link` to play the far end. `DesktopLink` paints (`paint`, `paint_area`), changes (`resize`, `set_name`, `set_pointer`, `copy`, `copy_items`, `ring`, `say`, `end`), plays sound (`play`, `listeners`), sends video (`film`, `film_as`, `viewers`), can be one that tells nothing (`set_tells(false)`) and counts the pixels read (`pixels_read`). `FakeAsker::answering(who, |question| FakeAnswer)` is an `Asker` that answers as a test
says (`Fills`, `Trusts`, `Ends(outcome)`, `Stands`) and the `Questions` it was asked.
