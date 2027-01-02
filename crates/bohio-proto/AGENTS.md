# `bohio-proto` — API header

Header-file-style reference for the `bohio-proto` crate: every public item with its signature, contract and gotchas, so the
crate can be used without reading its source. It ships inside the package and is self-contained. Development documentation lives
with the source at <https://github.com/Boriken-Dev/bohio>.

No Cargo features. MSRV Rust 1.89. Depends on `serde`, `ciborium` and `thiserror`. Version `0.0.0-alpha.0`, not published.

Imports: the root holds `decode`, `decode_with_depth`, `encode`, `DEFAULT_DEPTH`, `Document`, `Error`, `ErrorBody`, `ErrorCode` and
`PROTOCOL_VERSION`. Public modules: `codec`, `compress`, `control`, `error`, `exec`, `forward`, `fs`, `gateway`, `git`, `gui`, `hash`, `info`, `line`, `local`, `media`, `notice`, `power`, `protocol`, `search`, `session`, `shell`, `signal`, `vscode`, `walk`. No `unsafe` code
(`#![forbid(unsafe_code)]`); no I/O; no process-wide state.

## Protocols (`bohio_proto::protocol`)

```rust
pub const CONTROL: &str = "bohio/1";   pub const EXEC: &str = "bohio-exec/1";   pub const SHELL: &str = "bohio-shell/1";
pub const READ: &str = "bohio-read/1"; pub const WRITE: &str = "bohio-write/1"; pub const HASH: &str = "bohio-hash/1"; pub const WALK: &str = "bohio-walk/1"; pub const SEARCH: &str = "bohio-search/1";
pub const ATTACH: &str = "bohio-attach/1";   // a detached session's output from an offset, then live
pub const GUI: &str = "bohio-gui/1"; pub const POWER: &str = "bohio-power/1"; pub const MEDIA: &str = "bohio-media/1"; pub const VSCODE: &str = "bohio-vscode/1"; pub const GIT: &str = "bohio-git/1"; pub const MACHINES: &str = "bohio-machines/1"; pub const MACHINE: &str = "bohio-machine/1"; pub const MACHINE_CHANGE: &str = "bohio-machine-change/1";
pub const CONNECT: &str = "bohio-connect/1"; pub const TCP: &str = "tcp/1"; pub const LISTEN: &str = "bohio-listen/1"; pub const ACCEPT: &str = "bohio-accept/1";   // `tcp/1` is cabuya's: metadata is the text HOST:PORT, raw bytes at once, no answer
```

One stream per operation; the stream's open metadata is the request (CBOR). `PROTOCOL_VERSION` is `1`.

## Codec (`bohio_proto::codec`)

```rust
pub const DEFAULT_DEPTH: usize = 32;
pub fn encode<T: Serialize>(value: &T) -> Result<Vec<u8>, Error>;
pub fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, Error>;                          // depth DEFAULT_DEPTH
pub fn decode_with_depth<T: DeserializeOwned>(bytes: &[u8], depth: usize) -> Result<T, Error>;
```

CBOR, structs as maps with string keys, enums with data tagged by a `"type"` key in snake case. `decode` ignores keys the type
does not name, refuses trailing bytes and nesting past `depth` (`Error::Decode`). Missing optional keys take their defaults. An enum value a newer host sends that this version lacks decodes as the enum's `Other` (`Signal`, `Want`, `ImageFormat`, `RectEncoding`, `WatchEncoding`, `Reply`; `Codec`, `Algorithm`, `ShellKind`, `FileKind` and `ErrorCode` have theirs), so one new value does not fail the message it is in; a host that is sent `Other` refuses it.

## Errors (`bohio_proto::error`)

```rust
#[non_exhaustive] pub enum Error { Encode, Decode, Tag(u8), Short }        // Copy, std::error::Error; never quotes input
#[non_exhaustive] pub enum ErrorCode { BadRequest, Denied, NotFound, Exists, Unsupported, Busy, OutsideRoot, Io, Refused, Unreachable, Timeout, Unavailable, InUse, Changed, Internal, Other }   // `Unavailable`: a desktop that exists and cannot be used now (locked for input, not at the screen); `Refused`, `Unreachable` and `Timeout` are a forward's connect failing
pub struct ErrorBody { pub code: ErrorCode, pub message: String }          // Error; ErrorBody::new(code, message)
```

`ErrorCode` is `snake_case` on the wire (`bad_request`, `outside_root`, ...). A code this version does not know decodes as `Other`.

## Control (`bohio_proto::control`)

```rust
pub struct Request { pub id: u64, pub call: Call, source: Option<String> /* the files source every filesystem call of this request names */ }
#[non_exhaustive] pub enum Call {
    Hello { version: u32 /* PROTOCOL_VERSION when missing */, client: String }, Info,
    Stat { path, follow }, List { path, after: Option<String>, limit: Option<u64> }, Mkdir { path, parents, mode: Option<u32> },
    Remove { path, recursive }, Rename { from, to, overwrite }, Copy { from, to, overwrite, recursive, preserve }, Move { from, to, overwrite }, Truncate { path, length },
    Symlink { target, link }, Readlink { path },
    SetTimes { path, accessed: Option<Timestamp>, modified: Option<Timestamp> }, SetMode { path, mode: u32 },
    SetAttributes { path, readonly: Option<bool> },   // `bool`s default false
    Sessions, EndSession { id: String, signal: Option<Signal> },   // the caller's detached sessions; end one (kill when no signal)
    Stats, Which { names: Vec<String> } }   // both need `info`
pub struct Response { pub id: u64, pub reply: Option<Reply>, pub error: Option<ErrorBody> }   // exactly one is present
impl Response { pub const fn ok(id, reply) -> Self; pub const fn failed(id, error) -> Self; pub fn into_result(self) -> Result<Reply, ErrorBody>; }
#[non_exhaustive] pub enum Reply { Hello { version: u32, transfer: TransferInfo }, Info(Box<Info>), Stat(Box<Metadata>), List(Listing), Done,
                                    Link { target: String }, Stats(Box<Stats>), Which { found: BTreeMap<String, Option<String>> }, Sessions { sessions: Vec<session::Listed> },
                                    Other /* a reply type this version lacks */ }
```

The control stream's messages are bare CBOR, one request or response per stream message (no tag byte). `Done` answers every call
that returns nothing. The `bohio/1` open carries no metadata.

## Filesystem (`bohio_proto::fs`)

```rust
pub struct Timestamp { pub secs: i64, pub nanos: u32 }                                   // Copy, Default; secs since 1970, negative before
#[non_exhaustive] pub enum FileKind { File, Directory, Symlink, Other }                  // snake_case; unknown kinds decode as Other
pub struct Metadata { kind, size: u64, modified/accessed/created: Option<Timestamp>, mode: Option<u32> /* unix bits, 0o7777 */,
                      readonly: bool, attributes: Option<u32> /* windows */ }
pub struct Entry { pub name: String, pub metadata: Metadata }                            // not following a link
pub struct Listing { pub entries: Vec<Entry>, pub next: Option<String>, pub skipped: u64 }   // ascending by name; `next` = pass as `after`
pub struct ReadRequest { source: Option<String> /* the files source; absent: the host's default; the same on the write, hash, walk and search requests */, path, offset: u64 /* 0 */, length: Option<u64>, hashes: Vec<Algorithm>, compression: Option<Compression>, prepare: bool, resume: Option<Resume>, delta: Option<ReadDelta> }   // open metadata of bohio-read/1; ReadRequest::whole(path)
pub struct ReadHeader { size: u64, length: u64 /* decompressed */, compression: Option<Compression> /* what the host used, never auto */, compressed_length: Option<u64>, token: Option<String>, delta: bool /* copy frames and data add up to length */ }   // ReadHeader::raw(size, length)
pub const ROLLING_RSYNC: &str = "rsync";
pub struct DeltaCopy { pub block: u64, pub count: u64 }                              // consecutive blocks of the old file; the last block may be shorter
pub struct ReadDelta { block_size: u64, rolling: String /* "rsync" */, strong: Algorithm, strong_len: u64, base_size: u64 }   // `delta` of a ReadRequest: the client sends its signature after the open
pub struct SignatureBatch { first: u64, rolling: Vec<u32>, strong: Vec<u8> /* strong_len bytes per block, joined */ }
pub struct DeltaBase { size: u64, modified: Option<Timestamp>, hashes: Digests }   // what a delta write was made against
#[non_exhaustive] pub struct ReadDone { pub hashes: Digests }                        // the digests the request named, of the bytes sent
#[non_exhaustive] pub enum ReadOutput { Header(ReadHeader), Data(Vec<u8>), Compressed(Vec<u8>) /* 0x06 */, Progress(Progress) /* 0x08 */, Copy(DeltaCopy) /* 0x09 */, Done(ReadDone), Error(ErrorBody) }
#[non_exhaustive] pub enum ReadInput { Signature(SignatureBatch) /* 0x12 */, SignatureEnd /* 0x13 */ }   // client to host, a delta read only
#[non_exhaustive] pub enum WriteMode { Replace /* default */, Create, Append, At { offset: u64 }, Delta { block_size: u64, base: DeltaBase } }   // tagged by "type"; not Copy (Delta holds digests); a delta needs fs.read as well
pub struct WriteRequest { path, mode: WriteMode, parents: bool, file_mode: Option<u32>, expect: Digests, hashes: Option<Vec<Algorithm>>, compression: Option<Compression>, base: Option<DeltaBase> /* a replace only if the target still is this: `changed` otherwise, needs fs.read */ }   // WriteRequest::replace(path); hashes None: the host's write_hashes; compression: what the client sends, never Auto
pub struct WriteDone { pub written: u64, pub hashes: Digests }
#[non_exhaustive] pub enum WriteOutput { Ready, Done(WriteDone), Error(ErrorBody) }
#[non_exhaustive] pub enum WriteInput { Data(Vec<u8>), Compressed(Vec<u8>) /* 0x14 */, Copy(DeltaCopy) /* 0x15 */, End }
// each Request: to_metadata() / from_metadata(&[u8]); each frame enum: encode() / decode(&[u8]) (Error::Tag for an unknown tag)
```

Paths are the host's native text (`info.filesystem.separator`); a Windows host also accepts `/`. A relative path starts at the
host's first granted root. `bohio-read/1` frames: host to client `0x01` header (CBOR), `0x02` data (raw), `0x04` done (CBOR `ReadDone`), `0x05` error
(CBOR); `done` follows exactly `header.length` data bytes. `bohio-write/1`: host to client `0x01` ready, `0x04` done (CBOR
`WriteDone`), `0x05` error; client to host `0x10` data (raw), `0x11` end. A write is in place only after the host's `done`.

## Walk, bundles, streaming writes (`bohio_proto::walk`, `bohio_proto::fs`)

```rust
// walk: `bohio-walk/1` (needs fs.read). Open metadata WalkRequest; client frames 0x10 Root, 0x11 End; host 0x01 Header, 0x02 Entries, 0x03 ItemError, 0x04 Done, 0x05 Error, 0x06 Compressed (decodes to one Entries body)
pub struct WalkRequest { depth: Option<u64> /* 0: the roots alone; None: whole tree */, follow: bool, include: Vec<String>, exclude: Vec<String> /* globs on the path below the root or the name */, hashes: Vec<Algorithm>, compression: Option<Compression> }   // Default; to_metadata/from_metadata
pub struct WalkHeader { compression: Option<Compression> }   pub struct WalkRoot { path: String }
pub struct WalkEntry { path: String /* below the root, `/`; empty for the root itself */, metadata: Metadata, target: Option<String>, hashes: Option<Digests> }
pub struct WalkEntries { root: u64, entries: Vec<WalkEntry> }   pub struct WalkItemError { root: u64, path: Option<String>, code: ErrorCode, message: String }   // body()
pub struct WalkDone { entries: u64, skipped: u64 }
#[non_exhaustive] pub enum WalkOutput { Header, Entries, Compressed(Vec<u8>), ItemError, Done, Error }   #[non_exhaustive] pub enum WalkInput { Root(WalkRoot), End }   // encode()/decode(&[u8])
// fs: bundles (`items: true` on a ReadRequest or WriteRequest), flush and resume
pub struct ReadItem { path, offset: u64, length: Option<u64> }   // ReadItem::whole(path); ReadInput::{Item, ItemsEnd (0x10, 0x11), Signature, SignatureEnd}
pub struct BundleEnd { items: u64 }   // ReadOutput::End (0x07) and WriteOutput::End (0x07); ReadOutput::ItemError(hash::ItemError) (0x03)
pub struct WriteItem { path, mode: WriteMode /* replace or create */, parents: bool, file_mode: Option<u32>, modified: Option<Timestamp>, expect: Digests }   // WriteInput::Item (0x16), ItemsEnd (0x17); End (0x11) ends an item's data
pub struct Ready { token: Option<String>, offset: Option<u64> }   pub struct Flushed { written: u64 }   // WriteOutput::Ready(Ready) (an empty body is Ready::default(); WriteOutput::ready()), Flushed (0x02); WriteInput::Flush (0x12)
// ReadRequest.items, ReadHeader.{index, modified, mode} (a bundle's item), ReadDone.index, WriteRequest.{items, resume}, WriteDone.index, WriteMode::Resume { token }, ReadRequest::bundle(), WriteRequest::bundle()
// Metadata also holds device, inode, links: Option<u64> (absent where the host cannot report them). TransferInfo holds walk, walk_limits (WalkLimits { max_streams, max_entries }), bundles, resume.
```

## Hash (`bohio_proto::hash`)

```rust
#[non_exhaustive] pub enum Algorithm { Md5, Sha1, Sha256, Sha384, Sha512, Blake3, Xxh3, Xxh128, Xxh64, Crc32c, Other(String) }   // Ord; a string on the wire
impl Algorithm { pub const KNOWN: [Algorithm; 10]; pub fn name(&self) -> &str; pub fn from_name(&str) -> Self; pub const fn is_known(&self) -> bool; pub const fn hex_len(&self) -> Option<usize>; }
pub type Digests = BTreeMap<Algorithm, String>;                // lowercase hex in the byte order md5sum, b3sum, xxhsum print
pub struct HashRequest { algorithms: Vec<Algorithm>, blocks: Option<BlockOptions> }   // open metadata of bohio-hash/1; HashRequest::new(algorithms)
pub struct HashItem { path, offset: u64, length: Option<u64>, if_size: Option<u64>, if_modified: Option<Timestamp> }   // HashItem::whole(path)
pub struct HashResult { index: u64, size: u64, modified: Option<Timestamp>, length: u64, unchanged: bool, hashes: Digests, block_size: Option<u64>, strong_len: Option<u64> }   // the last two with `blocks` asked for
pub struct BlockOptions { size: Option<u64>, rolling: Option<String>, strong_len: Option<u64> }   // the signature of each item: strong hash = the request's first algorithm cut to strong_len
pub struct HashBlocks { index, first, size: u64, rolling: Vec<u32>, strong: Vec<u8> }   // 0x02: the next blocks of an item's signature, before that item's result
pub struct ItemError { index: u64, code: ErrorCode, message: String }               // ItemError::new(index, body), .body()
pub struct HashDone { pub items: u64 }
#[non_exhaustive] pub enum HashOutput { Result(HashResult), Blocks(HashBlocks), ItemError(ItemError), Done(HashDone), Error(ErrorBody) }   // tags 0x01..0x05
#[non_exhaustive] pub enum HashInput { Item(HashItem), End }                         // tags 0x10, 0x11
```

`bohio-hash/1`: one stream of items, answered in order; an item that fails is an `ItemError` and the stream goes on. See `docs/protocol.md`.

## Forward (`bohio_proto::forward`)

```rust
#[non_exhaustive] pub enum Target { Tcp { host: String, port: u16 }, Unix { path: String }, Pipe { name: String } }   // tagged by "type", snake_case; Hash, Display, FromStr (BadTarget): HOST:PORT (an IPv6 address in brackets), unix:PATH, pipe:NAME
impl Target { pub const fn kind(&self) -> &'static str }                                // "tcp", "unix" or "pipe"
pub struct BadTarget;                                                                   // Display, Error
pub struct ConnectRequest { pub target: Target }                                        // the open's metadata of `bohio-connect/1`
impl ConnectRequest { pub const fn new(Target) -> Self; pub fn to_metadata(&self) -> Result<Vec<u8>, Error>; pub fn from_metadata(&[u8]) -> Result<Self, Error> }   // an unknown kind is Error::Decode
pub struct Connected { pub address: Option<String> }                                    // Default; the address a TCP connection reached
#[non_exhaustive] pub enum Answer { Connected(Connected), Error(ErrorBody) }            // tags 0x01 and 0x05, the host's first frame; encode() -> Result<Vec<u8>, Error>, decode(&[u8])
pub struct ForwardInfo { pub enabled: bool, pub connect: Vec<String>, pub listen: Vec<String> }   // `info.forward`: the target kinds the host connects to and the listener kinds it binds ("tcp", "unix" or "pipe")
#[non_exhaustive] pub enum Bind { Tcp { host: String, port: u16 /* 0 = the host chooses */ }, Unix { path: String }, Pipe { name: String } }   // Target's shape and spelling (FromStr/Display, BadTarget); a TCP host is an IP address
pub struct ListenRequest { pub bind: Bind, pub backlog: Option<u32> }                  // the open's metadata of `bohio-listen/1`; new(Bind), to_metadata(), from_metadata()
pub struct Listening { pub address: String, pub token: String }                        // `0x01`: what was bound (a TCP address with the chosen port, `unix:PATH`, `pipe:NAME`); a 128-bit hex token
pub struct Arrival { pub id: u64, pub source: Option<String> }                         // `0x02`
#[non_exhaustive] pub enum ListenFrame { Listening(Listening), Arrival(Arrival), Error(ErrorBody) }   // tags 0x01, 0x02, 0x05; encode(), decode(&[u8])
pub struct AcceptRequest { pub token: String, pub id: u64 }                            // the open's metadata of `bohio-accept/1`; the host answers with `Answer`
```

`bohio-connect/1`: after `Connected` the stream is raw bytes both ways, untagged, a `finish` a half-close; an `Error` is the last frame. See `docs/protocol.md`.

## Gui (`bohio_proto::gui`)

```rust
pub const GUI: &str = "bohio-gui/1";   // in `protocol`
pub struct GuiRequest { pub session: Option<String>, pub want: Option<Vec<Want>> }   // `new(want)`, `wants()` (default [View], sorted), to_metadata / from_metadata
#[non_exhaustive] pub enum Want { View, Input, Clipboard, Sound, Other }   // "view", "input", "clipboard", "sound"; a value a newer peer sends decodes as `Other`
pub struct DisplayId(pub String);   pub struct Rect { x, y, width, height: u32 }  // `fits(w, h)`, `area()`
pub struct Display { id, name, primary, x, y: i32, width, height, scale: f64, rotation }   pub struct State { active, locked: Option<bool>, displays }
pub struct Ready { session, granted: Vec<Want>, state: State, serves: Vec<String> }   // `serves(word)`: CLIPBOARD_FORMATS ("clipboard_formats"), SOUND ("sound"), VIDEO ("video"); the frames below that need a word are never answered by a host without it
#[non_exhaustive] pub enum ImageFormat { Png, Jpeg, Webp, Other }   // ALL (the three), name(), from_name(); an unknown name decodes as `Other`
pub struct Snapshot { seq, display, region, format, quality, max_width, max_height, cursor: bool, settle: Option<SettleOptions> }   // Default
pub struct ImageHeader { seq, display, format, width, height, region, scale: f64, cursor: Option<Point>, length: u64, settled: Option<Settled> }
#[non_exhaustive] pub enum InputEvent { Move, Button, Scroll, Key, Text, Wait }     // tagged by `type`; `InputEvent::combo("ctrl+shift+t") -> Result<Vec<_>, BadCombo>` (xdotool names; `BadCombo { part }` is the 1-based position of the part that is not a key, never its text)
pub const KEY_NAMES: &[&str];   pub fn is_key(key: &str) -> bool;  // a listed name or exactly one character
pub struct Input { seq, events }   pub struct InputDone { seq, applied }   pub struct Settle { seq, display, region, quiet_ms, timeout_ms }   pub struct SettledFrame { seq, settled, waited_ms }
#[non_exhaustive] pub enum WatchEncoding { Auto /* default */, Lossless, Jpeg, Other }   #[non_exhaustive] pub enum RectEncoding { ZstdRgb, RawRgb, Jpeg, Png, Other }   // `name()`, `lossless()`; "zstd_rgb", "raw_rgb", "jpeg", "png"; an unknown value decodes as `Other`
pub struct Watch { seq, display, region, fps, encoding, quality, max_width, max_height, max_rate: Option<u64>, cursor: bool, refine: Option<bool>, key: bool, tell: bool }   // Default; an absent field is the host default
pub struct Unwatch { seq }   pub struct Ack { frame: u64 }   pub struct UpdateRect { x, y, width, height, encoding: RectEncoding, length: u64 }   // `rect()`
pub struct UpdateHeader { frame, display, width, height, scale: f64, key: bool, rects: Vec<UpdateRect>, cursor: Option<Point>, level: u32, ack_ms: Option<u64> }   pub struct CursorFrame { display, x, y, visible }
pub struct ClipboardGet { seq }   pub struct ClipboardSet { seq, text }   pub struct ClipboardText { seq, text }   pub struct RequestError { seq, code, message }   // `new(seq, body)`, `body()`
#[non_exhaustive] pub enum GuiOutput { Ready, Image, Data(Vec<u8>), Update, Cursor, Error, InputDone, Settled, Clipboard, State, RequestError, ClipboardHolds, ClipboardHeader, ClipboardTaken, SoundBegins, SoundOver, SoundPiece, Told, Done, VideoBegins, VideoPacket, VideoOver }   // encode / decode; tags 0x01 0x02 0x03 0x04 0x0a 0x05 0x06 0x07 0x08 0x09 0x0b 0x0c 0x0d 0x0e 0x20 0x22 0x21 0x0f 0x23 0x24 0x25 0x26
#[non_exhaustive] pub enum GuiInput { Snapshot, Watch, Unwatch, Ack, Input, Settle, ClipboardGet, ClipboardSet, ClipboardAsk, ClipboardFetch, ClipboardPut, SoundOn, SoundOff, Data(Vec<u8>), Resize, Refresh, VideoOn, VideoOff, VideoAck, VideoKey }                                  // tags 0x10 0x11 0x12 0x13 0x14 0x15 0x16 0x17 0x18 0x19 0x1a 0x1c 0x1d 0x1b 0x1e 0x1f 0x30 0x31 0x32 0x33
pub struct ClipboardAsk { seq }   pub struct ClipboardFetch { seq, formats }   pub struct ClipboardPut { seq, items: Vec<ClipboardPart> }   pub struct ClipboardPart { format, length: u64 }   pub struct ClipboardFormat { format, size: Option<u64> }
pub struct ClipboardHolds { seq, revision, private, formats: Vec<ClipboardFormat> }   pub struct ClipboardHeader { seq, revision, private, items: Vec<ClipboardPart>, left_out }   pub struct ClipboardTaken { seq, formats }   // MIME types; the parts' bytes follow the header in `Data`
pub struct SoundOn { seq, codecs }   pub struct SoundOff { seq }   pub struct SoundBegins { seq, codec, rate: u32, channels: u32, scope }   pub struct SoundPiece { at_us: u64, frames: u32, dropped: u32, data }   pub struct SoundOver { seq, reason }
pub struct VideoOn { seq, display: Option<DisplayId>, codecs }   pub struct VideoOff { seq }   pub struct VideoAck { packet: u64 }   pub struct VideoKey { seq }   // Default on VideoOn; VideoKey is answered by Done
pub struct VideoBegins { seq, codec, width: u32, height: u32, framing, length_size: Option<u32>, setup: Vec<u8>, rotation: Option<u32>, matrix, range, primaries, transfer }   pub struct VideoPacket { packet: u64, at_us: u64, key, dropped: u32, length: u64 }   pub struct VideoOver { seq, reason }   // a packet's bytes follow in `Data`
pub struct Told { bell, clipboard, notices: Vec<notice::Notice>, pointer: Option<PointerShape> }   pub struct PointerShape { width, height, hot_x, hot_y, known }   // `length()`; the pointer's RGBA bytes follow in `Data`; at most `POINTER_SIDE` (512) a side
pub struct Resize { seq, display: Option<DisplayId>, width: u32, height: u32 }   pub struct Refresh { seq }   pub struct Done { seq, later: bool }   // the words of `Ready.serves`: `NEWS`, `RESIZE`, `REFRESH`
pub struct GuiInfo { enabled, available, reason, backend, input, clipboard, lock_detection, clipboard_formats, sound, video, formats, sessions: Vec<GuiSession> }   // `info.gui`
#[non_exhaustive] pub enum ApproveOutput { Pending { requests: Vec<PendingRequest> }, Decided { id, found } }   #[non_exhaustive] pub enum ApproveInput { Decide { id, allow } }   // `bohio-gui-approve/1` (`local::GUI_APPROVE`)
pub struct HelperHello { session, user, state }   pub struct HelperPolicy { indicator_notify, input_when_locked, input_when_lock_unknown, max_input_rate, max_snapshot_pixels, max_batch_events, max_text, clipboard_max_bytes, clipboard_max_content: Option<u64>, max_fps }
pub struct HelperOpen { request: GuiRequest, peer, session, granted: Vec<Want>, policy }   #[non_exhaustive] pub enum HelperMessage { State { state }, Event { peer, change: HelperChange } }   #[non_exhaustive] pub enum HelperChange { Started, Ended, ClipboardRead, ClipboardWritten, SoundStarted, SoundEnded, Refused }
                                                       // `bohio-gui-helper/1` (`local::GUI_HELPER`): the helper's first stream, and the open metadata of the `bohio-gui/1` streams a node opens on it
```

`Info` is not `Eq` (a scale is a float). An `update` rectangles' bytes follow in `Data` frames, exactly the sum of their `length`s.

## Info (`bohio_proto::info`)

```rust
pub const PROTOCOL_VERSION: u32 = 1;
pub struct Info { protocol, service: Service{name, version}, host_id: Option<String>, os, arch, shells: Vec<ShellInfo{kind, path}>,
                  filesystem: FilesystemInfo{enabled, symlinks, unix_modes, windows_attributes, case_sensitive, separator},
                  exec: ExecInfo{enabled, signals: Vec<Signal>}, shell: SessionInfo{enabled, signals: Vec<Signal>},
                  sessions: DetachedInfo{enabled, scrollback, max_scrollback, linger_ms: u64}, limits: Limits{max_streams, max_processes, max_sessions: Option<u64>},
                  transfer: TransferInfo{hashes: Vec<Algorithm>, hash_limits: HashLimits{max_streams: u64, rate: u64 /* 0 unlimited */},
                         compression: Vec<CompressionInfo{algorithm: Codec, levels: Levels{min, max}, default_level: i32, window_log_max: u32}>,
                         compression_default: Option<Compression>, prepared: bool,
                         delta: DeltaInfo{rolling: Vec<String>, min_block, max_block, min_size, max_signature_bytes: u64}},
                  forward: ForwardInfo{enabled, connect, listen}, gui: GuiInfo }
```

Every field has a default and unknown keys are ignored: a client works with a host that reports less or more. The structs are `#[non_exhaustive]`: build one from `Default` and assign its fields (`ShellInfo::new(kind, path)` and `CompressionInfo::new(algorithm, levels, default_level, window_log_max)` for the two without a default). `os` and `arch` are
`std::env::consts` names. `separator` is the host's native path separator.

## Power and media (`bohio_proto::power`, `bohio_proto::media`)

```rust
pub const POWER: &str = "bohio-power/1";  pub const MEDIA: &str = "bohio-media/1";   // one request, one answer; tag 0x01 the result, 0x05 an error
power::Request { source: Option<String>, action: Action }  Action { Status, On, Off, SoftOff, Cycle, Reset, Nmi }  power::State { state: String, done: bool }  power::Answer { State, Error }
media::Request { source, op: Op { Status, Insert, Eject }, slot: Option<String>, image: Option<Image> }  Image { Url { url }, Path { path } }  media::Slot { slot, inserted, image, size }  media::Slots  media::Answer { Slots, Error }
info::AccessInfo { terminal, desktop, power, media, fs, exec: Vec<SourceEntry> }  info::SourceEntry { name, provider, default, available, reason, offers, lacks }   // Info.access
shell::Program::Console { source: Option<String>, own: bool }  shell::Request::console(Option<&str>)  shell::Request::own(Option<&str>)  shell::Started.pid: Option<u32>  gui::GuiRequest.source: Option<String>   // `source` is also on the control, read, write, hash, walk, search and exec requests
```

## Machines behind a host (`bohio_proto::gateway`)

```rust
pub struct ListRequest { pub watch: bool }   pub struct OpenRequest { pub machine: String }   // each: to_metadata() / from_metadata(&[u8])
#[non_exhaustive] pub struct Machine { pub id: String, pub name: String, pub group: Vec<String>, pub reach: Reach, pub reason: Option<String>, pub seen: Option<u64> /*seconds since 1970*/, pub kind: Option<String>,
    pub os: Option<String>, pub arch: Option<String>, pub acts: Vec<String> /*permission names*/, pub node: Option<String>, pub made: bool, pub through: Vec<String> /*nearest first*/ }   // Default
impl Machine { pub fn new(id, name) -> Self; pub fn is_named(&self) -> bool; pub fn bounded(self) -> Self /*texts and lists cut*/;
    pub fn passed_on(self, own: &str, from: &str, most: usize) -> Option<Self>; }   // the row a gateway tells of another's machine; None for a circle or a way longer than `most`
#[non_exhaustive] pub enum Reach { Up, Away, Unknown /*default, and any later word*/ }   #[non_exhaustive] pub enum Why { Gone, Withdrawn /*and any later word*/ }
pub struct Left { pub id: String, pub why: Why }   pub struct Complete { pub untold: u64 }   pub struct Ready { pub node: String, pub made: bool }
#[non_exhaustive] pub enum News { Machines(Vec<Machine>), Left(Vec<Left>), Complete(Complete), Error(ErrorBody) }   // encode() / decode(&[u8])
#[non_exhaustive] pub enum Opened { Ready(Ready), Error(ErrorBody) }                                                // encode() / decode(&[u8]); after Ready the stream is a link
pub fn is_id(text: &str) -> bool;   pub const MAX_ID: usize = 256;  MAX_TEXT = 512;  MAX_ENTRIES = 64;  MAX_ROWS = 64;  MAX_MACHINES = 65_536;  MAX_LIST_BYTES = 16 MiB;
```

How a gateway's machines are reached, changed by who has the right to (`bohio-machine-change/1`, `gateway::change`): the peer sends one `Act`,
the gateway answers with one `Outcome`.

```rust
pub const KEPT: &str;                       // stands in a value for a credential the gateway keeps; sent back it leaves it as it is
#[non_exhaustive] pub enum Act { Kinds, Read(Which), Change(Change), Add(Add), Remove(Remove), Try(Try), Access(Which), Grant(Grant) }   // encode() / decode(&[u8]); tags 0x01 0x02 0x03 0x04 0x06 0x07 0x08 0x09
#[non_exhaustive] pub enum Outcome { Kinds(Vec<Kind>), Kept(Box<Kept>), Done(Done), Tried(Vec<Tried>), Access(Vec<Holder>), Again(Vec<Again>), Invalid(Invalid), Error(ErrorBody) }   // encode() / decode(&[u8]); tags 0x01 0x02 0x03 0x04 0x06 0x07 0x08 0x05
pub struct Which { machine: String }   pub struct Kind { name: String, schema: Document }
pub struct Kept { machine: String, name: String, group: Vec<String>, kind: Kind, values: Document, revision: Option<String> }
pub struct Change { machine: String, revision: Option<String>, name: Option<String>, group: Option<Vec<String>>, values: Option<Document> /*whole*/ }   // Default; what is absent stays
pub struct Add { machine: Option<String>, name: String, group: Vec<String>, kind: String, values: Document }   pub struct Remove { machine: String, revision: Option<String> }
pub struct Try { machine: Option<String>, kind: Option<String>, values: Document }   pub struct Tried { what: String, why: Option<String> /*None: it worked*/ }
pub struct Grant { machine: String, who: String, role: Option<String> /*None takes it away*/ }   pub struct Holder { who: String, name: Option<String>, role: String }
pub struct Done { machine: String, revision: Option<String> }   pub struct Again { at: String, by: Option<String> }   pub struct Invalid { at: String, why: String }
```

`Again` names credentials to be given once more, because what decides where they are sent changed. `Error` is `denied`, `not_found`,
`changed` (another `revision` than the act was meant for) or `unsupported`.

`info::Info` gains `vouched: Option<Vouched { by: String, kind: Option<String> }>`: set by a node a gateway made.

## Git repositories (`bohio_proto::git`)

```rust
pub const MAX_VERSION: u8 = 2;
#[non_exhaustive] pub enum Service { UploadPack, ReceivePack }   // kebab-case; the host sends (fetch), the host receives (push); name(), from_name(&str) (with or without `git-`)
pub struct GitRequest { service: Service, path: String /* the host's own path text; relative: from the grant's folders */, version: Option<u8> }   // new(Service, path); to_metadata(), from_metadata(&[u8])
```

After the open the frames are `exec::{Input, Output}`.

## VS Code server (`bohio_proto::vscode`)

```rust
pub const VSCODE: &str = "bohio-vscode/1";   // in `protocol`
#[non_exhaustive] pub enum Op { Prepare, Start, Connect }   // snake_case; Prepare: install the server of a commit or find it installed; Start: run it or find it running; Connect: raw bytes to it
pub struct Request { op: Op, commit: String /* 7 to 64 hex digits */, quality: String /* "stable" */, platform: String /* "linux" */, arch: String /* "x64" */, flavour: String /* "vscode" */,
                     url: Option<String> /* http or https; Prepare */, sha256: Option<String> /* 64 hex digits; checked on a download, required for an upload */, offline: bool /* Prepare: do not download */, accept_license: bool /* Start */ }
impl Request { pub fn new(Op, commit: &str) -> Self; pub fn validate(&self) -> Result<(), &'static str>; pub fn to_metadata(&self) -> Result<Vec<u8>, Error>; pub fn from_metadata(&[u8]) -> Result<Self, Error>; }
#[non_exhaustive] pub enum State { Present, Installed, Upload, Started }   // snake_case
pub struct Reply { state: State, why: Option<String> /* Upload: why the download did not do */, port: Option<u16>, token: Option<String> /* Started */ }   // Reply::of(State)
#[non_exhaustive] pub enum Answer { Reply(Reply), Error(ErrorBody) }   // tags 0x01 and 0x05; encode(), decode(&[u8])
```

`validate` spells every field that becomes a path or a command line narrowly (lowercase words of at most 16 characters, a hexadecimal commit), so a peer cannot name a folder or a flag; the host refuses the stream, with the reason, when it fails. One stream is one operation. `Prepare` answers `Present`, `Installed` or `Upload`: after `Upload` the client sends the archive as raw, untagged messages, finishes the stream, and the host answers `Installed` or an `Error` once the SHA-256 matched and the archive was unpacked. `Start` answers `Started` with the loopback port and the connection token. `Connect` has no answer: the stream is raw bytes both ways, one stream for each connection the editor makes, and a refusal is the stream's own end with its reason. The grant is `vscode`.

## Shells (`bohio_proto::shell`)

```rust
#[non_exhaustive] pub enum ShellKind { Sh, Bash, Zsh, Cmd, Powershell, Pwsh, Other }   // snake_case on the wire
impl ShellKind { pub const KNOWN: [Self; 6]; pub const fn program(self) -> &'static str; }  // the PATH name; "" for Other
pub const DEFAULT_COLS: u16 = 80;  pub const DEFAULT_ROWS: u16 = 24;  pub const MAX_DIMENSION: u16 = 32_767;   // ConPTY holds sizes as i16

pub struct Request { pub program: Program, pub cwd: Option<String>, pub env: exec::Env, pub cols: u16 /* 80 */, pub rows: u16 /* 24 */,
                     pub timeout_ms: Option<u64> /* the deadline: `Exit::timed_out` */, pub session: Option<session::SessionRequest>,
                     pub asks: Option<Asks> /* somebody answers questions; absent: none is asked */ }
pub struct Asks { pub answered_by: String /* person, program */, pub who: Option<String> /* whose answers; absent: each open is somebody else's */ }
pub struct Question { pub id: u64, pub question: Document /* bohio_api::Question, as CBOR */ }   pub struct Withdrawn { pub id: u64 }
pub struct notice::Notice { pub severity: String /* info, warning, error */, pub code: String, pub text: String }
pub struct Answer { pub id: u64, pub outcome: String, pub values: Option<Document> /* a map; may hold secrets */ }
impl Request { pub fn kind(ShellKind) -> Self; pub fn argv(argv) -> Self;
               pub fn to_metadata(&self) -> Result<Vec<u8>, Error>; pub fn from_metadata(&[u8]) -> Result<Self, Error>; }
#[non_exhaustive] pub enum Program { Kind { kind: ShellKind }, Argv { argv: Vec<String> } }       // tagged by "type"
pub mod line { pub const BREAK: &str = "break"; pub const LINE: &str = "line"; pub const MAX_BREAK_MS: u64 = 5_000; pub struct Break { id: u64, millis: u64 }   pub struct SetLine { id: u64, line: LineSettings }
    pub struct LineSettings { baud_rate: Option<u32>, data_bits: Option<u8>, parity: Option<String>, stop_bits: Option<u8>, flow_control: Option<String>, dtr: Option<bool>, rts: Option<bool> }   pub struct Done { id: u64, error: Option<ErrorBody>, line: Option<LineSettings> } }   // sent only where `serves` has the word
pub struct Started { pub pid: Option<u32> /* none for a console */, pub session: Option<String>, pub serves: Vec<String> /* line::BREAK, line::LINE */ }   // Started::new(pid)
pub struct Exit { pub code: Option<i32>, pub signal: Option<i32>, pub timed_out: bool, pub killed: bool, pub ended: Option<Ended> }   // Default
pub struct Ended { pub why: String /* exited, closed, lost, stopped, refused */, pub text: Option<String> }
pub struct Size { pub cols: u16, pub rows: u16 }
#[non_exhaustive] pub enum Output { Started(Started), Data(Vec<u8>), Signalled(Signalled) /* 0x08 */, Exit(Exit), Error(ErrorBody), Question(Question) /* 0x0a */, Withdrawn(Withdrawn) /* 0x0b */, Notice(notice::Notice) /* 0x0c */, Done(line::Done) /* 0x0d */ }   // host to client
#[non_exhaustive] pub enum Input { Data(Vec<u8>), Resize(Size), Kill, Signal(Signal) /* 0x15 */, Answer(Answer) /* 0x16 */, Break(line::Break) /* 0x17 */, Line(line::SetLine) /* 0x18 */ }                                       // client to host
impl Output { pub fn encode(&self) -> Result<Vec<u8>, Error>; pub fn decode(&[u8]) -> Result<Self, Error>; }
impl Input  { pub fn encode(&self) -> Result<Vec<u8>, Error>; pub fn decode(&[u8]) -> Result<Self, Error>; }
```

`bohio-shell/1`: one stream is one session; the open's metadata is the `Request`. Tags: host to client `0x01` started (CBOR),
`0x02` data (raw terminal bytes, escape sequences included), `0x04` exit (CBOR), `0x05` error (CBOR), `0x08` signalled (CBOR); client to host `0x10` data
(raw; Enter is `\r`), `0x11` resize (CBOR `Size`), `0x12` kill, `0x15` signal (CBOR `SignalRequest`). With `argv` the request is `exec` on a terminal, `timeout_ms` its deadline. `Started` is the first frame, but for the
questions a request with `asks` allows (`0x0a` question, `0x0b` withdrawn, `0x16` answer, all CBOR); `Exit` and `Error` are the last
the host sends, and `Exit` follows every output byte. `Output::decode` and `Input::decode` return `Error::Tag` for a tag this
version does not know, which a reader may skip.

## Exec (`bohio_proto::exec`)

```rust
pub struct Request { pub source: Option<String> /* the exec source; the node's default when absent */, pub command: Command, pub cwd: Option<String>, pub env: Env, pub stdin: Stdin, pub timeout_ms: Option<u64>, pub output_compression: Option<Compression>, pub stdin_compression: Option<Compression>,
                     pub session: Option<session::SessionRequest> /* detached: needs the peer's `session` */ }
impl Request { pub fn argv(argv) -> Self; pub fn shell(kind: ShellKind, script) -> Self;
               pub fn to_metadata(&self) -> Result<Vec<u8>, Error>; pub fn from_metadata(&[u8]) -> Result<Self, Error>; }
#[non_exhaustive] pub enum Command { Argv { argv: Vec<String> }, Shell { kind: ShellKind, script: String } }
pub struct Started { pub pid: u32, pub output_compression: Option<Compression>, pub stdin_compression: Option<Compression>, pub session: Option<String> }   // Started::new(pid); `session`: the id (128 bits as hex)
#[non_exhaustive] pub enum Stdin { Closed /* default */, Open }
#[non_exhaustive] pub enum Output { Started(Started), Stdout(Vec<u8>), Stderr(Vec<u8>), StdoutCompressed(Vec<u8>) /* 0x06 */, StderrCompressed(Vec<u8>) /* 0x07 */, Signalled(Signalled) /* 0x08 */, Exit(Exit), Error(ErrorBody) }   // host to client
#[non_exhaustive] pub enum Input { Stdin(Vec<u8>), StdinCompressed(Vec<u8>) /* 0x13 */, StdinEnd, Kill, Signal(Signal) /* 0x15 */ }                              // client to host
impl Output { pub fn encode(&self) -> Result<Vec<u8>, Error>; pub fn decode(&[u8]) -> Result<Self, Error>; }
impl Input  { pub fn encode(&self) -> Result<Vec<u8>, Error>;    pub fn decode(&[u8]) -> Result<Self, Error>; }
```

One stream message is one frame: a tag byte, then the body. Tags: host to client `0x01` started (CBOR), `0x02` stdout (raw),
`0x03` stderr (raw), `0x04` exit (CBOR), `0x05` error (CBOR), `0x08` signalled (CBOR); client to host `0x10` stdin (raw), `0x11` stdin end, `0x12` kill, `0x15` signal (CBOR `SignalRequest`).
`Exit` and `Error` are the last frame the host sends; `Exit` follows every output byte. `Command::Argv` runs the first element
directly and never through a shell; `Command::Shell` is only for a caller that chose a shell. `Output::decode` and
`Input::decode` return `Error::Tag` for a tag this version does not know, which a reader may skip.

## Signals (`bohio_proto::signal`)

```rust
#[non_exhaustive] pub enum Signal { Interrupt, Terminate, Hangup, Quit, User1, User2, Kill, Other }   // snake_case on the wire; Signal::ALL (the seven), name(), from_name(), Display; an unknown name decodes as `Other`
pub struct SignalRequest { pub signal: Signal }                                                // the body of the client's 0x15 frame (exec and shell)
pub struct Signalled { pub signal: Signal, pub delivered: bool, pub message: Option<String> }   // the host's 0x08 answer; `delivered: false` is an answer, not an error
```

What each does on each system, and `info.exec.signals` / `info.shell.signals` (what a host delivers): `docs/protocol.md` "Signals".

## Sessions (`bohio_proto::session`)

```rust
pub struct SessionRequest { pub name: Option<String>, pub scrollback: Option<u64>, pub on_full: Option<OnFull>, pub linger_ms: Option<u64>, pub detach: bool }   // Default; `session` of an exec or shell request
#[non_exhaustive] pub enum OnFull { DropOldest, Pause }                       // snake_case; the host's default is `Pause` for an exec, `DropOldest` for a shell
#[non_exhaustive] pub enum Kind { Exec, Shell, Other }
pub struct Attach { pub session: String, pub from: Option<u64> }             // the open's metadata of `bohio-attach/1`: to_metadata(), from_metadata()
pub struct Attached { pub kind: Kind, pub from: u64, pub lost: u64, pub serves: Vec<String> /* as in shell::Started */ }         // the host's first frame, tag 0x09: encode(), decode(); frames of `kind` follow
pub struct Listed { id, name: Option<String>, kind, program: String, started: Timestamp, attached: bool, exit: Option<exec::Exit>, next: u64, buffered: u64, peer: Option<String> }
```

`bohio-attach/1` answers `0x09` `attached` or `0x05` `error` (`not_found` for an id the peer does not hold), then the exec's or shell's own host frames from `from` and live; the client sends that protocol's client frames. The offset counts standard output and standard error together, in order.

## Local control (`bohio_proto::local`)

Spoken only on a running node's local endpoint, never on a peer's link (CDDL in `docs/protocol.md`, "Local control").

```rust
pub const VIA: &str = "bohio-via/1";   pub const LINKS: &str = "bohio-links/1";   pub const PROVIDERS: &str = "bohio-providers/1";   pub const PAIR: &str = "bohio-pair/1";
pub struct LibraryEntry { path, state /*"loaded"|"skipped"|"failed"*/, detail, digest: Option<String> }   pub struct ProgramEntry { name, path, state /*"running"|"failed"*/, detail, digest: Option<String>, restarts: u32 }   pub struct ProvidersReply { check_access: bool, libraries: Vec<LibraryEntry>, programs: Vec<ProgramEntry> /*default empty*/ }   // encode(), decode(&[u8]); the open has no metadata
pub struct PairRequest { lifetime_ms: Option<u64> }   // Default; to_metadata(), from_metadata (empty is the default)
#[non_exhaustive] pub enum PairReply /* tagged by `type`, as ApproveOutput, ApproveInput, HelperChange and HelperMessage are; vectors/pair.json */ { Armed { pin: String, lifetime_ms: u64, listening: Vec<String> /* the endpoints the node bound; left out when empty */ }, Paired { peer: String }, Ended { reason: String } }   // encode(), decode(&[u8]); first Armed, then Paired or Ended
pub struct ViaRequest { peer: String, protocol: String, metadata: Vec<u8> /* a CBOR byte string */ }   // to_metadata(), from_metadata(&[u8])
pub struct LinksRequest { wait_ms: Option<u64> }   // Default; to_metadata(), from_metadata (empty is the default)
pub struct LinkEntry { peer, side: String /* dialed|answered */, endpoint: Option<String>, source: Option<String>, since: u64, mine: Vec<String>, theirs: Option<Vec<String>> }
pub struct LinksReply { links: Vec<LinkEntry> }    // Default; encode(), decode(&[u8])
```

## Compression (`bohio_proto::compress`)

```rust
#[non_exhaustive] pub enum Codec { Zstd, Lz4, Deflate, None, Auto, Other(String) }   // Ord; a string on the wire; Codec::KNOWN = the three that compress
impl Codec { pub fn name(&self) -> &str; pub fn from_name(&str) -> Self; pub const fn compresses(&self) -> bool; }
pub struct Compression { pub algorithm: Codec, pub level: Option<i32>, pub window_log: Option<u32> }   // the request, or what the host used
impl Compression { const fn none() / auto() / new(Codec); fn level(self, i32) / window_log(self, u32); const fn is_requested(&self) -> bool; fn parse("zstd:19") -> Result<Self, ParseError>; }   // also FromStr; `ParseError::Level` (#[non_exhaustive]) never quotes the text
pub struct Resume { pub token: String, pub offset: u64 }      // a prepared read, from a compressed offset
pub struct Progress { pub prepared: u64 }                     // `0x08` frame: bytes of the file compressed so far
```

Compressed bytes travel in a tag of their own beside the raw one (read host to client `0x06`, write client to host `0x14`, exec `0x06` stdout and `0x07`
stderr from the host, `0x13` stdin from the client). The new fields of requests and headers are left out of the CBOR when absent, so a peer that never asks
sends the bytes it always did. **A raw frame ends the compression context**; the rules and bounds are in `docs/protocol.md` ("Compression").

## Search, follow, stats and which (`bohio_proto::search`, `fs`, `control`)

```rust
// search: `bohio-search/1` (needs fs.read). Open metadata SearchRequest; the client sends nothing after it; host frames 0x01 File, 0x02 Match, 0x03 ItemError, 0x04 Done, 0x05 Error
pub const protocol::SEARCH: &str = "bohio-search/1";
#[derive(Default)] pub struct SearchScope { roots: Vec<String> /* at least one */, depth: Option<u64>, include: Vec<String>, exclude: Vec<String> }   // the options of bohio-walk/1 that apply
#[derive(Default)] pub struct SearchRequest { walk: SearchScope, hidden: bool, pattern: String /* not empty */, literal: bool, case_insensitive: bool, context: u64, max_matches: Option<u64>, max_files: Option<u64> }   // to_metadata()/from_metadata()
pub struct SearchFile { root: u64, path: String /* below the root; empty when the root is the file */, size: u64 }
pub struct SearchMatch { line: u64 /* from 1 */, text: String, before: Vec<String>, after: Vec<String>, truncated: bool }
pub struct SearchItemError { root: u64, path: Option<String>, code: ErrorCode, message: String }   // body()
pub struct Skipped { binary: u64, large: u64, unreadable: u64 }   pub struct SearchDone { files: u64, matches: u64, skipped: Skipped, truncated: bool }
#[non_exhaustive] pub enum SearchOutput { File(SearchFile), Match(SearchMatch), ItemError(SearchItemError), Done(SearchDone), Error(ErrorBody) }   // encode()/decode(&[u8])

// follow: ReadRequest.follow: Option<ReadFollow> (None in `ReadRequest::whole`), ReadHeader.follow: bool, ReadOutput::Truncated(Truncated) (host frame 0x0a)
#[derive(Default)] pub struct ReadFollow { by: Option<FollowBy> /* None: Handle */, interval_ms: Option<u64> /* at least 1; None: the host's [filesystem] follow_interval */, tail: Option<u64> /* bytes before the end; 0: only what is appended */ }
#[non_exhaustive] pub enum FollowBy { Handle, Name }   pub struct Truncated { size: u64, replaced: bool }

// control: Call::Stats and Call::Which { names: Vec<String> } (both need `info`); Reply::Stats(Box<Stats>) and Reply::Which { found: BTreeMap<String, Option<String>> }
#[derive(Default)] pub struct Stats { hostname: Option<String>, uptime_s: u64, cpus: u64, load: Option<[f64; 3]> /* None on Windows */, memory: Memory { total, available }, swap: Swap { total, free }, disks: Vec<Disk { mount, filesystem: String, total, available: u64 }> }

// info: TransferInfo.search: bool, `search_limits: SearchLimits { max_searches, max_file_bytes, max_line_bytes, max_matches, max_files, max_context, deadline_ms: u64 }` and `follow: bool` are part of TransferInfo
```

## Gotchas

- Raw output is bounded by the stream's message size, not by this crate: a host splits it into frames of at most that size less one.
- `Exit::killed` is `true` whenever the host ended the tree (kill frame, closed stream or deadline); `timed_out` says it was the deadline.
