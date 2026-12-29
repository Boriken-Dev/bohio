# coqui-vnc

VNC for clients, as a Rust library: the RFB protocol from the first byte to the last, without input or output of its own, and a
client on Tokio streams above it.

```rust,no_run
use coqui_vnc::{Answer, Client, Credentials, Event, Host, Key, LoginOptions, Options, Question};

/// Answers what the login asks.
struct Me;

impl Host for Me {
    async fn answer(&mut self, question: &Question) -> Answer {
        match question {
            Question::Credentials { .. } => Answer::LogIn(Credentials::new("ana", "secret")),
            // Nothing is wrong with the certificate. Otherwise a person has to look at it.
            Question::Certificate { problem: None, .. } => Answer::Trust,
            _ => Answer::Decline,
        }
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let stream = tokio::net::TcpStream::connect("desktop.example:5900").await?;
    let login = LoginOptions::new("desktop.example");
    let mut client = Client::connect(stream, login, Options::new(), &mut Me).await?;
    let controls = client.controls();
    while let Some(event) = client.next_event().await? {
        if let Event::Updated(parts) = event {
            controls.act(|desktop| {
                let picture = desktop.picture();
                println!("{parts:?} of {} by {}", picture.width(), picture.height());
                desktop.key(Key::new(0xff0d), true);
                desktop.key(Key::new(0xff0d), false);
            });
        }
    }
    Ok(())
}
```

Any stream that Tokio can read and write will do: TCP, a tunnel, a WebSocket's. Without Tokio, `Login` and `Connection` take the
bytes that came and give those that are to be sent.

## What it can do

| | |
|---|---|
| Pictures | Raw, CopyRect, RRE, CoRRE, Hextile, Zlib, Tight with JPEG, TRLE, ZRLE; pixels of 8, 16 and 32 bits, and palettes |
| Logins | none, VNC password, TLS with a certificate (VeNCrypt), RSA-AES with 128 and 256 bits, Diffie-Hellman, MS-Logon II |
| Clipboard | text in Unicode, formatted text, HTML and pictures where the server has the extended clipboard, Latin-1 elsewhere |
| Sound | what a QEMU machine plays |
| Input | keys by symbol and by scancode, nine buttons, a pointer that moves by steps |
| Desktop | its size and screens, also to change them; its name, the pointer's picture, the lamps of the keyboard, the bell |
| Machine | shutdown, reboot and reset, with XVP |
| Flow | fences, continuous updates |
| Your own | an `Extension` reads and writes messages and encodings that are not in this list |

What a server cannot do is said by `Session::supports`, and what depends on it answers with `Error::Unsupported`.

TLS without a certificate is never used, and `Error::NoCommonSecurity` says when a server has nothing else. MS-Logon II protects
nothing and has to be allowed.

## What was tried

Against Xvnc of TigerVNC 1.16.2 with six kinds of security, and QEMU 10.2.2 with and without TLS: the picture, keys, the
clipboard, resizing and QEMU's sound. Against the Screen Sharing of macOS 15.7: the login with a user's name and password
(Diffie-Hellman) and the picture. `tools/live.sh` starts the first two and `tests/live.rs` talks to them. Every encoding is
also held against frames that another encoder wrote.

Never tried against a server: MS-Logon II, XVP, video. Those are written from descriptions and tested against
the other side as the tests play it.

There is no server in it yet.

## Features

`tokio` (on) has the client.

A certificate is checked by the operating system, or against what the program names, by
[coqui-sslcontext](https://github.com/Boriken-Dev/coqui-sslcontext). On Android the program has to set the system's check up first,
as [rustls-platform-verifier](https://github.com/rustls/rustls-platform-verifier#android) says.

## Licence

[MPL-2.0](LICENSE). [NOTICE.md](NOTICE.md) names what is not ours.
