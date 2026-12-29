# coqui-serial

A serial console, wherever it actually is: a local `COM3`, or a raw socket
to a terminal server. One settings vocabulary, one byte-sink trait, and a
signature that refuses to accept a setting it cannot apply.

```rust
use std::sync::Arc;
use coqui_serial::{ByteSink, DataBits, Parity, PortSettings, tcp};

struct Print;
impl ByteSink for Print {
    fn on_bytes(&self, data: &[u8]) { print!("{}", String::from_utf8_lossy(data)); }
    fn on_closed(&self, reason: &str) { eprintln!("closed: {reason}"); }
}

// 9600 7E1 — spelled once, and taken by whatever can honour it.
let settings = PortSettings {
    baud: 9600,
    data_bits: DataBits::Seven,
    parity: Parity::Even,
    ..Default::default()
};

// A socket has no line discipline, so this signature has no place to put
// `settings` — deliberately. See below.
let session = tcp::connect("console.example.net", 7003, Arc::new(Print))?;
session.write(b"\r")?;
```

## Two transports, one shape

| module | opens | feature |
|---|---|---|
| `device` | a local `COM*` / `/dev/tty*` port | `serial` |
| `tcp` | a raw socket to a console server | `tcp` (default) |

Both push bytes the same way — a reader thread calling your `ByteSink` —
so the code above them does not branch on which one it got.

A third way exists, and deliberately in a separate crate: **an RFC 2217
client** — a socket that first *negotiates* the line settings with the far
end and checks the acknowledgement. RFC 2217 is Telnet plus one option
code, so it needs a Telnet implementation as well as this vocabulary. Such
a client is built on this crate; this crate is not built on it, and does
not link a Telnet parser.

## The part that is easy to get wrong

**A setting that is carried but never applied.** `tcp::connect` takes no
`PortSettings` at all, and that is the whole point: a TCP socket has no
line discipline, so there is nothing for a baud rate to act on, and a
signature that accepted one would read as a promise. `device::open` does
take them, and there the operating system programs an actual UART.

**The vocabulary is wider than any one transport.** `Parity::Mark`/`Space`
and `StopBits::OnePointFive` are genuine serial framings that a typical
platform serial API has no variant for, so `device` degrades them and says
so in its own documentation. They are still in the enums, because a
protocol that carries settings over a network can carry them — the numeric
encoding for that is the protocol's own business, not this crate's, and
lives with the protocol.

## Features

The default build is std-only and pulls in nothing.

- `tcp` *(default)* — the raw-socket transport. No dependencies.
- `serial` — the local-device transport. Pulls in `serialport`.

A consumer that only wants a network console takes the default and never
compiles a device opener; one that only wants the settings vocabulary
takes `default-features = false` and links nothing at all.

## What it does not do

- **No protocol.** Nothing here negotiates, handshakes or frames. `tcp`
  carries bytes and says so.
- **No enumeration.** Listing the ports on a machine is the platform
  crate's job and it already does it.
- **No liveness guarantee from `close()`.** It stops the reader thread and
  waits, but only for a bounded time. A caller that frees something the
  sink reaches needs its own flag, checked before every callback. The
  alternative is an unbounded join, which is an unbounded hang the first
  time a handle does not unblock.

## Licence

MIT OR Apache-2.0, at your option.
