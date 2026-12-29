# coqui-telnet

Telnet's wire format and its option negotiation, as a library. No I/O, no
threads, no runtime — bytes in, events out.

```rust
use coqui_telnet::{cmd, opt, Decoder, Event, Negotiator};

let mut decoder = Decoder::new();
let mut negotiator = Negotiator::new();
negotiator.accept_remote(opt::SUPPRESS_GO_AHEAD);

let mut reply = Vec::new();
for event in decoder.feed(&[cmd::IAC, cmd::WILL, opt::SUPPRESS_GO_AHEAD, b'h', b'i']) {
    match event {
        Event::Negotiation { command, option } => {
            let _ = negotiator.receive(command, option, &mut reply);
        }
        Event::Data(bytes) => { /* terminal payload */ }
        _ => {}
    }
}
assert_eq!(reply, vec![cmd::IAC, cmd::DO, opt::SUPPRESS_GO_AHEAD]);
```

## What it is for

Telnet (RFC 854, STD 8) turns up in more places than interactive login:
RFC 2217 serial console control is Telnet plus one option code, and
console servers, switches, PDUs and MUDs all speak it. The part they
share is the part that is here.

Two layers, kept separate because they are separate:

| | what it does |
|---|---|
| `Decoder`, `escape`, `escape_nvt`, `negotiation`, `subnegotiation` | **framing** — `IAC` escapes commands out of a transparent byte stream, `IAC SB … IAC SE` carries an option's own sub-language |
| `Negotiator` | **option negotiation** — the RFC 1143 state machine for `WILL`/`WONT`/`DO`/`DONT` |

## The two things that are easy to get wrong

**Answering.** An option request that is ignored leaves the peer waiting.
Some servers do not print a login prompt until they have an answer, so
the symptom is a connection that looks dead. `Negotiator` answers every
request exactly once — `WONT`/`DONT` for anything it was not told to
accept — and stays silent on *confirmations*, which is the other half of
the rule and the half that loops forever when it is wrong. That is what
RFC 1143 is for, and it is implemented here rather than approximated.

**Carriage return.** Before `BINARY` is negotiated the stream is an NVT,
where a `CR` must be followed by `LF` or `NUL`. A terminal sends a bare
`CR` when the user presses Enter, so `escape_nvt` sends it as `CR NUL`.
Skip that and Enter silently does nothing against a real `telnetd`.

## What it does not do

- **No I/O.** The caller owns the socket, the reader thread and the retry
  policy.
- **No option semantics beyond the switch.** It tracks whether
  `TERMINAL-TYPE` is on; what to put inside its subnegotiation is the
  caller's, because that differs per option.
- **No `LINEMODE`.** Refusing it (the default for anything not named)
  leaves the server doing the line discipline, which is what a
  character-at-a-time client wants.
- **No encryption, and no pretence of any.** Telnet has none. RFC 4248's
  security considerations put it plainly: the user's identity, their
  password and then the whole session are "exposed without any
  protection". Anything built on this owes its user a warning that says
  so.

## Licence

MIT OR Apache-2.0, at your option.
