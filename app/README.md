<img src="ui/assets/icon/bohio-app.svg" alt="A court with bohíos around it" width="96">

# The Bohío app

[![License: MPL-2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](https://github.com/Boriken-Dev/bohio/blob/main/LICENSE)

An app that **opens terminals and screens of other machines, and keeps the ways into them**. Machines that run
[Bohío](https://github.com/Boriken-Dev/bohio) are reached through it, and machines that do not are reached as they are.
Bohío itself is the library and the program in this repository; this app is one use of them.

> **Status: before its first release.** It is built and tested on Windows and Linux. It does not run on Android yet, and has not been
> tried on macOS. File formats and interfaces may still change.

## Features

- Terminals of this computer, and over Bohío, ssh, telnet, serial lines, adb and IPMI; screens over Bohío, VNC, RDP, adb, Proxmox VE and the console of a
  Dell iDRAC9, with sound where the other side sends it.
- Connections in folders, with hosts and profiles that they take settings from, a search over all of it, and import from PuTTY,
  mRemoteNG, Remmina and `.rdp` files.
- Machines are found on the local network, in Proxmox VE, behind Redfish controllers, among phones, and behind other nodes.
- A password stays in the person's own vault ([Guácara](https://github.com/Boriken-Dev/guacara)): a connection keeps a reference. Vaults are
  added, opened, locked, changed and removed in the app's settings.
- A gateway: another app or node that the person lets in reaches what this app reaches, as far as its role goes.
- Sessions in tabs, or each in a window of its own.

## Parts

- `crates/bohio-app`: opens sessions of [Bohío](https://github.com/Boriken-Dev/bohio) nodes and keeps what happens in
  them in one bounded queue. It never calls the app back.
- `crates/bohio-app-collection`: what the person keeps: connections, hosts, folders, profiles and what was opened, in a
  [coqui-db](https://github.com/Boriken-Dev/coqui-db) database. It works out what a connection inherits.
- The ways to reach a machine are providers of [Bohío](https://github.com/Boriken-Dev/bohio), which the core opens in its own process,
  so no node is needed: `bohio-ssh`, `bohio-serial`, `bohio-telnet`, `bohio-vnc` (the console of a Dell server too), `bohio-rdp`,
  `bohio-nt` (the desktop, a prompt, commands and files of a Windows machine),
  `bohio-android`, `bohio-ipmi`, `bohio-proxmox`, `bohio-redfish`, and `bohio-mdns` for what announces itself on the local network. A
  search asks as a session does, and what it needs besides is in the settings of a source. The app does not offer power and virtual
  media yet.
- `crates/bohio-app-video`: the video some machines send of their screen, such as a phone, made into pictures by the decoders of
  [cibucan](https://github.com/Boriken-Dev/cibucan). Where none of them can, the core shows the screen's pictures.
- `crates/bohio-app-native`: the one native file the app ships, the core and guatiao's C surface.
- `crates/bohio-app-sound`: the sound of another machine, played here.
- `crates/bohio-app-cli`: `bohio-app-cli`, the same connections in a console: `list`, `connect`, `find`, `add`, `rename`, `move`, `remove`,
  `profiles`, `protocols`, `schema`, `serve`, `web`, `guests`, `trusted`, `about` and `licences`.
- `ui`: the app, in Flutter on [caney](https://github.com/Boriken-Dev/caney). `lib/src/core` is written from
  `crates/bohio-app/describes` by `dart run tool/generate.dart`.
- `ui/packages/desktop_view`: a widget that shows the screen of another machine and takes the keyboard and the pointer for
  it. It knows nothing of the app.

## Building

This folder is a Cargo workspace of its own, with its own lockfile, so Bohío builds without any of it. It uses the crates of
the checkout it is in.

```sh
cd app
cargo test --workspace
cargo build -p bohio-app-native --release
```

The tests run a real node on loopback, in their own process.

The app needs Flutter 3.52.0-1.0.pre-447, which is `e54f9a8d5d2a7dacf7c004bc4f424e17a2ba21b2` of
[Boriken-Dev/flutter](https://github.com/Boriken-Dev/flutter), with its windows turned on. Its build makes the native file.

```sh
export FLUTTER_WINDOWING=true
cd ui
flutter test
flutter build linux        # or windows
```

The same app is shown in a browser by `bohio-app-cli web`, which serves the page in the folder `web` beside it and prints the
address to open. The page needs the Rust target `wasm32-unknown-unknown`, and is made so:

```sh
cd ui
dart run guatiao_intake:web       # web/guatiao_intake.wasm: values and forms in a browser
dart run caney:fonts --yes        # the engine's fallback fonts and a monospace one, so the page asks no other host for them
flutter build web --no-web-resources-cdn --csp      # then copy build/web to `web` beside bohio-app-cli
```

The page's link is at `/link` of its own host and port, and its key is what stands behind `#` in its address.

After a change of `Cargo.lock`, `dart run caney:notices --manifest ../Cargo.toml --package bohio-app-native --package bohio-app-cli` in `ui`
gathers the licence texts that the app shows; with `--check` it tells whether they are old.

`bohio-app [--config FILE] [--screen] [--node ID] ADDRESS` starts it with a session, and `bohio-app [--config FILE] --id ID` with the
kept connection of that id.

## Where things are kept

The app's folder is the system's place for an app's files, or `BOHIO_APP_HOME`. It holds `client.key`, by which nodes know the app,
`collection.sqlite3` and `layout.json`.

`bohio-app/bohio-app.cfg` in the system's or the user's folder for settings may name another file for the collection; a relative one
is beside `bohio-app.cfg`. `--config FILE` or `BOHIO_APP_CONFIG` names another `bohio-app.cfg`; with `BOHIO_APP_HOME`
the one in that folder is read and no other.

`escape = "ctrl-a"` there is the key that begins an escape in a session of `bohio-app-cli`.

```toml
collection = "D:/shared/connections.sqlite3"
```

Passwords are kept in vaults, which the app reaches with the library of [Guácara](https://github.com/Boriken-Dev/guacara). Two are there
from the start:

- `local`, a sealed file beside `bohio-app.cfg`, where new passwords go. The person chooses its password when the first one is kept.
- `system`, this computer's own store (Credential Manager, the Keychain or the Secret Service), with what other programs keep there.
  It is not there on a phone, and `system_vault = false` in `bohio-app.cfg` leaves it out.

"Keep new passwords here" in Settings, Vaults sends new ones to another vault. More vaults are added and changed there, and
`bohio-app.cfg` can be written by hand too. A `bohio-app.cfg` that was named with `--config` or `BOHIO_APP_CONFIG`, or is in
`BOHIO_APP_HOME`, names all the vaults there are:

```toml
[vault.home]
provider = "file"            # a sealed file; also "system" (this computer's own store) and "bitwarden"
path = "D:/shared/home.sealed"

[vault.guacara]
provider = "remote"          # the vaults the Guácara app shares on this computer, once the person allows this app there
```

`vault_libraries` lists libraries with other providers. A setting that is a secret is never written there: it names where another
vault keeps it (`secret:NAME/ITEM#FIELD`) or a file that this user alone can read (`file:PATH`), or is left out and the person is
asked. A connection holds only where its password is, such as
`secret:home/box#password`, and is given one when a password that was typed is kept and lets the person in.

A change made in the settings keeps the rest of the file, its comments and layout included, when it is TOML. A file of another
format is written whole, and only once the person said so. A vault of the system's file is shown there and changed in that file.
"Sign in with", in the form of a folder, host, connection, profile or source, chooses between a saved login, whose user name comes
with its password, a user name and a password that are typed there, and what is inherited.
A login a vault already holds is chosen with "Use a login from a vault", where a password is asked, or in the form or
the menu of a connection, a host or a folder; what is in a host or a folder uses its password.
Renaming a vault offers to move what named it; removing one leaves its store and what is in it.

- What is kept is given once, to the machine and the account the connection names. Where the machine proves who it is, as over SSH or
  TLS, that is after it is trusted; where it proves nothing, as with telnet or VNC without TLS, the password goes to whatever
  answers at the address the connection names.
- When it is wrong, or the machine asks something in words of its own, the person is asked.
- A password that was typed and was right answers the same machine and account again, without being written anywhere, until the app
  ends or a vault is locked, as all are with the computer. So what was typed for a Proxmox VE search opens the machines it found.
- Of a vault that leads to others, such as `guacara`, the open ones are used while others are locked.
- A locked vault asks for its password in the session. Without an answer the password of the machine is typed.

## Machines that other apps use

Another app that speaks Bohío can open the person's machines through this one while it runs (`Sharing` in the settings, off at
first). To the other app this one is a node that leads to other machines: `bohio remote pipe://bohio-app machines` lists them, and
each opens like a node of its own.

- It listens on this computer only, at `pipe://bohio-app`, and at `tcp://0.0.0.0:7630` too when the person wants it.
- The other app proves its key. One that is not let in hears nothing, and the person sees its id and lets it in or not. Being let in
  gives it nothing yet: folders, hosts and connections are shared with it one by one, to watch, to use, or for single acts. What
  is nearer to a connection goes before what is further out, and may also deny.
- What a machine asks (whether it is the right one, a password) is asked of the person here, never of the other app. That one hears
  that a machine did not open; why, with its address and account, is told to the person.
- A machine with Bohío proves itself to the other app through this one, which sees none of what they say, and decides itself what
  the other may do. The person must have opened it once, so that its id is known here. For any other machine this app stands in,
  and says so.
- Closing the window leaves the app running meanwhile: its icon in the tray opens it again and has Quit, as the Sharing page does.
  On a desktop without a tray the window is minimised.
- Taking a share back, turning an app away, editing the connection or forgetting the machine's key ends what is open.

## Machines of another app

The other way round, this app opens what another app or node leads to, whatever speaks Bohío's gateway. A source of the kind `Another app or node` says where that is, and lists its machines as they come and go. That app must let this one in first.

- A machine there has an address of its own, `tcp://HOST:PORT#ID`, which can be typed, kept and copied like any other.
- The person is asked once whether a machine is the one that is meant, and told whether the other app sees what is done there. If
  another machine is behind the same address later, it is refused.
- What the machine itself asks is asked of the person at the other app, so opening one may take until somebody answers there.
- A machine that is reached so is not passed on to the apps this one shares with.

## Trying it

To try it, `cargo run -p bohio-app --example node -- 7630 HOME/client.key` runs a node with a shell and a screen to draw on,
which lets in the app started with `BOHIO_APP_HOME=HOME`. `ui/tool/try_linux.sh` does so on a screen nobody sees, and keeps
pictures.

## License

MPL-2.0, see [LICENSE](https://github.com/Boriken-Dev/bohio/blob/main/LICENSE). The licences of what it is built with are in the
app, and `bohio-app-cli licences` prints them.
