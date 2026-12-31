# Embedding a node

`bohio serve` is one application of the `bohio` library. Another application can run the same node in its own process, with its settings, its key and its list of peers kept wherever it keeps the rest of its state: a database record, a section of its own configuration file, memory. Nothing here needs the `bohio` binary, a file Bohío chooses, or an environment variable: the library reads none of those.

A node is made from four things the application supplies:

| What | Type | Where it comes from |
| --- | --- | --- |
| Settings | `bohio::node::NodeConfig` | any section of the application's settings (serde, `deny_unknown_fields`), or `NodeConfig::default()` |
| Identity | `cabuya::auth::Identity` | the application's own store, as a PKCS#8 PEM |
| Who is a peer | an `Arc<dyn bohio::node::Keys>` | the application's list of accepted keys |
| What each peer may do | an `Arc<dyn bohio::node::Grants>` | the application's grants, as `bohio::policy::Grant` values |

## Settings and identity

`NodeConfig` holds the `[link]`, `[filesystem]`, `[execution]`, `[shell]` and `[pairing]` settings of [`bohio.cfg`](https://github.com/Boriken-Dev/bohio/blob/main/examples/bohio.cfg), each with its default, and `Node::new` checks their ranges. The key is a Noise identity by default; `coqui-peer-noise` reads and writes it as PEM, so it can live in the application's secret store:

```rust
let config: NodeConfig = toml::from_str(&section)?;
let identity: Identity = coqui_peer_noise::Identity::from_pkcs8_pem(&pem)?.into();
let node = Node::new(config, identity, keys, grants)?.with_path(host_path);
```

`with_path` is the `PATH` programs and shells are looked for on; a node starts with an empty one.

## Keys and grants

`Keys::is_accepted` answers who is a peer and `Grants::grant` what it may do. The node asks them at every proof, every stream's open, every `[link] recheck` of a running stream and every `bohio/1` call, so a change in the application's store applies to what is running without a restart. Answer quickly: they run on the link's threads.

```rust
impl Keys for Roster {
    fn is_accepted(&self, peer: &PeerId) -> bool { self.row(peer).is_some() }
}
```

```rust
impl Grants for Roster {
    fn grant(&self, peer: &PeerId) -> Result<Grant, GrantsError> {
        self.read(peer).map_err(|_| GrantsError::new("the roster cannot be read"))
    }
}
```

`Grant::none()` gives nothing and `Grant::allowing([Permission::Info, Permission::Exec]).with_programs(["git"])` builds one. A `Grants` error refuses the stream; a question `Keys` cannot answer should be `false`. `MemoryKeys` and `MemoryGrants` are in-memory versions for tests and small tools. `Keys::stranger` hears a key that proved itself and was refused (keep a bounded number, for an operator to approve), and `Keys::paired` records a key that paired by PIN, if the application offers pairing (`Node::with_pairing`, `Node::arm_pairing`).

## Sources

A node serves its terminal, desktop, power, media, programs and files from its **sources** (`bohio::access::Sources`), which `Node::new` builds
from `NodeConfig`'s `source` and `access` tables (today's node when they are empty: `native`). An application replaces or adds to
them: `Sources::unconfigured()` has none, `with_terminal`, `with_desktop`, `with_power`, `with_media`, `with_exec` and `with_files` add a source as a value
of the kind's trait, `register_library` registers a `guatiao::local_providers!` library so `[source.<name>]` can name its
providers, and `with_access(Capability, names)` says which serve each capability, the first the default. `Node::with_sources`
gives the node its sources (call it first), `Node::with_desktop(desktop)` is the shortcut that adds the application's own desktop
as the source `app` and makes it the default, `Node::sources()` reaches them for `Sources::reconfigure` (a source whose table did
not change keeps its instance; one that changed is built anew, the old one retired, and what runs on it ends `unavailable`), and
`Node::with_secrets(resolver)` says how a sensitive setting's `file:` or `credential:` reference is read (the `bohio`
command's own reader, `secret:` vaults included, is not library API): the
library reads no file and no environment variable, so a source whose settings hold a reference waits for it, and the resolver is
asked again at each opening (`[secrets] keep`). `[access] fs` and
`exec` are read when the node is built. [Sources and providers](providers.md) shows how to write one.

## Leading to other machines

`Node::with_gateway` takes a `Gateway`: which machines each peer has, whether it may open one now, and what is behind it. That is either
`Way::Far` (the endpoint and the id of a node elsewhere, which the peer then proves itself to end to end) or `Way::Here` (a `Node` the
application makes for a machine that runs no Bohío). Give a made node:

- the machine's sources ([Sources](#sources)), and nothing of this computer: `Node` serves its own files and programs unless the
  settings say otherwise;
- an identity kept for that machine, so a peer meets the same id after a restart;
- `Keys` and `Grants` that answer for the gateway's peers, who prove their own keys to it;
- `NodeConfig::made_for`, so that its `info` says who vouches for it, and names the machine's system instead of this host's.

Nobody's terminal on a made node is another's: a `console` there belongs to the stream that opened it and ends with it. The words of
your sources' errors go to the peer as they are, so leave out of them what only the owner of the credentials should read.

While a link is open `Gateway::stands` is asked whether it may stay. Override it when a machine can change what is behind it, and
answer `NoWay::Moved` for a way that leads elsewhere by now.

`gateway::Configured` is a `Gateway` over the `[machine.<id>]` tables of a configuration, as `bohio serve` uses it.

A node made for its own application is no stranger's: raise its `[link] max_opens_per_minute` (600), which many short commands or
small reads in a row reach, and end the node when nobody uses it, since each one keeps threads of its own.

Peers can change the machines too, where `Gateway::keeper` gives a `gateway::change::Keeper`: how one is reached, which there are, and who
may do what. `may` answers for each act; with an access list that is `Roles::allowed(..)?.holds(act)`. The node hides credentials, puts
back those a peer left alone and checks the values, all by the schema of the machine's kind, so mark each credential `sensitive` and
whatever decides where it is sent `destination`. Leave an act your application does elsewhere at its default, which is `unsupported`, and
name in a row's `acts` the rights that do something: a client shows buttons by them. Check in `change` and `add` that the peer has the
right in the group it names, where your rights come from groups. A value a peer typed may be a reference (`secret:…`, `file:…`): give
a node made from such values no `with_secrets` that reads more than that peer may use. `bohio_client::gateway::change` is the other side.

A peer needs `machines` on the gateway's node. Override `Gateway::changed` to tell news at once: by default the list is compared about
every second.

On the other side, `bohio_client::gateway::list` and `Watch` tell the machines, and `open` gives a `Connection` like any other. Keep
the id of its node (`Connection::host`) and hand it to the next `open`. When several gateways lead to one machine, or it has an
address of its own too, `bohio_client::routes` takes the preferred one, lets equals take turns, and goes on to the next.

## Listening and dialing

The node runs on the application's threads, until a stop flag is set. To answer, bind an endpoint and serve it:

```rust
let entry = ListenConfig { endpoint: "tcp://0.0.0.0:7620".into(), ..ListenConfig::default() };
let listener = bohio::listen::bind(&entry, &settings, None)?;
println!("listening on {}", listener.address());
scope.spawn(|| node.serve_listening(&listener, &stop));
```

To keep a link to a peer that this node reaches out to, as a host behind a firewall does, dial it; the peer must prove the id given before this node sends its own key, and the dialer waits and dials again whenever the link ends:

```rust
let dial = DialConfig::default();
scope.spawn(|| node.run_dial(&station, "wss://station.example:7622", &dial, &stop));
```

`Node::connect` dials an `Address` once, opened as an `Opening` says (`Settings::opening`), and `Node::serve_channel` and `Node::connect_channel` serve a channel the application opened itself. `serve_listening` and `serve_channel` bound the connections they take (`max_connections`, and `max_unproven_per_source` from the `source` a caller passes: a channel with none is counted against the first only); one past a bound is refused at once and the application closes the channel. A dial the application makes with `connect_channel` is its own choice and counts toward `max_links_per_peer` only.

## Controlling a peer

Every link a node holds, answered or dialed, can carry this node's own streams. `Node::peer` gives a `PeerLink`, which every `bohio-client` operation takes; what the peer grants this node decides what it may do:

```rust
let link = node.peer(&host).ok_or("no link to that host")?;
let info = Control::open(&link)?.info(Some(Duration::from_secs(5)))?;
```

`PeerLink::offers` reads what the peer offers this node now, and `Node::links` lists every link with its side and what this node offers each peer.

## Bohío's own files

An application may also keep its peers in files of Bohío's format and use the same loader as the command: `Layers::load` merges the files it is given (each must exist; tables merge by key, arrays and scalars replace), and `LayeredPeers` reads their `[peer.*]` tables again at every question:

```rust
let layered = Layers::load(&[system_file, user_file])?;
let peers = Arc::new(LayeredPeers::new(layered.files.clone(), &Data::new(state_dir))?);
let node = Node::new(layered.config.node(), identity, peers.clone(), peers)?;
```

`Layers::load` does not check who may change the files. Whoever may write a file the node reads decides who it accepts and what each may do, so either keep such files where only the application's account may write, or make the command's check:

```rust
let found = bohio::config::discover(&[])?;               // the system file, then the user's, as `bohio` reads them
let watch = found.guard(&environment)?;               // refuses a layer or data directory another account owns or may change
```

`discover(named)` reads the layers `named` names, or else the system file with the user's merged over it (`[service] user_layer = false` leaves the user's out), and answers a `Found`: the merged `Config`, the layers read, the layers to watch and the user file `peer approve` makes. `Found::guard` is what `bohio serve` applies before it binds: no layer, directory that holds one, data directory or identity file may be owned by another account, or changed (the data directory also read) by its group or by others, unless `[service] check_access` is `false`, which logs `non-default:` and goes on; a path another account owns is refused either way, unless `Found::trust` (the command's `--trust-owner` and `BOHIO_TRUST_OWNER`) or `[service] trusted_owners` names that account. It answers the layers `LayeredPeers` should read. The pieces are in `bohio::ownership` (`check`, `layer_problems`, `decide`, `may_appear`) for an application that guards its own files.

## An MCP server

An application that hosts an agent serves the same Model Context Protocol surface `bohio mcp` does (the tools of `bohio_client::tools`, newline-delimited JSON-RPC 2.0 over any reader and writer), with no `cli` feature and no child process. It names the hosts the agent may use, each with the function that makes its link and the tools' settings, and gives the server the client's streams:

```rust
use bohio::mcp::{Host, Options, serve};

let hosts = vec![Host {
    name: "lab".into(),
    dial: Box::new(move || Ok(Arc::new(node.peer(&lab).ok_or("no link to lab")?) as Arc<dyn Open>)),
    settings: Settings::default(),
}];
serve(hosts, &Options::default().with_max_calls(4), reader, writer)?;   // returns when `reader` ends
```

The link is made the first time a call needs it, and once more when a stream cannot be opened on a lost one. `Options::with_gui(true)` lists the desktop tools (the screen is untrusted input to the agent, and `gui.input` is the desktop user's whole authority). A call runs on a thread of its own; `notifications/cancelled` ends it, and one beyond `max_calls` (default 8) is answered `busy`. When `reader` ends the server cancels what runs, waits for it and returns. The command resolves a host spec to a link as `bohio remote` does; an application decides that for itself.

## Events

`NodeEvents` hears links coming up and down, streams opened, refused and revoked, dial attempts and failures, pairings and strangers; each event names a peer id, a protocol or an address and never a key, a PIN or a request. The default logs them through `tracing`.

```rust
let node = node.with_events(Arc::new(AuditTrail::new(db)));
```

The event runs on the link's thread: an event sink that blocks holds up that link.

## A helper for a node with no desktop

A node an application runs as a service can serve a desktop user's screen through that user's helper. Bind `bohio::gui::helper::HelperListener::bind(&config.gui, &node.host())` (it is `None` unless `[gui] helper_accounts` names an account, and it resolves each name to a SID or a uid) and run `Node::serve_helpers(&listener, &stop)` on a thread; a connection whose operating-system account is not listed is closed unread, and a helper that connects is listed in `info.gui.sessions` as `ACCOUNT:NAME`. Streams reach it through the node's own `gui::serve_chosen`, which an embedder that calls `gui::serve` directly does not get: such an embedder serves its own `Desktop` as before. The helper side is `bohio::gui::helper::run(&HelperSettings, sources, &stop)`, which checks who serves the endpoint before it sends anything (`HelperError::NotTheNode`), or `serve_node` over a channel the application has already checked. `Context` of `gui::serve` gains `session`, the id a stream is served under.

## A local control endpoint

`bohio::local::Local` and `Node::serve_local` give a running node the endpoint `bohio remote --via` and `bohio links` use, on a pipe this account alone may open. It lets whoever connects act with everything every peer grants this node, so serve it only there; `Node::serve_local_channel` checks nobody. [Security](security.md#embedding) lists what else the API leaves to the application.
