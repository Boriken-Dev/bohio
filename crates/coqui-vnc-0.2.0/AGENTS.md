# coqui-vnc: the API

RFB (VNC) for clients. No unsafe code, no environment variables, no I/O outside `Client`. Everything is at the crate's root.

```rust
// On a Tokio stream (feature `tokio`)
impl<S: AsyncRead + AsyncWrite + Unpin> Client<S> {
    async fn connect(stream: S, login: LoginOptions, options: Options, host: &mut impl Host) -> Result<Client<S>, Error>;
    fn controls(&self) -> Controls;                                  // Clone + Send, works from any thread
    fn is_encrypted(&self) -> bool;
    async fn next_event(&mut self) -> Result<Option<Event>, Error>;  // cancel-safe; also sends; None: closed
    async fn close(self) -> Result<(), Error>;
}
impl Controls { fn act<T>(&self, act: impl FnOnce(&mut Session) -> T) -> T; }
trait Host: Send { async fn answer(&mut self, question: &Question) -> Answer; fn accepted(&mut self) {} }
enum Answer { Trust, LogIn(Credentials), Decline }
enum Question { Certificate { certificates /* DER, its own first */, problem: Option<String> },
                ServerKey { key, fingerprint }, Credentials { username: bool, protected: bool } }

// The login
LoginOptions::new(server_name).tls(Tls).shared(bool /* true */).sign_in(SignIn /* Any, Password, Account */).exposed_password(bool /* false */).timeout(Duration /* 30 s */)
enum Tls { Never, Preferred(Trust) /* default: System */, Required(Trust) }
enum Trust { System, Roots(..), Bundle(PathBuf), Certificate(..), .. }   // coqui-sslcontext's; Trust::roots_from_pem(&[u8])

// What is asked for; the defaults are in brackets
Options::new().pixel_format(BGRX).encodings(Encoding::ALL).quality(None: no JPEG).compression(None).resize(true).cursor(true)
    .relative_pointer(false).keyboard(true).clipboard(Formats::TEXT).clipboard_limit(16 MiB).sound(None).video(false)
    .power(true).continuous(false).automatic(true: asks for the next update by itself).max_pixels(1 << 26).extension(…)
Options::basic(encodings)   // nothing but these, in the server's own pixels

// The desktop
impl Session {
    fn picture(&self) -> &Picture;  fn name(&self) -> &str;  fn screens(&self) -> &[Screen];
    fn supports(&self, Feature) -> bool;  fn tally(&self) -> &BTreeMap<i32, u64>;   // rectangles by encoding
    fn unsent(&self) -> usize;                                                      // bytes waiting to be sent
    fn request_update(&mut self, incremental: bool);
    fn key(&mut self, Key, down: bool);  fn pointer(&mut self, x, y, Buttons);  fn move_pointer(&mut self, right, down, Buttons);
    fn offer_clipboard(&mut self, Vec<ClipboardItem>);
    fn request_clipboard(&mut self, Formats) -> Result<(), Error>;
    fn start_sound(&mut self, SoundFormat) -> Result<(), Error>;  fn stop_sound(&mut self) -> Result<(), Error>;
    fn resize(&mut self, width, height) -> Result<(), Error>;  fn set_screens(…) -> Result<(), Error>;
    fn power(&mut self, Power) -> Result<(), Error>;
    fn send(&mut self, &[u8]);                                                      // an extension's message, as it is
}
impl Picture { fn width(&self) -> u16; fn height(&self) -> u16; fn pixels(&self) -> &[u8]; fn row(&self, x, y, width) -> &[u8]; }

enum Event { Updated(Vec<Rect>), Resized { width, height, screens }, ResizeAnswered(ResizeAnswer), Cursor(Cursor),
             RelativePointer(bool), Name(String), Lamps(Lamps), Bell, Clipboard(Clipboard), Sound(Sound), Supports(Feature),
             PowerRefused, Video(Video), Extension { … } }

// Without I/O: Login until is_done, then Connection
Login::new(LoginOptions): receive(&[u8]), take_output(), question(), trust(), log_in(&Credentials), closed()
Connection::new(login, options): receive(&[u8]), take_output(), next_event(), session(), session_mut(), close()
```

`Error`, `Event`, `Question`, `Trust`, `Encoding`, `Feature`, `Clipboard`, `ClipboardItem`, `ResizeAnswer`, `Sound` and `Power` are
`#[non_exhaustive]`.

## What to watch for

- **Pixels are BGRA**, blue first, whatever the server sends, and rows follow each other without a gap. A cursor's are too.
- **`Event::Updated` comes when a whole update is in the picture.** Between two of them the picture may hold half of one.
- **Nothing is read or sent while nobody waits in `next_event`**, also not what `Controls` has done.
- `Controls::act` holds a lock that `next_event` needs. Do not wait inside it, and do not call it from inside itself.
- A server that takes nothing lets `unsent` grow; the crate does not stop a program that goes on.
- After `Resized` the picture has what both sizes share, and black elsewhere: `request_update(false)` fetches all of it.
- From an accepted login (`Host::accepted`) to the desktop it may take a minute: macOS starts a session for an account that has
  none. One it cannot start a session for gets a desktop of 0 by 0 and no picture.
- `resize` and the like answer `Unsupported` until the server has said that it can. Some say so with their first update alone.
- `Question::Credentials { protected: false, .. }` means that whoever listens can read or try out the password.
- Text on a clipboard is Unicode only with `Feature::ExtendedClipboard`; elsewhere what is not in Latin-1 becomes `?`.

## Tests

`cargo test`; `tests/live.rs` needs servers, which `tools/live.sh` starts, and `VNC_LIVE` for the address of one:
`cargo test --test live -- --ignored`.
