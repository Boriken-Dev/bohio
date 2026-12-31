# `bohio-remote` — API header

A VS Code extension whose remote type is a Bohío host: `bohio+NAME` is a window on that machine, with the editor's server run by the
host's own node (`bohio-vscode/1`, `docs/vscode.md`) and reached over a Bohío link instead of SSH. Plain JavaScript (CommonJS) with no
dependencies and no build step: Node alone runs its tests (`npm test`) and packs it (`npm run package`, `tools/pack.js`, which writes
`bohio-remote-VERSION.vsix`). It holds no key and no grant: every call is the `bohio` program's.

The resolver is a proposed API (`enabledApiProposals: ["resolvers"]`): the editor runs the extension with `--enable-proposed-api
boriken-dev.bohio-remote` (or the id in `argv.json`), or in VSCodium or Insiders. `extensionKind` is `ui`: it runs on the machine the
editor does.

## Commands and settings

| Command | What it does |
| --- | --- |
| `bohio.pair` | asks for the address of the host's `bohio pair` and its PIN, runs `bohio join`, keeps the host under a name (`bohio+NAME`), and offers this key's id for the host's operator to grant |
| `bohio.connect`, `bohio.connectNewWindow` | open a window on a host (a quick pick, or the host clicked in the view) |
| `bohio.showKey` | `bohio id`, with Copy |
| `bohio.forgetHost` | forgets a host and stops its sidecar; the host's record of this key is its operator's |
| `bohio.showLog` | the output channel (the program's lines, never the token) |

Settings: `bohio.path` (`bohio`), `bohio.config` (`BOHIO_CONFIG` of the program), `bohio.serverFlavour` (`auto`, `vscode`, `vscodium`), `bohio.serverUrl`
(a download address; `${commit}`, `${quality}`, `${version}`, `${release}`, `${os}`, `${arch}`) and `bohio.serverArchive` (a `.tar.gz` or `.zip` sent to a host that cannot download).
Hosts are kept in the extension's global state: `{name, endpoint, server}`, where `server` is the key the host proved at pairing and every
connect pins (`--server`). The view `bohio.hosts` (activity bar) lists them.

## Modules (`src/`)

```js
authority.js  // PREFIX = 'bohio'; validName(name); authorityOf(name) -> 'bohio+NAME'; parseAuthority(authority) -> name (throws); nameFromEndpoint(endpoint) -> a name or ''
hosts.js      // class HostStore(memento): list(), get(name), put({name, endpoint, server}), forget(name) -> Promise<bool>
product.js    // serverRequest(product /* the editor's product.json */, {os, arch} /* `bohio remote ... info` */, {flavour, url}) -> {commit, quality, flavour, platform, arch, url}; platformOf, archOf, flavourOf, qualityOf, expand
bohio.js      // run(program, args, {input, timeout}), myId(program), info(program, host), join(program, endpoint, pin) -> {paired, peer, file}, serverArgs(host) -> the `--server` flags that pin the key a host must prove; program is {path, env}
sidecar.js    // startSidecar(program, host, request, {acceptLicense, upload, offline, local, timeout, spawn, onExit, log}) -> Promise<{host, port, token, prepared, stop(), child}>; argsOf; kindOf(text)
extension.js  // activate(context), deactivate(): the only module that names `vscode`
```

`startSidecar` runs `bohio remote ENDPOINT --server ID vscode --commit C ...`, which prints `prepared`, `token` and `listening ADDRESS` and then
carries each connection of the editor to the server until the link ends. A program that ends before it listens is an `Error` whose `kind` is
`not-granted` (the host has not granted `vscode` to this key, or took it away), `license`, `not-served`, `no-archive`, `untrusted` or `failed`.
`resolve` runs again after a drop: it stops the old sidecar and starts another, which finds the host's server still running with the same token.

## Gotchas

- The editor's commit is read from `product.json` under `vscode.env.appRoot`; a build with none cannot choose a server.
- The host's `os` and `arch` come from `bohio remote HOST info` (`linux`/`macos`/`windows`, `x86_64`/`aarch64`...). The server of a Windows host is a `.zip`, which the node reads with a `tar` that reads zips (Windows' own `tar.exe` does, GNU tar does not: set `[vscode] tar` when another `tar` comes first on the node's `PATH`).
- Not exercised by a test: a real editor (the resolver, the view and the commands are run against a stand-in of the `vscode` module).
