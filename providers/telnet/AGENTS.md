# `bohio-telnet` — API header

Header-file-style reference for the `bohio-telnet` crate: the `telnet`, `rfc2217` and `serial-tcp` providers of the
`bohio_terminal` kind, with every setting and gotcha, so it can be configured and embedded without reading its source. Development
documentation lives with the source at
<https://github.com/Boriken-Dev/bohio>.

No Cargo features. MSRV Rust 1.89. Depends on `bohio-api` (the kind), `coqui-telnet` and `coqui-rfc2217` (the protocols) and
`coqui-transport`. `unsafe` code is forbidden.
Version `0.0.0-alpha.0`, not published.

Imports: the root holds `Telnet`, `Rfc2217`, `SerialTcp` (the providers, each a `TerminalSource`), `TelnetConfig`, `Rfc2217Config`,
`SerialTcpConfig` (their settings) and `library` (written by `guatiao::local_providers!`:
`registry.register_local("bohio-telnet", bohio_telnet::library)`). A node does not have them built in: it loads `bohio-telnet-plugin`.

```rust
pub struct TelnetConfig { pub host: String, pub port: u16, pub connect_to: Option<String>, pub binary: bool,
                          pub connect_timeout: Interval, pub write_stall: Interval }
pub struct Rfc2217Config { pub host: String, pub port: u16, pub connect_to: Option<String>, pub baud_rate: u32,
                           pub data_bits: u8, pub parity: String, pub stop_bits: u8, pub flow_control: String,
                           pub settle_timeout: Interval, pub connect_timeout: Interval, pub write_stall: Interval }
pub struct SerialTcpConfig { pub host: String, pub port: u16, pub connect_to: Option<String>,
                             pub connect_timeout: Interval, pub write_stall: Interval }
impl TryFrom<TelnetConfig> for Telnet            // and likewise for Rfc2217 and SerialTcp; BAD_VALUE names what is wrong
impl TerminalSource for Telnet                   // offers read, write, resize; lacks signals, exit_status, programs, break
impl TerminalSource for Rfc2217                  // offers read, write; lacks resize, signals, exit_status, programs, break
impl TerminalSource for SerialTcp                // as Rfc2217
```

`[source.<name>] provider = "telnet"`:

| Key | Default | Meaning |
| --- | --- | --- |
| `host` | required | the machine: a name or an address |
| `port` | `23` | its TCP port; not zero |
| `connect_to` | none | `HOST:PORT` to connect to in place of `host` and `port` (a forwarded port, a relay); messages still name `host:port` |
| `binary` | `false` | ask for all eight bits both ways; a Return is then sent as it is, without the byte telnet puts behind it |
| `connect_timeout` | `"10s"` | how long reaching the machine may take; not zero |
| `write_stall` | `"5s"` | how long the machine may take nothing of what is typed before the connection is given up; not zero |

`provider = "rfc2217"`:

| Key | Default | Meaning |
| --- | --- | --- |
| `host` | required | the port server: a name or an address |
| `port` | `2217` | its TCP port |
| `connect_to` | none | as `telnet`'s |
| `baud_rate` | `115200` | the line's speed; not zero |
| `data_bits` | `8` | 5 to 8 |
| `parity` | `"none"` | `none`, `odd` or `even` |
| `stop_bits` | `1` | 1 or 2 |
| `flow_control` | `"none"` | `none`, `software` (XON/XOFF) or `hardware` (RTS/CTS) |
| `settle_timeout` | `"3s"` | how long to wait for the server to say how it set the line; not zero |
| `connect_timeout` | `"10s"` | how long reaching the server may take |
| `write_stall` | `"5s"` | how long it may take nothing of what is typed before the connection is given up |

`provider = "serial-tcp"`:

| Key | Default | Meaning |
| --- | --- | --- |
| `host` | required | the server: a name or an address |
| `port` | `7003` | its TCP port |
| `connect_to` | none | as `telnet`'s |
| `connect_timeout` | `"10s"` | how long reaching it may take |
| `write_stall` | `"5s"` | as above |

No setting is sensitive: none of the three signs in. The far end asks for a password in the terminal, where it needs one.

Behaviour:

- Each terminal is a connection of its own; many port servers let one in at a time.
- `telnet` asks the far end to echo and to suppress go-ahead, and tells the terminal's type and size when asked for them. Every other
  option is refused; `BINARY` is accepted from the far end. The type is the open's `TERM`, or `xterm-256color`.
- `resize` before the machine has asked for the size is `unsupported`; the size is kept and told later.
- `rfc2217` waits up to `settle_timeout` for the server to answer. A server that does not take the option is `unsupported`; one that
  hangs up first is `unavailable`, with what it printed. A line that was set differently, or not confirmed, is still opened and told
  once in a notice `line_settings`.
- A raw line (`serial-tcp`) passes every byte as it is, and how it is set is the server's. `rfc2217` escapes the IAC byte only; `telnet`
  follows the NVT rules for a carriage return unless both sides agreed on binary.
- A program in the open is refused (`BAD_VALUE`): the machine decides what runs. A terminal has no exit status; `kill` closes the
  connection.
- A send that fails or takes longer than `write_stall` ends the connection.

Gotchas: nothing is encrypted and nothing proves who the other side is, so typed passwords can be read and changed on the way.

Tests: `tests/telnet.rs` (against a machine in the test's own process; bytes are compared with what the RFCs give), `tests/line.rs`
(port servers in the test's process: the line set as asked, set otherwise, not answering, not supporting RFC 2217; a raw line).
