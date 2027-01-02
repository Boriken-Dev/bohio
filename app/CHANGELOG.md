# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added

- The app, for Windows and Linux: terminals and screens of other machines in tabs, panes and windows, and the connections kept
  for them in folders, with hosts and profiles they take settings from.
- A VNC screen that a web server carries in a WebSocket opens with the path of that in the connection's settings.
- A pasted Remote Desktop link says which of its settings are not taken over.
- `vnc://host:1` is the display 1, and the settings of standard `vnc://` links are read.
- Shells and programs of this computer, `shell:///FOLDER`.
- The vaults are locked when the computer is locked or goes to sleep; this can be turned off.
- Over RDP a shortcut goes by the key's place, so Ctrl+C works from a keyboard with other letters.
- Ctrl+Shift+F looks for a kept connection, by its account too.
- A terminal opened with the system's `ssh` (setting "ssh client") runs it in a terminal of its own: it can ask for a password or whether
  to trust a host, and follows the window's size.
- Moving a kept record can make a folder for it, and says when the connection opens another machine there; removing a profile or a source
  names the connections that take something from it; an empty history says when nothing is remembered.
- A password can be kept from the menu of a connection, a host, a folder, a profile or a source, and a copy that keeps another one gets an
  item of its own in the vault.
- A login that a vault already holds can be chosen where a password is asked, and in the form and the menu of a connection, a host, a folder
  or a profile: what is in a host or a folder uses its password. A password is kept in
  a vault of the Guácara app too, in the one the person picks.
- "Sign in with" in the form of a folder, host, connection, profile or source chooses between a saved login, whose user name comes with
  its password, a user name and a password that are typed, and what is inherited.
- A kept password is used where an ssh machine asks for it in its own words (keyboard-interactive), as many switches do, and a login
  answers a question for the user name and the password together. Where a kept password is of another user name, that is said.
- Two vaults are there without being set up: `local`, a sealed file where new passwords go and that is made when the first one is kept,
  and `system`, this computer's own store with what other programs keep there. The settings choose another vault for new passwords.
- A password that was typed and was right is not asked for again by the same machine until the app ends or the vaults are locked: one typed
  for a Proxmox VE search opens the machines it finds.
- A Proxmox VE cluster is signed in to with an account and its password (`root@pam`), and its second factor, or with an API token. What the
  source signs in with, a login of a vault too, also opens the machines it finds there.
- The hosts of `~/.ssh/config`, or of another file like it, are looked for as machines on the network are, and open as it says: with their
  account, key file and port, and through another host (`ProxyJump`, `ProxyCommand`) with the system's own `ssh`.
- On a phone or tablet, its keyboard can be brought up over a remote screen.
- A machine that was found is kept in the folder of what it is part of, and one that moved can be given its new address.
- A connection's relay is chosen from the kept connections by its name.
- On Android, `ssh://`, `vnc://`, `rdp://` and `telnet://` links of other apps can go to the app, which shows them before it opens one.
- A session can be moved to a window of its own, and comes back as a tab when that is closed.
- Ctrl, Alt, Shift or the Windows key can be held for the next key sent to a screen.
- The settings say how much is kept, and in which file.
- View only: nothing that is typed or clicked is sent, from the start for a connection that says so, or switched in the session.
  A connection may play its sound from the start too, and a serial line is sent a Break.
- A terminal says why it is over: its program ended, the link was lost, or the other side closed it.
- Machines with a Bohío node, and machines without one: ssh, telnet, serial lines, VNC, RDP, Android phones over adb, IPMI's
  serial console, the virtual machines of Proxmox VE and the console of a Dell iDRAC9.
- A Windows machine as one connection, `nt://USER@HOST`: its desktop, or a PowerShell prompt over WinRM. An app that is let in
  also gets its commands and, once a share is named, its files.
- Search on the local network, in Proxmox VE, behind a Redfish controller, among phones and behind other nodes.
- The app as a gateway: another app or Bohío node may be let in, and reaches what this one reaches. While other computers are let in it
  is announced on the local network, without the computer's name, and another app finds it there; this can be turned off.
- While other apps are let in, closing the window leaves the app running with its icon in the tray, which says how many wait for the
  person; a notice of the system says so too while the window is not looked at. Quit ends it.
- One running app for one folder and settings: a second start opens its address in the window that is there. `--config FILE` starts
  it with another `bohio-app.cfg`.
- Passwords in the person's own vaults, the `[vault.NAME]` tables of `bohio-app.cfg`: a connection holds only the reference, and lets
  go of it when the person says so.
- A kept connection opens in the terminal program of the computer too, where `bohio-app-cli` is installed beside the app or on
  the search path. `TERMINAL` names the one to use on Linux.
- What makes typing on another screen go wrong is shown beside it: Caps Lock or Scroll Lock on there, Num Lock off there and on here.
- Vaults in the settings: how each stands, opening and locking them, what their providers offer (such as making their file),
  adding, changing, renaming and removing them. A new vault is offered a file in the app's own folder that goes by its name;
  another one is chosen in the system's dialog, where there is one that names a file.
- Import from PuTTY, mRemoteNG, Remmina, `.rdp` files and this app's own export. Passwords are never taken over.
- `bohio-app-cli`: the same connections in a console, and a gateway without a window.
- `bohio-app-cli web`: the app's page for a browser on the same computer, at an address that holds a key made at that start. Each
  page has sessions of its own, which end with it.
- A connection may go through a relay, another kept connection: a Bohío node that allows `forward.connect` for the machine, or an
  ssh machine. The relay only carries the bytes, what is asked about it goes under its own name, and nothing is ever tried
  directly instead. It serves nodes (`tcp`, `ws`), ssh, telnet and the serial lines of its kind, VNC and RDP.
- `bohio-app-cli protocols` and `schema SCHEME`: what it opens by itself, and the settings of each as a JSON Schema.
- `bohio-app-cli find [SOURCE]`: what announces itself, or what a kept source finds, as text or JSON.
- `bohio-app-cli add`, `rename`, `move` and `remove` change what is kept.
- `bohio-app-cli profiles`: the kept profiles with what each applies to and gives, and which give a connection something.
- `bohio-app-cli connect` to a machine that shows a screen starts the app with it; `--gui` and `--terminal` force either.
  The app takes `--id ID` for a kept connection.
- In a session of `bohio-app-cli connect`, the escape key then `z` suspends it (not on Windows), `s` counts the bytes each way
  and the time, and `q` sends the key. `escape` in `bohio-app.cfg` chooses that key for good.
