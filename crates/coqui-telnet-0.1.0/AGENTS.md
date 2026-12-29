# `coqui-telnet` — agent header

Telnet (RFC 854) framing and option negotiation. **No I/O, no threads, no
dependencies** — that is a hard property, not an incidental one; see "The
one hard constraint" below before adding anything to `Cargo.toml`.

## The shape

```
Decoder::feed(&[u8]) -> Vec<Event>      // Data | Negotiation | Subnegotiation | Command
escape(&[u8]) -> Vec<u8>                // IAC doubling only        (BINARY)
escape_nvt(&[u8]) -> Vec<u8>            // IAC doubling + CR -> CR NUL (NVT)
negotiation(command, option) -> [u8; 3]
subnegotiation(option, body) -> Vec<u8>

Negotiator::{offer_local, accept_remote}          // policy: what we agree to
Negotiator::{request_local, request_remote}       // send WILL / DO
Negotiator::{disable_local, disable_remote}       // send WONT / DONT
Negotiator::receive(command, option, &mut out) -> Option<Change>
Negotiator::{local_enabled, remote_enabled, enabled_local, enabled_remote}
```

`cmd::*` are the command bytes (240–255), `opt::*` the option codes, and
`opt::name(code)` gives the registered name for a log line.

## Three invariants, each of which has a failure mode

**1. Never answer a confirmation.** `receive` replies to a *request* and
stays silent on the reply to one's own request. Both halves are required:
skip the first and a peer hangs waiting; skip the second and two polite
implementations negotiate forever. This is why the state machine is RFC
1143's Q method with the queued-opposite states rather than a pair of
booleans — the "opposite" states exist for a disable requested while an
enable is still unanswered, and `a_disable_queued_behind_an_unanswered_
enable_waits_its_turn` is the test that pins it.

**2. Everything is refused by default.** An option must be named through
`offer_local`/`accept_remote` before this agrees to it. Agreeing to an
option nobody implements is worse than refusing: the peer then waits for
subnegotiations that never arrive, and the connection *looks* fine.

**3. `escape_nvt`, not `escape`, until `BINARY` is negotiated.** RFC 854
requires a `CR` to be followed by `LF` or `NUL`, and a terminal sends a
bare `CR` for Enter. The symptom of using the wrong one is that Enter
does nothing and the session reads as hung. The opposite mistake matters
too: a byte stream that is *not* a terminal — a serial console, say —
must use `escape`, or a NUL is injected into a line that never asked for
one.

## Tests assert RFC byte layouts, not this crate's own encoder

Deliberate, and worth keeping. A test that round-trips an encoder through
its own decoder passes with both halves wrong in the same direction,
which is exactly the bug that survives to meet a real server. So the
expectations are literal byte sequences from the RFCs' own worked
examples — RFC 1073's `IAC SB NAWS 0 80 0 24 IAC SE`, RFC 1091's
`IBM-3278-2` reply — and from IANA's option numbers.

`decoder_survives_every_split_point_of_one_message` is the one to keep if
any go: it re-feeds the same message split at **every** byte boundary,
because the hand-picked-split version of that test passes while a split
between `IAC` and `SE` still wedges the parser.

## The one hard constraint: no dependencies, no I/O

Both halves matter.

**No I/O** is what makes the crate usable at all. Its consumers pump
sockets in different ways — one blocks a reader thread on a cloned
handle, another negotiates synchronously before handing off — and a crate
that owned the socket would fit neither. This is also the concrete reason
the widely used `telnet` crate was not adopted here: its `read` and
`write` both take `&mut self` on the one object that owns the only stream
handle, so a reader thread parked in `read()` under a mutex blocks every
keystroke until output arrives.

**No dependencies** keeps it linkable from anywhere, including plugins
loaded into a host process where a shared crate pulling in application
state would be a problem. It also means this is worth something on its
own: a Telnet layer for anyone who wants one.

## What is proven

- **Live, against Linux `telnetd`**: full option exchange (server `ECHO`
  + `SUPPRESS-GO-AHEAD`, client `SUPPRESS-GO-AHEAD` + `TERMINAL-TYPE` +
  `NAWS`), a nonce echoed by a shell on the far end, `$TERM` carrying a
  nonce value that could only have arrived through the `TERMINAL-TYPE`
  subnegotiation, and `stty size` reporting the geometry sent over
  `NAWS`.
- **Live, against `ser2net`** (the reference RFC 2217 access server), as
  the framing under a COM-PORT-OPTION client: the option accepted and all
  four `NOTIFY-*` acknowledgements decoded.
- Not proven: `BINARY` in either direction, and every option this crate
  names but no consumer has yet negotiated.
