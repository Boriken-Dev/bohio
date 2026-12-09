# The VS Code server

A host can run the [VS Code server](https://code.visualstudio.com/docs/remote/vscode-server) of an editor build and carry the editor's
connections to it over a Bohío link, so that an editor opens a folder on the host with its extension host and terminals there: the same
result as Remote - SSH, with no `sshd` and with the keys, pairing and grants Bohío already has. The server is the editor vendor's. Bohío
fetches it from its owner and never carries it; its [license terms](https://aka.ms/vscode-server-license) are accepted by the person
who connects, and the vendor's licence is for connecting to your own machines.

The protocol is `bohio-vscode/1` ([the protocol](protocol.md#the-vs-code-server)), the permission is `vscode`, and the node's settings are the
`[vscode]` table of `bohio.cfg`.

## On the host

Nothing to install beside Bohío and the two programs it downloads and unpacks with, `curl` and `tar`. Allow the peer:

```sh
bohio peer approve PEER --allow info,vscode --add
```

The node installs servers under `[vscode] root` (by default `vscode` in its data directory, one folder for each flavour, quality,
platform, architecture and commit), runs each as a process of its own tree (it ends when the node does, and when the editor has gone,
by the server's own `--enable-remote-auto-shutdown`) and keeps at most `[vscode] max_servers` of them.

**`vscode` is as wide as `exec` with no program list**: the host runs the program an archive holds as the account the node runs as, and
the peer names where it is downloaded from (or sends it). [Security](security.md) says what protects the host.

## From the command line

```sh
bohio remote box vscode --commit COMMIT --accept-license
```

asks the host `box` (a `[remote]` name or an endpoint) to have the server of that editor build, installs it when it is not there, starts it,
and prints

```text
prepared present
token 1f4c...
listening 127.0.0.1:41873
```

then listens on that local port and carries each connection to the server by a stream of its own, until the link ends (exit 1). An editor
connects to the port with the token as its connection token. `--commit` is the commit of the editor's `product.json`; `--quality`,
`--platform`, `--arch` and `--flavour` default to `stable`, `linux`, `x64` and `vscode`. The host downloads the server from Microsoft's
update service; `--url` names another address (VSCodium has none by default) and `--sha256` the digest it must have. When the host cannot
download, it asks for the archive: `--upload FILE` sends a `.tar.gz` or a `.zip` (its SHA-256 is worked out) and the host checks it before it unpacks
anything. `--offline` tells the host not to try. `--local ADDRESS` is where to listen (`127.0.0.1:0`; an address that is not loopback is
warned about, since whoever connects there reaches the server).

What the real servers were measured to do (VS Code 1.149.1 and VSCodium's REH 1.143.17232 as plain processes of a Linux x64 host): the
archive has no `server.sh`, `bin/code-server` (`codium-server`) is a script that starts `node`; the flags `--start-server --host 127.0.0.1 --port 0
--connection-token-file F --accept-server-license-terms --enable-remote-auto-shutdown --telemetry-level off` work for both, and the server
prints `Extension host agent listening on PORT`; `GET /version` answers the commit with no token, `/vscode-remote-resource` answers 403
without it, and the first WebSocket message carries the token; the VS Code archive is 235,133,319 bytes with 3,663 files (643 MB
unpacked) under `vscode-server-linux-x64/`, and VSCodium's has no top folder; the folders `.vscode-server` and `.vscodium-server` and the
programs `code-server` and `codium-server` come from `product.json`. A server that nothing connected to ended by itself after four to
five minutes. An upload's messages are at most 16 KiB: a proof leaves the link's message bound at 64 KiB for the whole link, and a larger
message broke a real link that in-memory tests do not.

On a Windows 11 ARM64 node (a debug build, a loopback link): the 1.149.1 `server-win32-arm64` archive, a `.zip` of 204,334,884 bytes
(SHA-256 `fafb5ff6ccca1dfc7f83f95fd1edaca67585eeab9925160e2da3f867e4d75ec4`), was uploaded, checked and unpacked in 116 s (`tar` alone
unpacks it in 6 s: the rest is the upload through a debug build's link), the server started in 4 s, answered `GET /version` with the
commit, and 20 sequential requests through the link took 379 ms. `bin/code-server.cmd` compares its first argument as text, so the node
passes flags to `cmd` unquoted. The Linux x64 archive above (235,133,319 bytes, SHA-256
`49be8d4b5a62cd6e43ad51a16900eecf90b630c02db79e467c88b44dff3a0ecd`) installs on that node in the same way and cannot start there: its
`bin/code-server` is a shell script, and the node says the program it looked for is missing.

## In an editor

[`clients/vscode`](https://github.com/Boriken-Dev/bohio/tree/main/clients/vscode) is a VS Code extension whose remote type is a Bohío host:
`Bohío: Connect to Host...` opens a window whose files, terminals and extensions are the host's. It runs the command above for each
window and hands the editor its port and token; it holds no key and no grant. The resolver it registers is a proposed API of the editor, so
it is not on the Marketplace: it runs in VSCodium, in Insiders, or in VS Code with `--enable-proposed-api boriken-dev.bohio-remote` (or the
id in `argv.json`'s `enable-proposed-api`).

1. `Bohío: Pair with Host...` asks for the address the host's `bohio pair` printed and the PIN, runs `bohio join`, and keeps the host
   under a name. It then shows this key's id, which the host's operator grants (`bohio peer approve ID --allow info,vscode --add`).
2. `Bohío: Connect to Host...` (or a click in the Bohío view) opens the window. A host that has not granted `vscode` to this key ends the
   connect with a message naming the key and the command, with `Copy My Key` and `Retry`; a grant taken away ends the window's
   connection the same way, and a retry fails with the same message until it is granted again.
3. After a drop, the editor resolves again: the host's server is still up, so the new sidecar finds it with the same token.

Settings: `bohio.path` (the program), `bohio.config` (a `bohio.cfg` for it), `bohio.serverFlavour`, `bohio.serverUrl` (a download address with
`${commit}`, `${quality}`, `${version}`, `${release}`, `${os}` and `${arch}`) and `bohio.serverArchive` (an archive to send to a host that
cannot download). Building it, running its tests and packaging the VSIX need only Node: `npm test` and `npm run package` in `clients/vscode`.
