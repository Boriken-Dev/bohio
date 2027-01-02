# `bohio` single-file modules — API header

Part of the `bohio` API header (`../AGENTS.md`): the modules that are one file each.

## Control stream (`bohio::control`)

```rust
pub struct Context<'a> { pub filesystem: fs::Context<'a>, pub info: &'a Info, pub current: Option<Current<'a>>, pub gui: Option<GuiProbe<'a>>, pub access: Option<AccessProbe<'a>>, pub files: Option<FilesProbe<'a>>,
                         pub sessions: Option<SessionsView<'a>>, pub path: Option<&'a OsStr> /*the host's own PATH, for `which`*/ }   // Copy; each probe is what `info` or a call asks at that call, none when absent
pub struct Current<'a>(pub &'a dyn Fn() -> Result<Grant, ErrorBody>);                         // Copy; the grant as it is now
pub fn serve(channel: &Arc<dyn Channel>, context: &Context<'_>) -> u64;                       // requests answered
```

Serves one `bohio/1` stream until the peer closes it or it fails, answering each request in order. `hello` needs no permission
(version 0 is `bad_request`; the answer is the lower of the two versions), `info` needs `info`, filesystem calls as above. A request
that cannot be read is answered with id `0` and `bad_request`; a reply too large for the stream is replaced by an `internal` error.
With `current`, each call is decided by the grant it returns at that call (its error answers the call), so a grant narrowed while the
stream is open applies to the next call; without it `filesystem.grant` is used throughout. `node::Node` always passes `current`.
## Capabilities (`bohio::info`)

```rust
pub fn collect(config: &NodeConfig, path: &OsStr) -> bohio_proto::info::Info;
```

The operating system and architecture, the shells found on `path` (`sh`, `bash`, `zsh`, `cmd`, `powershell`,
`pwsh`), the filesystem features (`unix_modes` on Unix, `windows_attributes` on Windows, `case_sensitive` off on Windows and
macOS, the native separator), whether execution and shells are enabled, the configured bounds, and `forward` (`enabled`, and the target kinds `connect` reaches and the listener kinds `listen` binds). `host_id` is `None`.

## The node (`bohio::node`, `bohio::link`, `bohio::peer`)

```rust
pub use bohio_client::dial::{Address, Opening};                    // where a host is and how it is opened: see bohio-client's header
pub struct Node;                                                   // Debug; no path, CLI or process-wide state is needed
impl Node {
    pub fn new(config: NodeConfig, identity: Identity, keys: Arc<dyn Keys>, grants: Arc<dyn Grants>) -> Result<Self, NodeError>;   // validates `config`; the proof is built once over `keys`
    pub fn with_events(self, events: Arc<dyn NodeEvents>) -> Self;  // default `LogEvents`
    pub fn with_path(self, path: OsString) -> Self;                 // the host's own PATH: programs, shells and `info`; default empty
    pub fn with_pairing(self, store: coqui_peer::TrustStore) -> Result<Self, NodeError>;   // lets the node pair on its own listeners (the store `respond` accepts a joiner in); without it every joiner is closed unanswered
    pub fn arm_pairing(&self, lifetime: Option<Duration>) -> Result<Armed, NodeError>;   // a new PIN (replacing the armed one), `[pairing] timeout` when None; Pairing error without a store or for a zero lifetime
    pub const fn host(&self) -> coqui_peer::PeerId;
    pub fn serve_listening(&self, listener: &cabuya::address::Listener, stop: &AtomicBool) -> io::Result<()>;   // accepts until `stop`, then closes the connections still proving themselves or linked, so it returns without waiting for each peer to leave; a thread per connection (a serial line: one link at a time, the port opened again after each); the node's one-time start work (non-default log lines, sweeps) runs once, in `Node::new`, not again for `with_path` or `with_sources`
    pub fn serve_stdio(&self) -> io::Result<()>;                   // the one link on standard input and output; nothing else may write to standard output
    pub fn serve_channel<C: Channel>(&self, channel: &C, source: Option<SocketAddr>);   // proves the peer on any unproven channel, serves its link to the end; refuses (logs, returns) past `max_connections` and, for a known `source`, `max_unproven_per_source`; at most max_links_per_peer per peer; the caller closes it
    pub fn connect_channel<C: Channel>(&self, channel: &C, expect: &PeerId, source: Option<SocketAddr>) -> Result<(), NodeError>;   // dials over an unproven channel (framed as `bohio_client::link::stream`): proves `expect` before sending its own key, serves the link as an answered one is, returns when it ends
    pub fn connect(&self, address: &Address, opening: &Opening, expect: &PeerId) -> Result<(), NodeError>;   // opens the address, then connect_channel; the link lists the address, and the one of a name that answered
    pub fn peer(&self, peer: &PeerId) -> Option<PeerLink>;          // the oldest link that is up to `peer`, whichever side made it
    pub fn links(&self) -> Vec<LinkInfo>;                           // every link that is up, oldest first
    pub fn run_forwards(&self, declarations: &dyn forward::Declarations, stop: &AtomicBool);   // keeps the `[peer."<id>".forward] local` / `remote` entries up until `stop`: see Forwarding
    pub fn run_dial(&self, peer: &PeerId, endpoint: &str, dial: &DialConfig, stop: &AtomicBool);   // keeps a link to `peer` at `endpoint` (text, read again at each attempt) until `stop`: dials, serves, waits (retry_min x retry_factor per failure, up to retry_max, with jitter), repeats; no dial while an up link to the peer exists
}
#[non_exhaustive] pub enum NodeError { Config(ConfigError), Proof(String), Pairing(String), Listen { endpoint, reason }, Dial { endpoint, reason }, Stranger { peer } }   // Dial: the path or the proof failed; Stranger: the dialed key proved itself and Keys do not accept it
#[non_exhaustive] pub struct LinkInfo { pub peer: PeerId, pub side: Side, pub endpoint: Option<String>, pub source: Option<SocketAddr>, pub since: SystemTime, pub mine: Vec<String> }   // `mine`: the tokens this node offers the peer now, computed when asked   // `side` (Dialed or Answered) decides nothing
#[derive(Clone)] pub struct PeerLink;                              // Debug; bohio_client::Open (Error::Closed once the link ended); peer(), is_up(), offers(wait) -> Result<Vec<String>, bohio_client::Error> (the peer's `link/1` offers now)

pub trait Keys: Send + Sync {
    fn is_accepted(&self, peer: &PeerId) -> bool;                  // the proof, every stream decision and the link's check every `[link] key_recheck`
    fn stranger(&self, peer: &PeerId, key: &KeyMaterial, source: Option<SocketAddr>) {}   // a proven key that was refused; default ignores
    fn paired(&self, peer: &PeerId, key: &KeyMaterial) -> Result<(), KeysError> {}   // a key that paired by the armed PIN: record it as accepted, holding nothing; the default errors, so such keys pair nobody (`MemoryKeys` accepts it, `LayeredPeers` writes `[peer.<id>]`)
}
pub struct KeysError;                                              // KeysError::new(reason)
pub trait Grants: Send + Sync {
    fn grant(&self, peer: &PeerId) -> Result<Grant, GrantsError>;  // asked at every open, every recheck and every `bohio/1` call; an error refuses
}
pub struct GrantsError;                                            // GrantsError::new(reason); Display is the reason
pub struct MemoryKeys;                                             // new(), accept(PeerId), remove(&PeerId) -> bool; FromIterator<PeerId>
pub struct MemoryGrants;                                           // new(), set(PeerId, Grant), remove(&PeerId) -> bool; FromIterator<(PeerId, Grant)>; no entry: Grant::none()

pub trait NodeEvents: Send + Sync { fn event(&self, event: &NodeEvent); }   // runs on the link's thread: return quickly
#[non_exhaustive] pub enum NodeEvent { LinkUp { peer, side }, LinkDown { peer }, Opened { peer, protocol }, Refused { peer, protocol }, Revoked { peer, protocol }, Dialing { peer, endpoint }, DialFailed { peer, endpoint, reason, retry_in }, Power { peer, source, action, outcome }, Media { peer, source, op, slot, outcome }, Vscode { peer, op, commit, outcome }, CertificateRenewed { endpoint, hash }, Kept { peer, direction, spec, state }, Paired { peer }, PairingRefused { source, attempts, reason }, Stranger { peer, source }, Forwarded { peer, kind, target, outcome }, Gui { peer, session, change: GuiChange }, Session { peer, session: String, change: SessionChange } }   // an id, a protocol, an address: never a key, PIN or request; SessionChange { Started, Attached, Detached, Ended { reason } }
pub struct LogEvents;                                              // the default: log lines

pub mod pair;   // Armed { pin(), lifetime(), wait(up_to) -> Option<PairEnd>, withdraw() } (Debug hides the PIN); #[non_exhaustive] PairEnd { Paired(PeerId), Expired, UsedUp, Replaced, Withdrawn, Failed(String) }
// PairingConfig { timeout, max_attempts, attempt_delay, attempt_delay_max, pin_length, pending, pending_per_source, ipv6_prefix, exchange_timeout } is `[pairing]`; ClientConfig { reply_timeout, transfer_timeout, gui_timeout, input_chunk, read_size, input_queue, probe_timeout, links_wait, parallel_streams, parallel_links, parallel_range, profile: Option<String> } is `[client]` (`transfer()` is `None` for `0`); one PIN at a time, in memory; a connection's first message `cabuya::pairing::MARKER` makes it a pairing (else a proof)

pub const PROTOCOLS: [(&str, &[Permission]); 21];                  // each protocol with the permissions of which a peer needs one to open it: `bohio-connect/1` and `tcp/1` need `forward.connect`, `bohio-listen/1` and `bohio-accept/1` `forward.listen`,
                                                                   // `bohio-gui/1` `gui.view` or `gui.input`, `bohio-attach/1` `session`, `bohio-power/1` `power`, `bohio-media/1` `media`, `bohio-vscode/1` `vscode`, `bohio-git/1` `git`; `bohio/1` opens for `info`, `fs.read`, `fs.write` or `session`
pub struct NodePeers;                                              // cabuya::peers::PeerStore over `Keys` and `Grants`: NodePeers::new(keys, grants); an accepted key may open each protocol its grant holds a permission for, which is what `link/1` offers it
pub fn offered(grant: &Grant) -> Vec<&'static str>;                       // the PROTOCOLS tokens `grant` holds a permission for: what a node offers that peer
pub fn admission(grants: Arc<dyn Grants>, protocol: &'static str) -> cabuya::link::Admission;   // asks `grants` afresh each call
pub fn covers(grant: &Grant, protocol: &str, metadata: &[u8]) -> bool;   // the grant still covers what the open asked for
pub fn grant_of(grants: &dyn Grants, peer: &str) -> Result<Grant, GrantsError>;

pub struct Data;                                                   // Data::new(dir): dir(), identity_path(), identity(), store() (the waiting list), with_waiting(&WaitingConfig) (`[waiting]` bounds for it)
pub struct LayeredPeers;                                           // Keys + Grants over config layers read again at every question: LayeredPeers::new(files: Vec<PathBuf>, &Data) -> Result<Self, PeerError>; a stranger is recorded as waiting in the Data directory
pub fn list(files: &[PathBuf], data: &Data) -> Result<Listing, PeerError>;   // Listing { accepted: Vec<Accepted{id, grant, endpoint}>, waiting: Vec<Waiting{id, source}> }
pub fn approve(files: &[PathBuf], create: Option<&Path>, data: &Data, id: &PeerId, grant: Option<&Grant>, endpoint: Option<&str>) -> Result<Approved, PeerError>;   // Approved { file, made, dropped }: `dropped` is what the old grant held and the new one lacks (`allow: exec`, `fs_roots: /srv`), empty when nothing
// `approve_adding` (same arguments) merges `grant` into the table's instead of replacing it (`Grant::merged_with`; `Grant::lost_to` names what a replace takes away); `dropped` is then empty
pub fn revoke(files: &[PathBuf], data: &Data, id: &PeerId) -> Result<Revoked, PeerError>;   // Revoked { files, unwritable, key }; NoSuchPeer when nothing was removed and no layer holds it
#[non_exhaustive] pub enum PeerError { Identity(String), Store(String), Config(ConfigError), Write(String), NoLayer, NoSuchPeer }
```

A `Node` is made from what its caller supplies and reads no file or environment variable: settings (`NodeConfig`), an identity, `Keys` and `Grants`. An app
keeps them wherever it likes (its own settings, a database record, memory) and implements the two traits over them; `bohio serve` implements them over files.
A connection proves itself first, within `[link] proof_timeout`, with an unproven peer held to one proof-sized message. A key that proves it holds the key it
presents and that `Keys::is_accepted` refuses is passed to `Keys::stranger` (with the connection's source address) and the connection ends: the peer sees only
that. An accepted peer's link is served by `cabuya::link::serve`: each stream's open is decided by `Keys` (`NodePeers`, accepted keys only) and then by
`admission` (the peer's `Grants` entry: it must hold a permission the protocol needs, `bohio/1` needs one of `info`, `fs.read`, `fs.write`, and `covers` must
hold: an exec's or a shell's explicit program is one the program list holds, a transfer's file lies under a root), and each running stream is decided again
every `[link] recheck`, so removing a key or a grant, or narrowing a program list or the roots under a running stream, closes the stream with a revoke whose
reason reaches the peer (a `Permission` failure). A `bohio/1` stream reads the grant again at every call. A `Grants` that cannot be read refuses. The link itself
checks that the key is still accepted every `[link] key_recheck` (`2 x recheck` unset) and, when it is not, closes each running stream with a revoke before it ends. The stream's engine then runs behind a `Relay` with the grant the peer has at that moment.

Either side opens streams on any link. `serve_channel` and `serve_listening` answer a link; `connect` and `connect_channel` dial one (`prove_out` with the
responder's key pinned to `expect`, so a path that leads elsewhere gets nothing, then served exactly as an answered link, `Side::Dialed`). Every link, whichever
side made it, runs `cabuya::link::serve_with` with a `bohio_client::connect::Opens` as the node's opener, so the node answers the peer's streams under the
peer's grants and `Node::peer(&id)` opens its own under the peer's grants for this node. Who dialed decides nothing: `Side` reaches neither `Keys` nor `Grants`, and
a link serves only a key whose `Keys` accept it, so a dialed key that proved itself and is not accepted ends the link after the proof (`NodeError::Stranger`,
`Keys::stranger`, `NodeEvent::Stranger`). A dialed link counts against `[link] max_links_per_peer`. Both sides dialing at once make two links; both serve.

`run_dial` is the keep-alive of a dialed link: after a failure it waits `retry_min`, then that times `retry_factor` per further failure up to `retry_max` (with `retry_jitter`),
and starts again from `retry_min` after a link that stayed up at least `retry_min`; it never dials while an up link to the peer exists, nor while `Keys` do not accept the
peer (asked again every `retry_min`, reported once as a `DialFailed`), so a peer revoked while the dialer runs is not reached again; the node's `[link] heartbeat`
(25 s, 3 misses by default, both sides) ends a link whose path went silent without closing. A peer that does not prove itself as the table's key is a `DialFailed`
(its reason, once per change); a peer that proves itself and then ends the link at once (it does not accept this node's key) is a failure too, with the same
backoff, and sees this node's key as waiting. `NodeEvent::DialFailed` and `Dialing` carry an id, an endpoint and a reason, never a key.

Roles are read from the link, not configured: a node offers a peer the tokens its `Grants` entry for that peer holds a permission for (`offered`), which is the
`offers` of the `link/1` document it answers on every link, so the document is what this node would serve that peer now, recomputed at each read; admission and
`covers` still decide every open and recheck. `PeerLink::offers(wait)` reads the peer's document and `LinkInfo::mine` is this node's side. A node that grants a peer
nothing offers nothing and still opens streams on it. Nothing is added to the wire.

`LayeredPeers` is the command's pair: `[peer.<id>]` of the layer files (what accepts a key and what it may do) and, in the data directory, the waiting list
(`peers/waiting/`). A layer that cannot be read or parsed refuses everything, logged once per distinct error.
`approve` writes the peer's table with `toml_edit`, keeping every other byte of the file (comments, layout): into the layer that already holds the table (an
error when it cannot be written), else the last of `files` this account can write, else `create` (made with its parents, readable by its owner alone); it removes
the id's waiting entry and never changes an existing table unless a grant is given. `revoke` removes the table from every layer that holds it and its waiting entry,
and names (in `Revoked::unwritable`) a layer it cannot write: the key stays accepted there. A running stream ends at the next re-check. A file is replaced
atomically through a temporary sibling, keeping its mode on Unix and taking its directory's inherited access list on Windows; two commands run at the same
instant can lose one change. `LayeredPeers::paired` (`Keys::paired`) is how a node records a peer that paired: it calls `approve` (no grant), which writes a `[peer.<id>]` table (`LayeredPeers::with_create` names the file to make). The joiner does the
same with the host's key, so it trusts the host through its own `[peer.<host>]` table.
## Listeners (`bohio::listen`)

```rust
pub fn bind(config: &ListenConfig, settings: &Settings, store: Option<&CertificateStore>) -> Result<cabuya::address::Listener, NodeError>;   // `Listener::address()` is the address as bound (port 0 becomes the port chosen), `certificate_hash()` the `sha256:...` of the WebTransport certificate now presented, for `--cert-hash`; `accept(wait)` gives an `Arrival` (`source()`, `program()`, `open()`: the carrier's handshake, on the connection's own thread)
pub struct CertificateStore;   // new(dir).with_events(events): keeps the WebTransport certificate a host makes, so a restart serves the same hash; a renewal, when half its validity has passed, is `NodeEvent::CertificateRenewed { endpoint, hash }`. Without a store each start makes another
```

Each scheme yields an unproven channel that holds a peer to one proof-sized message until the proof raises it;
`max_frame + 5` (plus the seal) is the bound the proof sets, which every carrier takes (a stream channel and a WebSocket's `Limits::max_message` both
follow `set_max_message`). `ws://` is served without TLS beyond loopback too: the proof seals everything after it. `wss://` and `webtransport://` add TLS without trusting
it: no client certificate is asked for, the proof says who the peer is. A `webtransport://` listener prints `certificate sha256:... for <endpoint>`
after `listening`. A serial host opens its port, proves the peer, serves the link and opens the
port again; a client whose first message arrives before the host reopened it (a second `remote` right behind the first) is dropped and must try
again. `serve --stdio` binds none of the `[[listen]]` entries.
## Local control (`bohio::local`, `[control]`)

```rust
pub struct Local;                                                  // Debug; the bound endpoint: Local::bind(&ControlConfig, &PeerId, &Settings) -> Result<Self, NodeError>, endpoint() -> &Address
impl Node {
    pub fn serve_local(&self, local: &Local, stop: &AtomicBool) -> io::Result<()>;   // accepts local clients until `stop`; a client that is not this user is closed unread unless the operator set socket_mode, socket_group or security_descriptor
    pub fn serve_local_channel<C: Channel>(&self, channel: &C, stop: Option<&AtomicBool>);   // one client on an unproven, framed channel, unsealed
}
#[non_exhaustive] pub enum Server { ThisAccount, Any }           // who a client accepts as the endpoint's server; Server::for_control(&ControlConfig): Any when it sets socket_mode, socket_group or security_descriptor
pub const ANOTHER_ACCOUNT: &str;                                   // the Error::Link text of an endpoint another account serves
pub struct LocalLink;                                              // Debug; Drop ends it. LocalLink::connect(&Address, &Settings) -> Result<Self, Error> (Server::ThisAccount); connect_to(&Address, &Settings, Server); pair(lifetime: Option<Duration>) -> Result<bohio::local::Pairing, Error> (pin(), lifetime(), wait(self) -> Result<PairReply, Error>; dropping it withdraws the PIN); links(wait: Duration) -> Result<bohio_proto::local::LinksReply, Error>
pub struct Via;                                                    // Debug; bohio_client::Open. Via::connect(&Address, &PeerId, &Settings) -> Result<Self, Error>; connect_to(&Address, &PeerId, &Settings, Server); links(wait)
pub fn since(entry: &LinkEntry) -> SystemTime;
pub struct ControlConfig { pub enabled: Option<bool> /*true*/, pub endpoint: Option<String>, pub socket_mode: Option<Mode> /*"0o600"*/, pub socket_group: Option<String>, pub security_descriptor: Option<String> }   // `[control]`; endpoint_for(&PeerId) is `pipe://bohio-` and the first 16 hex digits of the id
```

The node serves `bohio-via/1`, `bohio-links/1`, `bohio-providers/1` (the libraries `[providers] paths` loaded, one `ProvidersReply`; `bohio providers`) and `bohio-pair/1` (CDDL in `docs/protocol.md`, types in `bohio_proto::local`) on this endpoint only, never on a peer's link. `bohio-via/1`
opens the named protocol on the node's oldest up link to the peer (`Node::peer`) and passes messages both ways; the peer's refusal or revoke closes the local stream with the
same reason and text (`bohio_client::connect::Opened::end`, `Relay::end`); no link is `refused` with "no link to that peer". The endpoint holds what every peer grants this node:
it is as sensitive as the key file, and the same-user check is defence in depth, not a replacement for the socket's own access. `bohio serve` binds it unless `[control] enabled = false`
and prints `control <endpoint>`; a bind failure is logged and the node serves without it. The endpoint is not sealed, so a client checks the other way too: `LocalLink::connect`
and `Via::connect` refuse a `pipe://` endpoint the system does not report as served by this account (`Error::Link(ANOTHER_ACCOUNT)`, before anything is sent), since
another account could bind the name first; `remote --via`, `links` and `pair` say so, and `pair` does not fall back to serving alone.
`bohio::limit`: `Slots::new(limit)`, `Slots::acquire() -> Option<Permit<'_>>`, `Slots::with_share(limit, per_key)` and `acquire_for(key)` (at most `per_key` permits for one key, a peer), `in_use()`, `limit()`; a `Permit` frees its slot
when dropped. One `Slots` is shared by every stream that counts against a bound.

## Model Context Protocol server (`bohio::mcp`)

The agent tools of `bohio_client::tools` over MCP, for any reader and writer (no `cli` feature). `bohio mcp` resolves each `--host` as `remote` does and passes standard input and output.

```rust
pub struct Host { pub name: String /*letters, digits, `_`, `.`, `-`: what a call's `host` argument says*/, pub dial: Dialer, pub settings: bohio_client::tools::Settings }
pub type Dialer = Box<dyn Fn() -> Result<Arc<dyn Open>, String> + Send + Sync>;   // makes a host's link: at its first use, and once more when a stream cannot be opened on a lost one
pub struct Options { pub max_calls: usize /*8; one more is `busy`*/, pub gui: bool /*false: the desktop tools are neither listed nor callable*/ }   // Default
pub fn serve(hosts: Vec<Host>, options: &Options, input: impl BufRead, output: impl Write + Send + 'static) -> Result<(), String>;   // until `input` ends, then cancels what runs; Err: no host, or a name twice
```

Newline-delimited JSON-RPC 2.0, `tools` only; revisions `2025-11-25`, `2025-06-18`, `2025-03-26`, `2024-11-05`. One link to each host, made on first use and once more after a loss; a call runs on a thread of its own and `notifications/cancelled` ends it. A tool result is JSON text plus `structuredContent` (and `image` blocks); a refusal is `isError: true` with `code: message`. `host` is a tool argument, required with more than one host; `put`, `get` and `forward_remote` are unavailable until `Settings` names `local_roots` and `forward_local_targets`. `docs/agent-tools.md` and `docs/embedding.md` have the tools and an embedding.

## Git repositories (`bohio::git`)

```rust
pub fn serve(channel: Arc<dyn Channel>, metadata: &[u8], context: &exec::Context<'_>) -> Result<Exit, ErrorBody>;   // one `bohio-git/1` stream: see `bohio_proto::git`
```

The path is checked against `[peer.<id>.git]` as text, then link by link (`place`), and must itself be a repository; a push to a free path
runs `git init --bare`. Then `exec::serve` runs `git upload-pack --strict` or `git receive-pack` under a grant of its own (that one
program, `GIT_PROTOCOL`, the `native` source: an exec source may be another machine). `[execution]`'s limits and `enabled` apply.

## VS Code server (`bohio::vscode`)

```rust
pub struct Servers;                                                // Default, Debug; new(): the VS Code servers a node started, until it stops: a server's process tree ends when the node does
pub struct Context<'a> { pub grant: &'a Grant, pub config: &'a VscodeConfig, pub pump: &'a cabuya::forward::Options, pub servers: &'a Servers, pub path: &'a OsStr /*the node's PATH, where `curl` and `tar` are found*/, pub peer: PeerId, pub events: &'a dyn NodeEvents }   // Copy
pub fn serve(stream: &dyn LinkStream, metadata: &[u8], context: &Context<'_>);   // one `bohio-vscode/1` stream: see `bohio_proto::vscode`; does not close it
```

The node's own `serve` of a `bohio-vscode/1` stream, on the stream itself (no relay), as a forward's. Order of checks: the request is read and its words are plain (`Request::validate`; the stream is refused with the reason otherwise), `[vscode] enabled` (`unsupported`), the grant holds `vscode` (`denied`), `[vscode] root` (`unsupported` when an embedded node has none), then the operation. A failed `prepare` or `start` gets one error frame; a `connect` that cannot reach the server ends the stream refused (`the server is not started`, `the server is not running`). `NodeEvent::Vscode { peer, op, commit, outcome }` says who did what (never an address or a token).

- **The permission is as wide as `exec` with no program list**: the host runs the program a downloaded or uploaded archive holds, as the node's account, and the peer names where it is downloaded from. A peer limited to a program list that holds `vscode` is not limited.
- `prepare` downloads with `[vscode] curl` (`--connect-timeout`, `--retry`, `--proto =http,https`; Microsoft's update service by default for `vscode`, no default for `vscodium`) unless `offline`; a failed download answers `upload`, and the SHA-256 in the request is checked before anything is unpacked. `[vscode] tar` lists the archive (a member that is absolute or climbs out is refused), unpacks it with its top folder dropped into `.partial-*` beside the install folder, requires `product.json` and renames it into `<root>/<flavour>-<quality>-<platform>-<arch>/<commit>`: a folder that exists is a complete one. One install or start runs at a time.
- `start` needs `accept_license`, finds the server this node already runs for that commit (its `/version` must answer the commit) or runs `bin/<serverApplicationName>` (`product.json`; `.cmd` through `cmd` on Windows) with `--start-server --host 127.0.0.1 --port 0 --connection-token-file F --accept-server-license-terms --enable-remote-auto-shutdown --telemetry-level off`, in a tree of its own (`platform::spawn`) that the node ends when it stops; it reads the port from the line `Extension host agent listening on PORT` of the server's output (kept in `bohio-server.log` beside it). The token (24 random bytes as hex) is a file only its user reads (mode 0600 on Unix). More than `[vscode] max_servers` running is `busy`; a server that ended is not counted.
- `connect` pipes the stream to the server's port with `cabuya::forward::pump_with` under `[forward]`'s options; a revoked grant ends it at the next `[link] recheck`.

## Leading to machines (`bohio::gateway`)

```rust
pub trait Gateway: Send + Sync {
    fn machines(&self, peer: &PeerId) -> Result<Vec<Machine>, String>;   // at once, from what is known; never one that was not offered
    fn offers(&self, peer: &PeerId, id: &str) -> Result<(), NoWay>;      // at once; asked at the open and every `[link] recheck`
    fn way(&self, peer: &PeerId, id: &str) -> Result<Way, NoWay>;        // may take the time reaching it takes
    fn stands(&self, peer: &PeerId, id: &str, way: &Way) -> Result<(), NoWay>;   // asked again and again while the link is open; the default is `offers`; `Moved` when `way` leads elsewhere now
    fn changed(&self, seen: u64, limit: Duration) -> u64;                // waits for news past the state `seen`; the default only waits
}
#[non_exhaustive] pub enum Way { Far { address: Box<Address>, opening: Option<Box<Opening>>, node: PeerId }, Here(Arc<Node>) }   // `Way::far(address, node)` opens no device and starts no program; `Way::far_by(address, opening, node)` as the opening says
pub struct Configured;   // a `Gateway` over `config::Machines` (`[machine.<id>]`): `new(&Machines) -> Result<Self, (String, String)>`, `with_files(Vec<PathBuf>)` reads the layers again at every question; an endpoint's name is looked up at each open
#[non_exhaustive] pub enum NoWay { Unknown, Gone, Withdrawn, Moved, Away(String) }
pub struct MadeFor { pub by: PeerId, pub kind: Option<String>, pub os: Option<String>, pub arch: Option<String> }   // NodeConfig::made_for
pub use bohio_proto::gateway::{Machine, Reach, Why};
impl Node { pub fn with_gateway(self, gateway: Arc<dyn Gateway>) -> Self; }
```

A peer holding `machines` lists what `machines` answers for it and opens one. `Far` is dialed within `[gateway] dial_timeout` and its messages are carried unread;
`Here` serves the peer in this process, and no other key. `Unknown` and `Gone` are the same answer to an open. `offers` answering `Withdrawn`, `Gone` or `Unknown` ends a running link,
`Away` does not. A panic in these is that request's `internal`, and ends a link it was asked about. Without a gateway both protocols are `unsupported`.

### Machines changed by peers (`bohio::gateway::change`)

```rust
fn keeper(&self) -> Option<&dyn Keeper>;   // of `Gateway`; the default is None: `bohio-machine-change/1` is `unsupported`
pub trait Keeper: Send + Sync {
    fn may(&self, peer: &PeerId, machine: Option<&str>, act: &str) -> Result<bool, NoWay>;   // asked before anything else; `act` is a right of `rights`
    fn kept(&self, machine: &str) -> Result<Settings, No>;                                   // credentials as they are kept
    fn change(&self, peer: &PeerId, machine: &str, change: Edit) -> Result<Option<String>, No>;   // to the state `change.revision`, else `No::Changed`
    fn kinds, add, remove, attempt, access, grant                                            // `No::Unsupported` by default
}
pub struct Described { pub name: String, pub schema: Value }   // `x-sensitive` marks a credential, `x-destination` what decides where it is sent
```

The node hides each credential from the peer, puts back those it left alone, asks for them again when a destination changed, and checks values by the
schema: a `Keeper` gets whole values. Name the rights a peer holds in its rows' `acts`.

### Grant roles (`bohio::gateway::rights`)

```rust
#[non_exhaustive] pub enum Role { Viewer, Operator, Admin, Owner }   // Ord, ALL, name() "viewer" "operator" "admin" "owner", from_name; each holds what the one before it does
pub struct Roles;     // Default; least(self, act: Permission, role: Option<Role>) -> Self; rights(&self) -> &RightsSchema; allowed(&self, acl: &Acl, person: &Person) -> Result<Allowed, AclError>
pub struct Allowed;   // Default (nothing); holds(&str) -> bool, allows(Permission) -> bool, acts() -> Vec<String> (for Machine::acts), grant(&self, limits: &Grant) -> Grant (for a made node)
pub fn list() -> Acl; // Windows' order, nobody on it.  Re-exported from `coqui-access-acl`: Acl, AclError, Child, Effect, Entry, Inherit, Mode, Principal, and `Subject`
pub fn inherited(outer: &Acl, child: Child, own: &Acl, creator: Option<&Subject>) -> Acl;   // for groups in groups; use it, not `Acl::inherited_by`, which can put an allow before a deny
pub const SEE: &str = "machine.see";  CHANGE_MACHINE = "machine.change";  CHANGE_MACHINES = "machines.change";  CHANGE_ACCESS = "access.change";
```

An entry allows or denies a person or a group some rights: a role, a permission by its name (a node's own `admin` is `node.admin`), or one of the four constants. By default a
viewer has `info`, `gui.view`, `gui.sound` and `machine.see`; an operator every permission but `node.admin`, which no role has; an admin also `machine.change`; an owner also `machines.change` and
`access.change`. `Roles::least` says which role is the least that holds a permission, where an application wants it otherwise (a viewer that reads files). A deny wins over an allow of the same list wherever it stands, and an entry of the machine's own over an inherited one. What no entry names is not allowed. `grant` never holds a permission `limits` does not.
