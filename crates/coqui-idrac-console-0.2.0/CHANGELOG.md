# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added

- `Session`: the web login of an iDRAC9, and the tokens that open a console or virtual media once.
- `Console`: the virtual console as one stream of events, with `Controls` for keys, the pointer and the picture, over
  [`coqui-vnc`](https://github.com/Boriken-Dev/coqui-vnc).
- `media::VmediaSession`: a file or any other `BlockSource` given to the server as its CD or disk.
- `certificate` and `Trust`: the operating system vouches for a certificate, or a person who has looked at it. Every connection
  goes the way the system says, through its proxy where it has one.
