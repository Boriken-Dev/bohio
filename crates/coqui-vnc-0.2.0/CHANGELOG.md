# Changelog

The format is that of [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

The first release is 0.2.0.

### Added

- The client's side of VNC without I/O of its own (`Login`, `Connection`, `Session`), and `Client` with `Controls` and `Host` on
  a Tokio stream.
- Logins with a password, a user's name and password, TLS and RSA-AES. A certificate or key that cannot be trusted is a question
  to the program. The operating system vouches for a certificate, or who the program names.
- What a person logs in with can be chosen (`SignIn`): the server's password, or an account.
- The picture, kept by the crate: raw, copy, RRE, CoRRE, Hextile, Zlib, Tight, TRLE and ZRLE. Pointer pictures, several screens,
  resizing, power.
- Keys with scancodes, pointers that move by steps, the clipboard as text, formatted text, HTML and pictures, QEMU's sound.
- `Extension`, for what the crate does not know.
- A desktop may take a minute and a half once the login is accepted: macOS starts a session for a user who has none.
