<img src="app/assets/icon/batey.svg" alt="Batey: a court with bohíos around it" width="96">

# Batey

[![License: MPL-2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/Boriken-Dev/batey/blob/main/LICENSE)

An app that **opens terminals and screens of other machines, and keeps the ways into them**. A batey is the court that a
village's bohíos stand around: machines that run [Bohío](https://github.com/Boriken-Dev/bohio) are reached through it, and
machines that do not are reached as they are.

> **Status: before its first release.** It is built and tested on Windows and Linux. It does not run on Android yet, and has not been
> tried on macOS. File formats and interfaces may still change.

## Features

- Terminals over Bohío, ssh, telnet, serial lines, adb and IPMI; screens over Bohío, VNC, RDP, adb, Proxmox VE and the console of a
  Dell iDRAC9, with sound where the other side sends it.
- Connections in folders, with hosts and profiles that they take settings from, a search over all of it, and import from PuTTY,
  mRemoteNG, Remmina and `.rdp` files.
- Machines are found on the local network, in Proxmox VE, behind Redfish controllers, among phones, and behind other nodes.
- A password stays in the person's own vault ([Guácara](https://github.com/Boriken-Dev/guacara)): a connection keeps a reference.
- A gateway: another app or node that the person lets in reaches what Batey reaches, as far as its role goes.
- Tabs, panes and windows of their own.

## Parts

- `crates/batey-core`: opens sessions of [Bohío](https://github.com/Boriken-Dev/bohio) nodes and keeps what happens in
  them in one bounded queue. It never calls the app back.
- `crates/batey-collection`: what the person keeps: connections, hosts, folders, profiles and what was opened, in a
  [coqui-db](https://github.com/Boriken-Dev/coqui-db) database. It works out what a connection inherits, and takes over the
  `config.toml` of an earlier Batey.
- The ways to reach a machine are providers of [Bohío](https://github.com/Boriken-Dev/bohio), which the core opens in its own process,
  so no node is needed: `bohio-ssh`, `bohio-serial`, `bohio-telnet`, `bohio-vnc` (the console of a Dell server too), `bohio-rdp`,
  `bohio-android`, `bohio-ipmi`, `bohio-proxmox`, `bohio-redfish`, and `bohio-mdns` for what announces itself on the local network. A
  search asks as a session does, and what it needs besides is in the settings of a source. The app does not offer power and virtual
  media yet.
- `crates/batey-video`: the video some machines send of their screen, such as a phone, made into pictures by the decoders of
  [cibucan](https://github.com/Boriken-Dev/cibucan). Where none of them can, the core shows the screen's pictures.
- `crates/batey-native`: the one native file the app ships, the core and guatiao's C surface.
- `crates/batey-sound`: the sound of another machine, played here.
- `crates/batey-cli`: `batey-cli`, the same connections in a console: `list`, `connect`, `serve`, `guests`, `trusted`, `about` and
  `licences`.
- `app`: the app, in Flutter on [caney](https://github.com/Boriken-Dev/caney). `lib/src/core` is written from
  `crates/batey-core/describes` by `dart run tool/generate.dart`.
- `app/packages/desktop_view`: a widget that shows the screen of another machine and takes the keyboard and the pointer for
  it. It knows nothing of Batey.

## Building

```sh
cargo test --workspace
cargo build -p batey-native --release
```

The tests run a real node on loopback, in their own process.

The app needs Flutter 3.52.0-1.0.pre-447, which is `e54f9a8d5d2a7dacf7c004bc4f424e17a2ba21b2` of
[Boriken-Dev/flutter](https://github.com/Boriken-Dev/flutter), with its windows turned on. Its build makes the native file.

```sh
export FLUTTER_WINDOWING=true
cd app
flutter test
flutter build linux        # or windows
```

After a change of `Cargo.lock`, `python app/tool/notices.py` gathers the licence texts that the app shows; with `--check` it
tells whether they are old.

`batey [--screen] [--node ID] ADDRESS` starts it with a session.

## Where things are kept

The app's folder is the system's place for an app's files, or `BATEY_HOME`. It holds `client.key`, by which nodes know the app,
`collection.sqlite3` and `layout.json`.

`batey/batey.cfg` in the system's or the user's folder for settings may name another file for the collection; a relative one
is beside `batey.cfg`. `BATEY_CONFIG` names another `batey.cfg`; with `BATEY_HOME` the one in that folder is read and no other.

```toml
collection = "D:/shared/batey.sqlite3"
```

Passwords are kept in the vaults of [Guácara](https://github.com/Boriken-Dev/guacara), the ones its `guacara.cfg` names; with
`BATEY_HOME` the `guacara.cfg` in that folder is read and no other. A connection holds only where its password is, such as
`secret:home/box#password`, and is given one when a password that was typed is kept and lets the person in.

- What is kept is given once, to the machine and the account the connection names. Where the machine proves who it is, as over SSH or
  TLS, that is after it is trusted; where it proves nothing, as with telnet or VNC without TLS, the password goes to whatever
  answers at the address the connection names.
- When it is wrong, or the machine asks something in words of its own, the person is asked.
- A locked vault asks for its password in the session. Without an answer the password of the machine is typed.

## Machines that other apps use

An app that speaks Bohío can open the person's machines through Batey while it runs (`Sharing` in the app, off at first). To it
Batey is a node that leads to other machines: `bohio remote pipe://batey machines` lists them, and each opens like a node of
its own.

- It listens on this computer only, at `pipe://batey`, and at `tcp://0.0.0.0:7630` too when the person wants it.
- An app proves its key. One that is not let in hears nothing, and the person sees its id and lets it in or not. Being let in
  gives it nothing yet: folders, hosts and connections are shared with it one by one, to watch, to use, or for single acts. What
  is nearer to a connection goes before what is further out, and may also deny.
- What a machine asks (whether it is the right one, a password) is asked of the person in Batey, never of the app. The app hears that
  a machine did not open; why, with its address and account, is told to the person.
- A machine with Bohío proves itself to the app through Batey, which sees none of what they say, and decides itself what the app may
  do. The person must have opened it once, so that Batey knows its id. For any other machine Batey stands in, and says so.
- Taking a share back, turning an app away, editing the connection or forgetting the machine's key ends what is open.

## Machines of another app

The other way round, Batey opens what another app or node leads to: another Batey, or any that speaks Bohío's gateway. A source of
the kind `Another app or node` says where that is, and lists its machines as they come and go. That app must let this one in first.

- A machine there has an address of its own, `tcp://HOST:PORT#ID`, which can be typed, kept and copied like any other.
- The person is asked once whether a machine is the one that is meant, and told whether the other app sees what is done there. If
  another machine is behind the same address later, it is refused.
- What the machine itself asks is asked of the person at the other app, so opening one may take until somebody answers there.
- A machine that is reached so is not passed on to the apps this one shares with.

## Trying it

To try it, `cargo run -p batey-core --example node -- 7630 HOME/client.key` runs a node with a shell and a screen to draw on,
which lets in the app started with `BATEY_HOME=HOME`. `app/tool/try_linux.sh` does so on a screen nobody sees, and keeps
pictures.

## License

MPL-2.0, see [LICENSE](https://github.com/Boriken-Dev/batey/blob/main/LICENSE). The licences of what it is built with are in the
app, and `batey-cli licences` prints them.
