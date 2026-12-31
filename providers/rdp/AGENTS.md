# `bohio-rdp` — API header

Header-file-style reference for the `bohio-rdp` crate: the `rdp` provider of the `bohio_desktop` kind, with every setting and
gotcha, so it can be configured and embedded without reading its source. Development documentation lives with the source at
<https://github.com/Boriken-Dev/bohio>.

No Cargo features. MSRV Rust 1.94. Depends on `bohio-api` (the kind), `bohio-x11` (key names), the `ironrdp` crates (the
protocol), `coqui-syshttp`, `tokio`, `tokio-rustls`, `x509-cert`, `xkeysym` and `sha2`. `unsafe` code is forbidden.
Version `0.0.0-alpha.0`, not published.

Imports: the root holds `Rdp` (the provider, a `DesktopSource`), `RdpConfig` (its settings) and `library` (written by
`guatiao::local_providers!`: `registry.register_local("bohio-rdp", bohio_rdp::library)`). A node does not have it built in: it loads
`bohio-rdp-plugin`.

```rust
#[non_exhaustive]
pub struct RdpConfig { pub host: String, pub port: u16, pub connect_to: Option<String>, pub user: Option<String>,
                       pub password: Option<Secret<String>>, pub domain: Option<String>, pub auth: String, pub kdc: Option<String>, pub tls: String,
                       pub ca_file: Option<String>, pub fingerprint: Option<String>, pub width: u16, pub height: u16,
                       pub sound: bool, pub graphics: bool, pub connect_timeout: Interval }
impl RdpConfig {
    pub fn at(host: &str) -> Self;                                            // every other setting at its default
    pub fn from_link(link: &str) -> Option<Result<Self, ProviderError>>;      // None: not this shape of link
}
impl TryFrom<RdpConfig> for Rdp          // BAD_VALUE names what is wrong
impl Rdp { pub fn with_password(config: RdpConfig, password: bohio_api::sign_in::SharedPassword) -> Result<Self, ProviderError>; }
impl DesktopSource for Rdp   // offers capture, input, clipboard, news, pointer_picture, resize, refresh, asks, sound
```

It lacks `lock_detection` and `multi_display`. A session's state lacks `input` (view only), `sound` (not asked for, or no format both
know) and `resize` (until the server opens the channel for it).

| Key | Default | Meaning |
| --- | --- | --- |
| `host` | required | a name or an address; IPv6 brackets are fine |
| `port` | `3389` | its TCP port |
| `connect_to` | none | `HOST:PORT` to connect to in place of `host` and `port` (a forwarded port, a relay); the certificate is still asked about and checked as `host` and `port`. It does not move the Kerberos server |
| `user` | asked for | `name`, `DOMAIN\name` or `name@domain` |
| `password` | asked for | the account's password; sensitive |
| `domain` | none | the account's domain, when `user` does not name it |
| `auth` | `"ntlm"` | `ntlm` or `kerberos`, which needs `kdc`; to an address Kerberos goes on with NTLM and says so |
| `kdc` | none | the Kerberos key distribution center: name or address, optional port (88), optional `tcp://` or `udp://`; only with `auth = "kerberos"` |
| `tls` | `"system"` | what the certificate is checked against: `system`, `ca` (`ca_file`) or `insecure`; one that does not hold is asked about |
| `ca_file` | none | the authorities of `tls = "ca"`, a PEM file |
| `fingerprint` | none | the certificate the server must have, `sha256:HEX`; refused with `tls = "insecure"` |
| `width`, `height` | `1920`, `1080` | the desktop's size, 200 to 8192; an odd width is made even |
| `sound` | `false` | ask for the machine's sound, agreed as the connection is made |
| `graphics` | `true` | let the server draw through the graphics pipeline channel (MS-RDPEGFX); `false` for one that draws wrongly with it |
| `connect_timeout` | `"30s"` | how long the connection may take, up to the first picture, without the time questions stand; not zero |

An empty `user`, `password` or `domain` counts as absent.

`with_password` is for a host that has other clients of the account: `config.password` is not read, one that is not set yet is
asked for (after the certificate) and set in it, a refusal is told to the others, and there are no three tries: a refused shared
password is for good.

`from_link` reads `rdp://full%20address=s:HOST:PORT&username=s:NAME` links: the address, user name, domain and desktop size; everything
else is left aside, a saved password included. Any other shape is `None`; a link of that shape that names no machine, or a bad value, is
`BAD_VALUE`.

Behaviour:

- Without anybody to ask, an unknown certificate is refused unless `fingerprint` names it. A password turned down is not tried again by
  itself; with somebody to ask there are three tries in all.
- One display, named `main`. A size in the open request is honoured; `resize` is done or comes later, its sides kept to 200 to 8192.
- Keys are sent as scan codes, so the machine's keyboard layout decides what they type; key names follow the US layout and a character
  with no key is sent as itself. At most 100 clicks or notches and 64 KiB of text per event; a full queue is `BUSY`.
  Text goes as characters, whatever the keyboard there. A program slow to take them shows wrong ones (seen in Notepad of Windows 11
  with 1300 at once, at any pace): long text belongs on the clipboard.
- The clipboard is text, both ways, and crosses when it is wanted.
- Sound is 16-bit stereo PCM at 44100, 48000 or 22050 Hz.
- A server draws through the graphics pipeline channel where it opens it: uncompressed, ClearCodec, planar, alpha and both kinds of
  RemoteFX. Otherwise it sends RemoteFX and bitmap updates. No H.264 is decoded or announced; one that sends it anyway ends the
  session with that reason. A capture waits up to 10s for the first picture.
- Dropping a session lets go of held keys and says goodbye.

Gotchas: the MSRV is 1.94, higher than the rest of the workspace.

Tests: `tests/desktop.rs`, against a machine in the test's own process (`tests/machine/`: a server on loopback with TLS and network
level authentication). `a_real_machine_shows_its_desktop` is ignored unless a machine is there (`RDP_HOST`, `RDP_USER`, `RDP_DOMAIN`,
`RDP_PASSWORD`, `RDP_PICTURE`, `RDP_TRY`).
