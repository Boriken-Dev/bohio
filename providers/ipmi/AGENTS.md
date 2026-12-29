# `bohio-ipmi` — API header

Header-file-style reference for the `bohio-ipmi` crate: the `ipmi` provider of the `bohio_terminal` and `bohio_power` kinds, with
every setting and gotcha, so it can be configured and embedded without reading its source. Development documentation lives with
the source at
<https://github.com/Boriken-Dev/bohio>.

No Cargo features. MSRV Rust 1.89. Depends on `bohio-api` (the kinds), `aes`, `cbc`, `hmac`, `sha1`, `sha2`, `rand` and
`thiserror`. `unsafe` code is forbidden.
Version `0.0.0-alpha.0`, not published.

Imports: the root holds `Ipmi` (the provider, a `TerminalSource` and a `PowerSource`), `IpmiConfig` (its settings), `Privilege` and
`library` (written by `guatiao::local_providers!`: `registry.register_local("bohio-ipmi", bohio_ipmi::library)`). A node does not
have it built in: it loads `bohio-ipmi-plugin`.

```rust
#[non_exhaustive]
pub struct IpmiConfig { pub host: String, pub port: u16, pub user: Option<String>, pub password: Option<String>,
                        pub privilege: Privilege, pub cipher_suite: Option<u16>, pub timeout: Interval, pub retries: u32,
                        pub keepalive: Interval }
impl IpmiConfig { pub fn new(host: &str) -> Self }     // every other setting at its default; Debug hides the password
pub enum Privilege { User, Operator /* default */, Administrator }   // in settings: "user", "operator", "administrator"
impl TryFrom<IpmiConfig> for Ipmi                      // BAD_VALUE names what is wrong
impl TerminalSource for Ipmi                           // offers read, write, break, asks; lacks resize, signals, exit_status, programs, line
impl PowerSource for Ipmi                              // offers status, on, off, soft_off, cycle, reset; lacks nmi
```

| Key | Default | Meaning |
| --- | --- | --- |
| `host` | required | the management controller: a name or an address, not the server's own |
| `port` | `623` | its UDP port; not zero |
| `user` | asked for | the account, 16 bytes at most |
| `password` | asked for | the password, 20 bytes at most (a longer one is refused, not cut); sensitive |
| `privilege` | `operator` | `user` reads the power state; most controllers want `operator` for the console and for switching |
| `cipher_suite` | 17, then 3 | `3` (SHA-1 and AES) or `17` (SHA-256 and AES); absent: 17, and 3 where the controller does not offer 17 |
| `timeout` | `"1s"` | how long one answer is waited for, 100ms to 30s |
| `retries` | `5` | how often something is sent before it is given up, 1 to 20 |
| `keepalive` | `"15s"` | how often an open console asks something so that the session is kept, 100ms to 50s |

The console:

- It is the server's serial line: it has no size, and shows what the server writes to that line.
- A console somebody else holds is `BUSY`; a session left behind ends after about a minute.
- What is typed waits in up to 64 KiB, then `write` waits. Output is kept up to 1 MiB; what does not fit is not acknowledged and the
  controller sends it again. Notices `output_lost` and `input_lost` tell of bytes that did not arrive.
- A program in the open is refused (`BAD_VALUE`). There is no exit status. A console the controller takes away ends as `closed`, a
  controller that goes silent as `lost`.
- A break goes behind what was typed before it and waits until the controller took it; the controller decides how long it is.
- With somebody to ask, a wrong password or unknown user is asked again, three tries in all.

Power:

- Each call is a session of its own. It asks nobody: the settings name the user and the password.
- `on` and `off` are watched for up to 2s and say whether the state was reached; `soft_off`, `cycle` and `reset` are not waited for.
- `nmi` is `unsupported`.

Errors: nothing answering is `GONE`; a controller that answers but not to IPMI 2.0 is `unsupported`; a wrong account, password or
privilege, or a console that is switched off, is `refused`.

Gotchas: IPMI over LAN is off on many controllers. Cipher suite 0 is never offered, since it takes any password. A BMC key (`KG`) is not
supported.

Tests: `tests/terminal.rs`, `tests/signing_in.rs` and `tests/power.rs`, against a controller in the test's own process on a link that
loses, repeats and reorders datagrams (`tests/support/`).
