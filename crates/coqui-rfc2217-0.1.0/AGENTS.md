# `coqui-rfc2217` — agent header

An RFC 2217 client: COM-PORT-OPTION over Telnet, negotiated synchronously
and acknowledged by the peer before a session is reported open. Owns the
protocol and RFC 2217's value tables; owns no Telnet framing, no serial
vocabulary, no configuration format and no URI parsing.

## The shape

```
connect(host, port, &RequestedSettings, timeout, sink)
                       -> (Rfc2217Session, NegotiationOutcome)
Rfc2217Session::write(&[u8]) / ::close()
DEFAULT_PORT                                        // 2217, ser2net's convention

RequestedSettings { baud, data_bits, parity, stop_bits }   // From<PortSettings>
NegotiatedSettings { baud, data_bits, parity, stop_bits }  // raw wire bytes
NegotiatedSettings::{data_bits(), parity(), stop_bits()}   // interpreted
NegotiationOutcome { option_accepted, settings }

data_bits_to_wire / data_bits_from_wire                    // RFC 2217's tables,
parity_to_wire    / parity_from_wire                       // usable on their own
stop_bits_to_wire / stop_bits_from_wire

ByteSink, DataBits, Parity, PortSettings, StopBits         // re-exported
```

The session owns a reader thread. `write` is callable from any thread;
`on_bytes` is called on the reader's.

## Why this is not a module in one of its two dependencies

RFC 2217 is the intersection of Telnet and serial, and it is the only
thing that needs both. The Telnet library does no I/O and has no
dependencies, by its own hard constraint; the serial library owns a
vocabulary and two transports and depends on nothing. Moving this code
into either one makes that crate depend on the other — a Telnet library
linking a COM-port opener, or a serial library linking a Telnet parser —
and both of those arrows are backwards.

**Check before adding a dependency here, and before moving anything out:**
this crate depends on both parents and *nothing* depends on it except
consumers. If a change would make either parent name this crate, it is the
wrong change.

## Five invariants, each with a failure mode

**1. A refused or unanswered option is an error, not a fallback.**
`connect` returns `Err` when the peer does not send `IAC DO
COM-PORT-OPTION`. Silently degrading to a plain byte pipe would mean a
caller who asked for negotiated settings never learns it did not get them,
and the session would *look* fine.

**2. `RequestedSettings` has no flow control, deliberately.** Sending it
needs the SET-CONTROL subnegotiation, which is not implemented. The
`From<PortSettings>` conversion drops the field, and
`converting_port_settings_drops_the_flow_control_this_module_cannot_send`
pins that. Adding the field back without implementing SET-CONTROL
recreates exactly the dishonesty invariant 1 exists to prevent. This is
also why the re-export list omits `FlowControl` while carrying every other
settings type: the one value this crate cannot send is the one it does not
offer to name.

**3. Escape with `escape`, never `escape_nvt`.** A serial line carries an
arbitrary byte stream. The NVT rule that turns a bare `CR` into `CR NUL`
would inject a NUL into a line that never asked for one. This is the
opposite of the choice an interactive Telnet client makes, and it is
invisible until something on the far end parses the NUL — check the wire,
not the tests, if that is ever in doubt: a correct session sends a bare
`0d`.

**4. A wire value outside the table decodes to `None`, not a guess.**
`parity_from_wire(9)` is `None`; `NegotiatedSettings` keeps the raw byte so
a caller can still show it. RFC 2217 reserves 0 in each table for "tell me
the current value" and the registry can grow. Rounding an unknown code to
the nearest legal one would report a setting the peer never claimed.

**5. The option code is named, never spelled.** `COM_PORT_OPTION` comes
from the Telnet library's option registry, because an option number
belongs to that registry rather than to this protocol. A bare `44` in this
crate is a mistake.

## Wire tables: free functions, not a trait, and not on the enums

Two decisions, both deliberate.

**Not on the enums.** `DataBits`, `Parity` and `StopBits` are the serial
library's, and a `Parity` means the same thing to a local UART, which has
no notion of a wire code. Hanging `to_wire()` off them put one Telnet
option's byte format on a general serial type, and put it in a crate that
otherwise knows nothing about Telnet.

**Not a trait.** Rust's orphan rule permits it — a *local* trait may be
implemented for a foreign type — so this was a choice, not a constraint.
The tables are closed and defined for exactly three types, and every
caller names a concrete one: `set_datasize_cmd` takes a `DataBits`,
`set_parity_cmd` a `Parity`, each with its own command byte. There is no
generic call site for a trait to serve, so a trait would advertise an
extensibility nobody uses and cost consumers an import they can forget —
a missing `use` on a trait method reads as "this crate does not have it"
rather than "you did not import it".

## `close()` is bounded, and is therefore not a liveness guarantee

`close()` sets a stop flag, shuts down the socket's read half, and waits
up to 500ms for the reader thread. It will return with that thread still
running rather than hang.

So a caller that frees or invalidates anything the sink reaches needs its
own guard — a flag the sink checks before every callback, cleared *before*
`close()` is called. That shape is deliberately the caller's: only the
caller knows what the sink points at. The alternative was tried, as an
unconditional join, and became an unconditional hang in teardown the first
time an underlying handle did not unblock.

The reader loop uses a short read timeout rather than a blocking read for
the same reason — it is the only thing that lets the loop notice the stop
flag in bounded time.

## Tests assert RFC byte layouts, not this crate's own encoder

Deliberate. A test that round-trips an encoder through its own decoder
passes with both halves wrong in the same direction — the bug that
survives to meet a real access server. So the expectations are literal
byte sequences: `IAC SB 44 1 00 01 C2 00 IAC SE` for 115200 baud, and the
value tables copied from the RFC's own text rather than obtained by
calling the encoder.

`a_notify_split_across_two_reads_still_arrives_whole` is the one to keep
if any go: a de-framer that works on whole messages and wedges on a read
boundary between `IAC` and `SE` passes every other test here.

**None of these tests touches a socket.** They prove the encoding is
byte-correct; they cannot prove a real access server agrees. That needs a
live peer, and the two claims should never be conflated in a report.

## Not implemented, and not to be papered over

SET-CONTROL (flow control, DTR/RTS), NOTIFY-LINESTATE, NOTIFY-MODEMSTATE,
FLOWCONTROL-SUSPEND/RESUME, SET-LINESTATE-MASK/SET-MODEMSTATE-MASK,
PURGE-DATA, SIGNATURE. A peer that sends any of them is parsed and
ignored, never misread as one of the four that are implemented.

The client also answers **only** option 44 and ignores every other Telnet
option a peer proposes, rather than refusing it with `WONT`/`DONT`. The
Telnet library underneath has a state machine that would do it correctly.
This is a real gap, not a stylistic one — some peers wait for an answer
before saying anything — but adopting it changes what goes out on the wire
during a handshake, so it is its own change with its own live re-proof,
never folded into a refactor.

## What is proven

- **Live, against `ser2net`** (the reference RFC 2217 access server):
  COM-PORT-OPTION accepted, all four SET-* sent and all four NOTIFY-*
  decoded, verified with two different parameter sets so the values are
  known to traverse the wire rather than being defaulted, and confirmed by
  packet capture rather than by the client's own report. A byte round trip
  through the resulting session.
- **Not proven: any real UART.** That `ser2net` was driving a `socat` pty
  pair — a virtual endpoint with no baud rate, no parity bit and no shift
  register — so it acknowledged what it was asked because that is what its
  acknowledgement logic does. "The settings were negotiated and
  acknowledged" and "the line discipline works" are different claims and
  only the first has ever been established.
