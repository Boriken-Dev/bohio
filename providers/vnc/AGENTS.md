# `bohio-vnc` — API header

Header-file-style reference for the `bohio-vnc` crate: the `vnc` and `idrac` providers of the `bohio_desktop` kind, with every
setting and gotcha, so it can be configured and embedded without reading its source. Development documentation lives with the
source at
<https://github.com/Boriken-Dev/bohio>.

No Cargo features. MSRV Rust 1.89. Depends on `bohio-api` (the kind), `coqui-vnc` and `coqui-idrac-console` (the protocols),
`coqui-syshttp`, `bohio-x11` (key names), `tokio` and `sha2`. `unsafe` code is forbidden.
Version `0.0.0-alpha.0`, not published.

Imports: the root holds `Vnc`, `Idrac` (the providers, each a `DesktopSource`), `VncConfig`, `IdracConfig` (their settings), `open_over`,
`Bytestream` (what a WebSocket carries, as bytes: a stream for `open_over`) and `library` (written by `guatiao::local_providers!`: `registry.register_local("bohio-vnc", bohio_vnc::library)`). A node does not have
them built in: it loads `bohio-vnc-plugin`.

```rust
pub struct VncConfig { pub host: String, pub port: u16, pub connect_to: Option<String>, pub web_path: Option<String>, pub user: Option<String>,
                       pub password: Option<Secret<String>>, pub tls: String, pub ca_file: Option<String>, pub fingerprint: Option<String>, pub shared: bool, pub sign_in: String, pub exposed_login: bool, pub quality: Option<u8>, pub connect_timeout: Interval }
pub struct IdracConfig { pub host: String, pub port: u16, pub user: Option<String>, pub password: Option<Secret<String>>,
                         pub tls: String, pub ca_file: Option<String>, pub fingerprint: Option<String>, pub connect_timeout: Interval }
impl TryFrom<VncConfig> for Vnc        // and likewise Idrac; BAD_VALUE names what is wrong
impl DesktopSource for Vnc    // offers capture, input, clipboard, news, pointer_picture, resize, refresh, asks, sound
impl DesktopSource for Idrac  // offers capture, input, news, refresh, asks

pub fn open_over<S, F>(machine: &str, limit: Duration, request: &DesktopOpen, connect: F)
    -> Result<Object<dyn DesktopSession>, ProviderError>
where S: AsyncRead + AsyncWrite + Unpin + Send + 'static,          // tokio's
      F: Future<Output = Result<(S, Secret<String>), ProviderError>> + Send + 'static;
```

`vnc` lacks `lock_detection` and `multi_display`; `idrac` also lacks `clipboard`, `pointer_picture`, `resize`.

`open_over`: `connect` gives a stream to an RFB server and the password of its VNC authentication; it runs on the session's own thread.
The stream is taken to be encrypted and to reach the machine meant: nothing checks either, and the session does not warn. Connecting and
signing in have `limit` together, and the first picture `limit` again. It asks nobody. A password turned down is `refused`.

`[source.<name>] provider = "vnc"`:

| Key | Default | Meaning |
| --- | --- | --- |
| `host` | required | a name or an address |
| `port` | `5900` | its TCP port; not zero |
| `connect_to` | none | `HOST:PORT` to connect to in place of `host` and `port` (a forwarded port, a relay); the machine's key or certificate is still asked about and checked as `host` and `port` |
| `web_path` | none | the path of a WebSocket that carries the screen (`/websockify?token=...`), as gateways for browser viewers have it, at `host` and `port`: `tls = "off"` is `ws`, everything else `wss`, whose certificate is what is asked about and what `fingerprint` names |
| `user` | asked for | the account, where the server wants one |
| `password` | asked for | sensitive; not used where the server wants an account and `user` is not set |
| `tls` | `"auto"` | `auto` (the system's authorities; a server with no certificate is used without), `system` (the same authorities, and no other way where the server offers this encryption), `ca` (`ca_file`), `insecure` or `off` |
| `ca_file` | none | a PEM file, required by `tls = "ca"` and allowed with it only |
| `fingerprint` | none | the key or certificate the server must have, `sha256:HEX`; a server that shows another or none is refused; not with `insecure` |
| `shared` | `true` | others who watch stay; a request's `shared` overrides it |
| `sign_in` | `"any"` | `any` (what is best protected), `password` (the server's own; macOS shows the desktop at its screen) or `account` (macOS shows that user's own); a server that takes only the other is not signed in to |
| `exposed_login` | `false` | also MS-Logon II and VeNCrypt's plain login, whose user name and password anybody on the way can read |
| `quality` | none | 0 to 9: the server may send JPEG that good; without it every pixel is exact |
| `connect_timeout` | `"15s"` | up to the first picture, without the time questions stand; not zero |

`provider = "idrac"`:

| Key | Default | Meaning |
| --- | --- | --- |
| `host` | required | the controller, not the server it manages |
| `port` | `443` | the port of its web pages |
| `user` | asked for | the account |
| `password` | asked for | sensitive; not used when `user` is not set |
| `tls` | `"system"` | `system`, `ca` or `insecure`; a certificate that does not hold is asked about |
| `ca_file` | none | the authorities of `tls = "ca"` |
| `fingerprint` | none | the certificate the controller must have, `sha256:HEX` |
| `connect_timeout` | `"30s"` | up to the first picture, without the time questions stand; not zero |

A password of the settings is tried once. When it is refused another one is asked for, and with nobody to ask the opening is `refused`.

Behaviour:

- The strongest login both sides know. Most servers encrypt nothing but the password; a session readable on the way raises the notice
  `not_encrypted`.
- A key or certificate nothing vouches for is asked about before any password; with nobody to ask it is refused unless `fingerprint` names
  it. A wrong password is asked again, three tries in all.
- One display, named `main`. View only takes no input. A server without sound lacks `sound`; sound is 48000 Hz, sent while somebody
  listens.
- Keys are keysyms or their names; in text `\n` is Enter and `\t` is Tab, and a character with no key refuses the whole text. At most
  100 clicks or notches per event.
- A plain VNC server's clipboard is Latin-1 unless it has the extended clipboard. A refused resize raises the notice `resize_refused`.
- A capture waits up to 10s for the first picture, then `GONE`.

iDRAC: the controller's web login gives a token that opens one console, a VNC stream in a WebSocket. It has six consoles at once and one
stays taken until the session says goodbye. It always wants an account and a password. A second session of the same console gets no
picture and is `refused`. A console may be switched off or not in the controller's licence.

Gotchas: in a node, a server that wants a password, and every iDRAC, cannot be opened, since a node opens a desktop with nobody to ask.

Tests: `tests/vnc.rs` (a server in the test's own process, bytes per RFC 6143) and `tests/idrac.rs` (a controller in the test's own
process: web login, WebSocket and VNC). The tests against a real server or controller are ignored unless one is there.
