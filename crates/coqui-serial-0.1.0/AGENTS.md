# `coqui-serial` — agent header

Two ways to reach a serial console — a local device and a raw socket —
behind one settings vocabulary and one byte-sink trait. Owns the
vocabulary, the two transports, and the one encoding it genuinely needs
(`serialport`'s enums). Owns no network protocol, no configuration format,
no URI parsing and no application concepts.

## The shape

```
ByteSink { on_bytes(&[u8]); on_closed(&str) }     // implemented by the caller

PortSettings { baud, data_bits, parity, stop_bits, flow_control }
DataBits / Parity / StopBits / FlowControl        // the vocabulary, no encodings

device::open(device, &PortSettings, sink)   -> DeviceSession    (feature "serial")
tcp::connect(host, port, sink)              -> TcpSession       (feature "tcp")

testing::{run_loopback(port), run_pair(a, b)}        // blocking servers, all interfaces
testing::{serve_loopback(listener), serve_pair(la, lb)}  // on listeners you hold (bind port 0)

<session>::write(&[u8]) / <session>::close()
join_with_timeout(handle, timeout)          // unconditional; see below
```

Every session owns a reader thread. `write` is callable from any thread;
`on_bytes` is called on the reader's.

## What is deliberately elsewhere

**RFC 2217 is not here.** A socket that negotiates the line settings with
the far end is Telnet plus one option code, and it needs a Telnet
implementation this crate has no other use for. An RFC 2217 client is a
separate crate, built on this one and on a Telnet library; neither of those
two depends on the other, and that is the point. If a change would make
this crate name a Telnet crate — even as an optional dependency — it is
the wrong change.

**The wire encodings went with it.** `DataBits`, `Parity` and `StopBits`
say what a serial line *is*; the numeric code one of them takes inside a
particular protocol's subnegotiation belongs to that protocol. So there is
no `to_wire()`/`from_wire()` on these enums any more, and the only
encoding left here is the `From<X> for serialport::X` set — this crate's
own, for the port it opens itself.

**Serial-over-WebSocket is not here either.** That belongs to a separate
crate downstream of this one, which has a second consumer and a dialect
trait of its own.

## Three invariants, each with a failure mode

**1. A transport that cannot apply a setting does not accept one.**
`tcp::connect` takes no `PortSettings`. This is the crate's central
honesty rule and it is enforced by the signature, not by a comment: a
socket has no line discipline, and `connect(host, port, &settings, sink)`
would read to every caller as "these are applied". The symptom of getting
this wrong is a user whose `baud=9600` does nothing and no diagnostic
anywhere saying so.

**2. The enums carry values this crate's own transport cannot honour.**
`Parity::Mark`/`Space` and `StopBits::OnePointFive` are real framings with
no `serialport` equivalent, so `device` degrades them to `None`/`One` — a
real loss, named in the conversion's own doc rather than hidden. They stay
in the vocabulary because a network protocol built on it can carry them.
Deleting them to match what `device` supports would silently narrow every
consumer.

**3. `join_with_timeout` is unconditional and public, and there is exactly
one copy.** It was three byte-identical copies once. Do not re-gate it on
a feature: a consumer taking this crate with `default-features = false`
(for the vocabulary alone, or to keep MPL-2.0 `serialport` unlinked) still
needs it for its own sessions, and a gate makes that build fail to link.

## `close()` is bounded, and is therefore not a liveness guarantee

Every `close()` sets a stop flag and waits up to 500ms for the reader
thread. It will return with that thread still running rather than hang.

So a caller that frees or invalidates anything the sink reaches needs its
own guard — a flag the sink checks before every callback, cleared *before*
`close()` is called. That shape is deliberately the caller's: only the
caller knows what the sink points at. The alternative was tried, as an
unconditional join, and became an unconditional hang in teardown the first
time an underlying handle did not unblock.

The reader loops use a short read timeout rather than a blocking read for
the same reason — it is the only thing that lets the loop notice the stop
flag in bounded time. `tcp` additionally shuts down the socket's read
half, which wakes a blocked read immediately; a serial handle has no
equivalent, so `device` waits out its timeout.

## No unit tests here, and that is a fact about the code

`cargo test` in this crate runs **zero** tests. Both transports open real
handles — a COM port, a socket — so neither can be exercised without an
endpoint, and the only unit tests this crate ever had were assertions
about RFC 2217's value tables, which left with the tables. The crate doc's
example is a doctest and does run.

Do not read that as "untested and therefore free to change". It means the
proof is elsewhere: `tcp` is exercised end to end by consumers against the
`testing` loopback and pair, and `device` has never been run against real hardware at
all (see below). A change here is checked by a consumer's live run, not by
`cargo test`.

## Features, and why `serial` is not one of the defaults

The default build is std-only with no dependencies: the vocabulary,
`ByteSink`, `join_with_timeout` and the plain-socket transport. `serial`
adds the platform serial crate, whose licence is weak-copyleft —
linkable, but not something to impose on a consumer who only wanted a
socket. A consumer that wants only the vocabulary takes
`default-features = false` and links nothing at all.

Adding an unconditional dependency undoes both properties at once. Check
what a default build pulls in before adding anything to `Cargo.toml`.

## What is proven

- **The byte path, through `tcp`**: sessions run end to end by consumers
  against a loopback/pair bridge — open, send, receive, close — including
  a genuine two-independent-endpoint round trip.
- **Not proven: the local-device path against hardware.** No real serial
  port has been opened by this code, on any platform. Every setting in
  `PortSettings` is therefore carried and converted but never observed to
  take effect on a physical line.
- A clean `tcp` round trip proves nothing about framing. A socket has no
  baud rate, no parity bit and no shift register, so the two claims must
  never be conflated in a report.

## The `serialbridge` example

`cargo run --example serialbridge -- loopback|pair|serial` is the command line
over `testing`, plus a `serial` mode that bridges a real port (needs
`--features serial`). It is an example, not a binary: the crate ships no
program. Its `testing` tests bind port 0 on 127.0.0.1 and never open a serial
port.
