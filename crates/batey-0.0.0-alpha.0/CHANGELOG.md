# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added

- `acts`: an application's acts and roles, lists that allow and deny them, and what somebody may do with one row.
- `near` (feature `near`): announcing a program on the local network and hearing who else does, by mDNS.
- `place` (feature `place`): where a program shares with the others of its user on the same computer: a place chosen, else one an
  environment variable names, else the usual one.
- `rests`: whether a person may be asked about somebody now, with a longer rest after each no.
- `batey-net`, a crate of its own: requests, the kinds `egress`, `reach_exchange`, `network_route` and `route_lease`, a `Network` over
  the system's proxy and certificates, and the routes system, direct, manual and PAC.
- `rows`: a list told once and then change by change, bounded in rows and bytes on both sides.

### Removed

- The app. It is called Bohío now and is in [Boriken-Dev/bohio](https://github.com/Boriken-Dev/bohio), under `app/`. No version of
  it was released from here.
