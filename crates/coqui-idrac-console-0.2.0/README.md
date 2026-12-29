# coqui-idrac-console

The virtual console of a Dell iDRAC9, the one its web pages open in a browser, and its virtual media, as a Rust library.

```rust
use coqui_idrac_console::{Console, ConsoleEvent, Session, Trust, certificate, coqui_vnc};

let shown = certificate("idrac.example", 443, &Trust::System).await?;
let trust = match shown.problem {
    None => Trust::System,
    // Here a person looks at the certificate and says that it is the right one.
    Some(_) => Trust::Certificate(shown.certificate),
};
let web = Session::login("idrac.example", 443, "root", "secret", &trust).await?;
let mut console = Console::open(&web).await?;
let controls = console.controls();
while let Some(event) = console.next_event().await? {
    if let ConsoleEvent::Desktop(coqui_vnc::Event::Updated(parts)) = event {
        controls.act(|desktop| println!("{parts:?} of {} pixels", desktop.picture().pixels().len() / 4));
    }
}
console.close().await?;
web.logout().await?;
```

## What a console is

VNC, in the messages of a WebSocket. Around it are:

- a web login, which gives two tokens that open one console, once: the first goes into the address of the WebSocket, the
  second is asked for inside, and until it is answered nothing else comes;
- messages of the vendor's own between those of VNC, also in the middle of its login: who has the console, the server's power,
  the end.

[`docs/ehtml5.md`](docs/ehtml5.md) describes all of it, and [`docs/vmedia.md`](docs/vmedia.md) virtual media, which has nothing
of VNC. The library [`coqui-vnc`](https://github.com/Boriken-Dev/coqui-vnc) does the VNC.

## What to know before using it

- **Say goodbye.** A controller has six consoles and *one* place for virtual media. As it leaves the factory it never takes one
  back that was left without a goodbye, and the seventh login gets nothing. `Console::close` and `VmediaSession::close` say it;
  a console that is dropped tries to. `Session::reclaim_oem_sessions` clears what is left over, and throws out whoever is using
  a console.
- **A second console gets no picture** while somebody else has the first, and no error: only `ConsoleEvent::SessionShared`.
- **Most controllers have a certificate of their own making.** `certificate` shows it, before anything is sent.
- **The controller locks the server's desktop** when the last console closes, by pressing Windows+L, while its setting
  `AutoOSLockGroup.1.AutoOSLockState` is on. A Linux text console shows `^[l` then.
- **It has one size and one pixel format**, and no clipboard.

## What was tried

On a PowerEdge R440 with an iDRAC9 7.00.00.184:

- this library: the login, the picture, the goodbye. The rest is tested against a controller that the tests play.
- an earlier, unpublished form of it: these, and keys, the pointer, and a CD given to the server.

The Python programs in `examples/`, which share no code with the library, do the same.

Never tried on a real one: disks that are not a CD, the server ejecting a medium, unplugging the keyboard with
`ClientOp::UsbReset`, sharing a console, `ClientOp::PowerOperation`, `ClientOp::SetBootDevice`.

## Examples

`screenshot` writes a console's picture into a file; `map_iso` gives the server a file as its CD. Both read `IDRAC_HOST`,
`IDRAC_USER`, `IDRAC_PASSWORD` and `IDRAC_TRUST`; `examples/support/mod.rs` says how.

## Licence

[MPL-2.0](LICENSE). Dell and iDRAC are trademarks of Dell Inc., which has nothing to do with this library.
