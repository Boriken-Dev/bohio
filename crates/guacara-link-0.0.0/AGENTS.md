# `guacara-link` — API header

Header-file-style reference for the `guacara-link` crate: every public item with its signature, contract and gotchas, so
the crate can be used without reading its source. It ships inside the package and is self-contained. Development
documentation lives with the source at <https://github.com/Boriken-Dev/guacara>.

Cargo features, none by default: `web` (`ws`, `wss`, `webtransport`), `serial` (a serial line). TCP, pipes and sockets are always there.
For `wasm32-unknown-unknown` there are `Asks`, `Asking`, `Carrier`, `Error`, `PeerId`, `Protocol` and the limits alone. MSRV 1.89, edition 2024. Depends on `guacara-api`, `batey` (feature `place`), `cabuya` (features `sealed`, `places`, `tcp`, `pipe`), `coqui-transport`,
`coqui-transport-pipe`, `coqui-peer`, `anycfg`, `tracing` and `zeroize`. The crate forbids `unsafe`; its one public module is `door`. Every call
blocks its thread.

A program is known by its key and shown by its name. The name helps a person tell programs apart and protects nothing: any program
of the same user can read the key's file and ask as that program.

```rust
pub struct Identity;                                                  // Clone; Debug prints the id only
Identity::generate() -> Result<Identity, Error>
Identity::default_path() -> Result<PathBuf, Error>                    // <user configuration directory>/guacara/identity.pem
Identity::program_path() -> Result<PathBuf, Error>                    // .../guacara/programs/<name of the program's file>.pem
Identity::open_or_create(&Path) -> Result<Identity, Error>            // Unix: 0600, and 0700 for a directory it makes
Identity::kept_in(&impl Storage, name: &str) -> Result<Identity, Error>   // coqui_peer::storage: a program that keeps its own records
Identity::peer_id(&self) -> PeerId
pub use coqui_peer::PeerId;                                           // Display and FromStr: sha256:<hex>

pub struct Route;                                                     // Clone, Eq; From<impl Into<String>>: where a machine is
Route::new(address: impl Into<String>) -> Route                       // read when used; see "Addresses"
Route::certificate(self, hash: Option<String>) -> Route               // sha256:<hex> that wss or webtransport must find; None: the system's authorities
Route::address(&self) -> &str
Route::check(&self) -> Result<(), Error>                              // Address: not one this build can use; opens nothing
pub struct Listening { pub certificate: Option<(PathBuf, PathBuf)> /* PEM: chain, key */, pub made: Option<PathBuf> /* the one webtransport made */,
                       pub origins: Vec<String> /* browser origins let in over ws, wss, webtransport; "*" any; default none */,
                       pub links: usize /* MAX_LINKS */, pub links_of_a_peer: usize /* MAX_LINKS_OF_A_PEER */ }   // Default
pub struct Listener;                                                  // Display as at(); listens until dropped
Listener::bind(address: &str, &Listening) -> Result<Listener, Error>  // Address, Listen; port 0: one the system picks
Listener::at(&self) -> String                                         // with the port it got, as Route takes it
Listener::socket(&self) -> Option<SocketAddr>                         // over TCP only
Listener::certificate(&self) -> Option<String>                        // the hash to give the other machine, over webtransport

pub struct Shown<'a> { pub pin: &'a str, pub seconds: u64, pub wrong: u32 /* PINs a wrong guess spent before it */ }   // non_exhaustive; Debug hides the PIN
pub fn pair_answer(&Listener, &Identity, stop: &Arc<AtomicBool>, show: impl FnMut(Shown<'_>)) -> Result<PeerId, Error>
pub fn pair_join(impl Into<Route>, &Identity, pin: &str) -> Result<PeerId, Error>
pub fn pair_answer_over(&mpsc::Receiver<(Wire, Option<SocketAddr>)>, &Identity, stop: &Arc<AtomicBool>, show: impl FnMut(Shown<'_>)) -> Result<PeerId, Error>
                                                                      // over connections the caller takes and hands in, with where each came
                                                                      // from; ends when the sender is dropped
pub fn pair_join_over(Wire, &Identity, pin: &str) -> Result<PeerId, Error>

pub enum Protocol { SshAgent /* "ssh-agent/1" */, Secrets /* "guacara-secrets/1" */ }   // non_exhaustive; Display
Protocol::ALL; Protocol::name(self) -> &'static str
pub struct Asking { pub list: Option<Listing>, pub look: Option<Looking>, pub read: Option<Reading>,
                    pub write: Option<Writing>, pub remove: Option<Removing>, pub vaults: Option<Vaulting>,
                    pub hold: Option<Holding>, pub watch: Option<Watching> }   // non_exhaustive, Default; exactly one is there
Asking::{list(Listing), look(Looking), read(Reading), write(Writing), remove(Removing), vaults(Vaulting), hold(Holding), watch(Watching)} -> Asking   // each empties `caller`, and keeps its `through`
    .is_one(&self) -> bool                                           // asks exactly one thing
    .came_through(&self) -> Result<Vec<PeerId>, Error>               // Refused: no id

pub struct Link;                                                      // Debug; closes on drop
Link::dial(impl Into<Route>, &Identity, peer: PeerId) -> Result<Link, Error>   // takes that peer's key only
Link::knock(&door::PipeName, &Identity, peer: impl Into<Option<PeerId>>) -> Result<Link, Error>  // at a door of this computer;
                                                                      // None: whoever has the door, which the system says is this user's
Link::peer(&self) -> PeerId                                           // the key the other end proved
Link::over(Wire, &Identity, peer: PeerId) -> Result<Link, Error>
Link::is_up(&self) -> bool
pub trait Asks {                                                      // Link and Carrier are; object safe
    fn request(&self, Protocol, &[u8], within: Option<Duration>) -> Result<Zeroizing<Vec<u8>>, Error>;
    fn list(Listing), look(Looking), read(Reading), vaults(Vaulting)  // (&self, .., within: Option<Duration>) -> Result<Listed | Looked | Read | Vaulted, Error>
    fn write(Writing), remove(Removing)                               // -> Result<Written, Error>; may be done though the link ended
    fn hold(Holding), watch(Watching)                                 // -> Result<Held | Watched, Error>; a watch waits WATCHED_AT_ONCE (25 s) at most
}
pub struct Carrier<'a> { pub host: &'a dyn Host, pub address: &'a str, pub peer: PeerId, pub certificate: Option<&'a str> }
                                                                      // Asks through Host::carry, where nothing here can connect
pub struct Dialer;                                                    // Debug; one link, made at the first question and again when it ended
Dialer::new(dial: impl Fn() -> Result<Link, Error> + Send + Sync + 'static) -> Dialer
Dialer::to(impl Into<Route>, peer: PeerId, identity: Option<PathBuf>) -> Dialer
Dialer::at_door(chosen: Option<String>, peer: Option<PeerId>, identity: Option<PathBuf>) -> Dialer   // door::shared(chosen), looked up
                                                                      // for each link; identity None: Identity::program_path
Dialer::ask(&self, impl Fn(&Link) -> Result<T, Error>) -> Result<T, Error>     // may run the closure twice
Dialer::ask_once(&self, impl FnOnce(&Link) -> Result<T, Error>) -> Result<T, Error>   // for what must not be done twice

pub trait Serving: Send + Sync {
    fn admits(&self, &PeerId) -> bool;
    fn knows(&self, &PeerId) -> bool { self.admits(..) }              // whether the person decided about it: at a door others have few links
    fn most_through(&self) -> usize { MOST_THROUGH }                  // the most machines and programs a request may have come through before the one that asks
    fn grants(&self, &PeerId, Protocol) -> bool;
    fn ssh_agent(&self, &PeerId, request: &[u8]) -> Vec<u8>;
    fn secrets(&self, &PeerId, Asking) -> Option<Value>;              // Listed, Looked, Read, Written, Vaulted, Held or Watched as a value; None: no answer
}
pub fn serve(&Listener, &Identity, &Arc<dyn Serving>, stop: &AtomicBool)
pub fn serve_door(&door::Listener, &Identity, serving: &(dyn Fn(Option<u32>) -> Arc<dyn Serving> + Sync), stop: &AtomicBool)
                                                              // blocks, as `serve`; one `Serving` for each process that knocks
pub fn serve_link(Wire, source: Option<SocketAddr>, &Identity, &Arc<dyn Serving>, stop: &AtomicBool) -> Result<(), Error>
pub type Wire = Box<dyn coqui_transport::Channel>;
pub fn pipe() -> Result<(Wire, Wire), Error>

pub const EXTENSION_ORIGIN: &str;                                     // Guácara's extension in Chrome, Edge and Chromium
pub const MAX_REQUEST = 256 KiB; MAX_ANSWER = 1 MiB; MAX_STREAMS = 8; MAX_LINKS = 32; MAX_LINKS_OF_A_PEER = 4; MOST_THROUGH = 3; ANSWER_WITHIN = 150 s;
pub const MAX_UNPROVEN = 16; MAX_UNPROVEN_OF_A_SOURCE = 4; MAX_PINS = 3;
pub const MAX_LINKS_OF_A_PROGRAM = 16; MAX_STRANGERS = 8; MAX_STRANGERS_OF_A_PROCESS = 2; IDLE_AT_A_DOOR = 60 s;   // at a door
#[non_exhaustive] pub enum Error { Identity { why }, Address { why }, Listen { why }, Unreachable { why }, NotProven { why }, Refused { why }, TimedOut,
                                   Message { why }, Pairing { why } }   // Clone, Eq; never a secret, a key or a PIN
```

- **Addresses**: `HOST:PORT` or `tcp://HOST:PORT`; `pipe://NAME`, `pipe:///PATH` and `unix:PATH` on this computer; with `web`,
  `ws://HOST/PATH`, `wss://HOST/PATH` and `webtransport://HOST:PORT`; with `serial`, `serial://PORT?baud=115200`, a line with one other
  end: `Listener` opens it, answers one link at a time and opens it again. `wss` listens with a certificate given in `Listening`; `webtransport` makes one without it and keeps it in `Listening::made`, or makes another at every start, whose
  hash `Listener::certificate` tells. A page or an extension of a browser is let in only from an origin in `Listening::origins`. Whatever carries a link, both keys are proven inside it: a
  carrier's certificate says nothing of who the peer is.
- **On the wire**: over TCP and pipes, messages under a `u32` big-endian length; over the others, the carrier's own messages. Then a Noise handshake that proves both keys, then named
  streams. Each request is a stream of its own opened under the protocol's name: one message, one answer. An answer of
  `guacara-secrets/1` is the `Listed`, `Looked`, `Read`, `Written`, `Vaulted`, `Held` or `Watched` asked for, in Guatiao's wire format; an `Asking` with no part
  this build knows is answered refused by `guacara::peers`. An item there is named `<instance>/<item>`.
- **A door** (`guacara_link::door`) is a named pipe (Windows) or a socket (elsewhere) that only this user can open, for the
  programs of one computer:

  ```rust
  pub use batey::place::{Error as DoorError, Listener, PipeName, Stream, is_ours, knock, listen, named};
  door::name(purpose: &str) -> Result<PipeName, DoorError>      // this user's own for that purpose: guacara-<purpose>-<user>
  door::named(text: &str) -> Result<PipeName, DoorError>        // "pipe://NAME", or "pipe:///PATH" where there are sockets
  door::shared(chosen: Option<&str>) -> Result<PipeName, DoorError>   // where vaults are shared here: chosen, else the variable
                                                                // GUACARA_SOCK (door::VARIABLE), else name("programs")
  door::listen(&PipeName) -> Result<Listener, DoorError>
  door::knock(&PipeName) -> Result<Stream, DoorError>           // a connection, once the system says it is this user's
  door::is_ours(&Stream) -> bool                                // not being told counts as no
  pub enum DoorError { NotRunning, NotOurs, Taken, NoPlace { variable: Option<String>, why: String }, Failed(String) }   // non_exhaustive
  ```

  `door::shared` never goes on: a text that names no door, or a door where nobody answers, is the answer. Only programs that ask
  read the variable; where the desktop app listens is in its settings.

  Both ends look who the system says is at the other: nothing is sent to another user's program, nor answered. It says
  nothing of which program it is; that is the proven key, as over TCP.
  No program keeps another out: a link nothing runs on ends after `IDLE_AT_A_DOOR`, or at once when another needs its place,
  so whoever keeps a `Link` looks at `is_up` and knocks again. What proved nothing is counted for the process that knocked, as
  over TCP for its address, and so are links of keys that `Serving::knows` says no to.
- **Who asks is the proven key.** `peer` in `Serving` is never read from a message. `admits` is asked in the handshake,
  and `admits` and `grants` at every request and once a second while one runs: a no ends the request or the link.
- `pair_answer` pairs one machine. A PIN is good for one guess: after a wrong one `show` is called again with another
  and `Shown::wrong` counting, `MAX_PINS` in all, then `Error::Pairing` says that wrong PINs ended it and where the last
  came from. While whoever spent a PIN is still being answered, new connections are closed. It keeps nothing: the id it
  answers is the caller's to keep.
- **Before the proof** (`serve`, `pair_answer`, `pair_answer_over`): a connection holds one of `MAX_UNPROVEN` seats, of which one address (of
  IPv6 a /64) has `MAX_UNPROVEN_OF_A_SOURCE`, for 5 seconds (10 to pair). One more ends the oldest of its address, or,
  with every seat taken, the oldest of an address that holds the most. `MAX_LINKS` counts proven links only, so what
  proves nothing ends no peer's link; from the peer's own address, or from many, it can still keep one from connecting.
- A stranger may learn that something listens, and nothing else: its handshake fails, or its link ends unanswered.
- What a link carries is wiped where this crate holds it. The link's own buffers are not.
