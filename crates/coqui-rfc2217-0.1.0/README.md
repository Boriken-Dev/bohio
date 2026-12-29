# coqui-rfc2217

An RFC 2217 client: a serial console reached over Telnet, with the line
settings genuinely negotiated with the far end and its acknowledgement
checked, rather than assumed.

```rust
use std::sync::Arc;
use std::time::Duration;
use coqui_rfc2217::{connect, ByteSink, Parity, PortSettings, DEFAULT_PORT};

struct Print;
impl ByteSink for Print {
    fn on_bytes(&self, data: &[u8]) { print!("{}", String::from_utf8_lossy(data)); }
    fn on_closed(&self, reason: &str) { eprintln!("closed: {reason}"); }
}

let wanted = PortSettings { baud: 9600, parity: Parity::Even, ..Default::default() };
let (session, outcome) = connect(
    "console.example.net",
    DEFAULT_PORT,
    &wanted.into(),
    Duration::from_secs(3),
    Arc::new(Print),
)?;

// What the peer said it applied, not what was asked for:
assert_eq!(outcome.settings.parity(), Some(Parity::Even));
session.write(b"\r")?;
```

## Why it is a crate and not a module

RFC 2217 is the **intersection** of two protocols, and it is the only
thing that needs both.

| | belongs to |
|---|---|
| `IAC` framing, `IAC SB … IAC SE` subnegotiation, the de-framer | Telnet — `coqui-telnet` |
| what a data bit, a parity mode or a stop bit *is*; the byte sink; the local-device and raw-socket transports | serial ports — `coqui-serial` |
| COM-PORT-OPTION: the command table, the four SET-* encoders, the NOTIFY-* decoder, the negotiation loop, and RFC 2217's numeric value tables | here |

Those two libraries do not depend on each other, and neither has any
reason to. Putting this client inside either would end that — a Telnet
library that links a COM-port opener, or a serial library that links a
Telnet parser — so the intersection is its own crate and both arrows
point into it.

That is also why the wire encodings live here rather than on the enums
they encode. `Parity::Even` is a fact about a serial line; `3` is what
one Telnet option calls it. `parity_to_wire`, `data_bits_to_wire`,
`stop_bits_to_wire` and their inverses are free functions on
`coqui-serial`'s types, usable on their own if you are speaking the
protocol some other way.

## The part that is easy to get wrong

**A peer that ignores the option is an error, not a downgrade.**
`connect` performs the whole handshake before it returns: `IAC WILL
COM-PORT-OPTION`, the peer's `IAC DO` in reply, the four SET-*
subnegotiations, and their NOTIFY-* acknowledgements. A peer that refuses
or never answers gets you an `Err`, never a working byte pipe that
quietly negotiated nothing — because a caller who asked for a baud rate
would otherwise never learn it did not get one.

**The value tables are tables, not arithmetic.** Parity EVEN is 3, MARK
is 4; 1.5 stop bits is 3, sorting *after* two. A value outside the table
decodes to `None` rather than the nearest legal guess, and
`NegotiatedSettings` keeps the raw byte so you can still show it.

**Escaping is `escape`, never `escape_nvt`.** A serial line carries an
arbitrary byte stream, so the NVT rule that turns a bare `CR` into `CR
NUL` would inject a NUL into a line that never asked for one — the
opposite of the choice an interactive Telnet client makes.

## What a successful negotiation proves

That the peer's Telnet engine accepted COM-PORT-OPTION and acknowledged
the values requested. **Not** that a UART on the far end was
reconfigured: an access server may be driving a pty, a loopback or a real
device, and nothing in the wire protocol distinguishes them. Treat the
outcome as the peer's claim about its own configuration.

## What it does not do

- **No `SET-CONTROL`, `LINESTATE`/`MODEMSTATE`, `PURGE-DATA` or
  `SIGNATURE`.** RFC 2217 defines more than the four settings implemented
  here. Flow control in particular is why `RequestedSettings` has four
  fields where `PortSettings` has five — a field that is never sent is
  worse than an absent one.
- **No general Telnet option negotiation.** It answers option 44 and
  ignores every other option a peer proposes rather than refusing it.
- **No liveness guarantee from `close()`.** It stops the reader thread
  and waits, but only for a bounded time. A caller that frees something
  the sink reaches needs its own flag, checked before every callback.

## Licence

MIT OR Apache-2.0, at your option.
