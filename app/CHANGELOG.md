# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added

- The app, for Windows and Linux: terminals and screens of other machines in tabs, panes and windows, and the connections kept
  for them in folders, with hosts and profiles they take settings from.
- Machines with a Bohío node, and machines without one: ssh, telnet, serial lines, VNC, RDP, Android phones over adb, IPMI's
  serial console, the virtual machines of Proxmox VE and the console of a Dell iDRAC9.
- Search on the local network, in Proxmox VE, behind a Redfish controller, among phones and behind other nodes.
- Batey as a gateway: another app or Bohío node may be let in, and reaches what Batey reaches.
- Passwords in the person's own vaults, through Guácara: a connection holds only the reference.
- Import from PuTTY, mRemoteNG, Remmina, `.rdp` files, another Batey's export and an earlier Batey's `config.toml`. Passwords are
  never taken over.
- `batey-cli`: the same connections in a console, and a gateway without a window.
