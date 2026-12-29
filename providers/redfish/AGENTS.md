# `bohio-redfish` — API header

Header-file-style reference for the `bohio-redfish` crate: the `redfish` provider of the `bohio_discovery`, `bohio_power` and
`bohio_media` kinds, with every setting and gotcha, so it can be configured and embedded without reading its source. Development
documentation lives with the source at
<https://github.com/Boriken-Dev/bohio>.

No Cargo features. MSRV Rust 1.89. Depends on `bohio-api` (the kinds), `coqui-syshttp` (the connection and its certificate),
`reqwest`, `tokio`, `guatiao-serde` and `sha2`. `unsafe` code is forbidden.
Version `0.0.0-alpha.0`, not published.

Imports: the root holds `Redfish` (the provider), `RedfishConfig` (its settings) and `library` (written by
`guatiao::local_providers!`: `registry.register_local("bohio-redfish", bohio_redfish::library)`). A node does not have it built in:
it loads `bohio-redfish-plugin`, and carries its power and media kinds, not its discovery.

```rust
pub struct RedfishConfig { pub host: String, pub port: u16, pub user: Option<String>, pub password: Option<String>,
                           pub tls: String, pub ca_file: Option<String>, pub fingerprint: Option<String>,
                           pub timeout: Interval, pub system: Option<String>, pub every: Interval }   // Debug hides the password
impl TryFrom<RedfishConfig> for Redfish      // BAD_VALUE names what is wrong
impl DiscoverySource for Redfish             // offers watch, asks
impl PowerSource for Redfish                 // offers status and what the system's reset action allows
impl MediaSource for Redfish                 // offers status, insert_url, eject per slot; lacks insert_reader
```

| Key | Default | Meaning |
| --- | --- | --- |
| `host` | required | the controller, not the server: a name or an address, without a port; IPv6 with or without brackets |
| `port` | `443` | the TCP port of its Redfish service |
| `user` | none | the account; a search asks for it, power and media need it here; without a `:` |
| `password` | none | its password, as `user`; sensitive |
| `tls` | `"system"` | what the certificate is checked against: `system`, `ca` (`ca_file`) or `insecure`; one that does not hold is asked about |
| `ca_file` | none | the authorities of `tls = "ca"`, a PEM file |
| `fingerprint` | none | the certificate the controller must have, `sha256:HEX`; refused with `tls = "insecure"` |
| `timeout` | `"20s"` | how long one request may take; not zero |
| `system` | none | the `Id` of the system power and media are for; not needed where the controller manages one |
| `every` | `"30s"` | how long a watching search waits before it asks again; not zero |

An empty `user`, `password` or `system` counts as absent.

Behaviour:

- Each request carries the account; no session is opened. One request at a time. A redirect is followed only for a `GET` to the same
  host. An answer is at most 4 MiB. The system's proxy is used.
- The certificate is looked at on a connection that carries nothing, before any password is sent.
- A password from the settings is tried once when refused, since accounts lock; a typed one up to three times.
- Refusals (untrusted certificate, no account, 401, 403) are `refused`; a controller that cannot be reached, is late or is not Redfish is
  `unavailable`; 409 and 503 are `BUSY`.

Discovery:

- A row is `redfish/AUTHORITY/LINK`, with the host name, the maker and model, the power state and the serial or service tag as tags. At
  most 128 systems (notice `too_many`).
- A Dell gets two ways: `vnc+idrac://[user@]AUTHORITY` (the graphical console) and `ipmi://[user@]HOST` (the text console), never with a
  password. They are offers: without the licence there is no graphical console. Other makers get no way, since Redfish names no console
  protocol.
- A watching search tells only what changed, and `gone` for a system removed. A refused account ends it.

Power:

- `on` is `On` or `ForceOn`, `off` is `ForceOff`, `soft_off` is `GracefulShutdown`, `reset` is `ForceRestart` or `GracefulRestart`,
  `cycle` is `PowerCycle`, `nmi` is `Nmi`. Only those the system lists are offered; where it lists none, all are and the controller
  judges.
- `on`, `off` and `soft_off` of what is already so do nothing. Otherwise the state is watched for up to 10s (at most `timeout`).
- Where the controller manages several systems and `system` is absent, the call is `BAD_VALUE` and names them.

Media:

- A slot is named by its `Id`; up to 16. `insert_url` gives the controller a URL to fetch; a slot that shows an image is `BUSY` until
  ejected, and an unknown slot is `NOT_FOUND`.
- The image's address is told without its query, fragment and password, and errors do not repeat it.

Gotchas: discovery and power/media differ in what they need: a search can ask, power and media cannot.

Tests: `tests/redfish.rs`, a Redfish service in the test's own process over TLS on loopback, with a certificate of its own.
