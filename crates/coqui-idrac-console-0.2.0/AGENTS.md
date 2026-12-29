# coqui-idrac-console: the API

A client for the virtual console and virtual media of a Dell iDRAC9. Rust 1.89, Tokio, no environment variables, no unsafe
code. TLS with `rustls` and `ring`.

```rust
// Trust
enum Trust { System /* default */, Roots(..), Bundle(PathBuf), Certificate(CertificateDer /* this one or none */), .. }
struct Shown { certificate: CertificateDer<'static>, problem: Option<Problem> }  // None: `trust` vouches for it
// both are coqui-sslcontext's, by way of coqui-syshttp; a `Problem` is shown as words
async fn certificate(host: &str, port: u16, trust: &Trust) -> Result<Shown>;  // sends nothing

// The web session
impl Session {
    async fn login(host: &str, port: u16, user: &str, password: &str, trust: &Trust) -> Result<Session>;
    fn host(&self) -> &str;  fn port(&self) -> u16;  fn trust(&self) -> &Trust;  fn cookie(&self) -> &str;
    async fn mint_console_tokens(&self) -> Result<TokenPair>;
    async fn mint_vmedia_tokens(&self) -> Result<TokenPair>;
    async fn reclaim_oem_sessions(&self, user: &str, password: &str) -> Result<ReclaimReport>;  // throws people out
    async fn logout(self) -> Result<()>;
}
struct TokenPair { vcsid: String, vcsid2: String, kvmport: u16 }  // opens one console, once
struct ReclaimReport { inspected: usize, oem_found: usize, deleted: usize, refused: usize }
fn decode_token(token: &str) -> Result<Vec<u8>>;

// The console
impl Console {
    async fn open(web: &Session) -> Result<Console>;
    async fn connect(host: &str, cookie: &str, tokens: &TokenPair, trust: &Trust) -> Result<Console>;
    fn controls(&self) -> Controls;                                      // Clone + Send
    async fn next_event(&mut self) -> Result<Option<ConsoleEvent>>;      // cancel-safe; None: closed by the controller
    async fn close(self) -> Result<()>;
}
impl Controls {
    fn act<T>(&self, act: impl FnOnce(&mut coqui_vnc::Session) -> T) -> T;  // keys, pointer, picture
    fn send(&self, operation: ClientOp, arguments: &[u8]);
}
enum ConsoleEvent { Desktop(coqui_vnc::Event), HostPower(u8), SessionShared, ShuttingDown(ShutdownReason),
                    KeyboardLamps(u8), Identity { client_id: u32, privileges: u32 }, Vendor { code: u8, payload: Vec<u8> } }
struct ShutdownReason(pub u8);  // is_recoverable(): the controller only asks whether anybody is there

// Virtual media
impl media::VmediaSession {
    async fn open(web: &Session) -> Result<VmediaSession>;
    async fn map<B: msd::BlockSource>(self, source: B, geometry: msd::MediaGeometry)
        -> Result<msd::MappedMedia<S, B>, Box<msd::MapFailed<S>>>;          // the failure holds the session: close it
    async fn close(self) -> Result<()>;
}
impl media::msd::MappedMedia { async fn serve(&mut self, Option<Duration>) -> Result<ServeOutcome>;
                               async fn unmap_and_close(self) -> Result<()>; }

enum Error { Protocol(String), Auth(String), Http(String), Parse(String), Tls(String), SessionsExhausted(String), Closed,
             Vnc(coqui_vnc::Error), Io(std::io::Error) }                    // non_exhaustive
```

## What to watch for

- Nothing is sent or read while nobody waits in `next_event`. The heartbeat and the repeated requests for a picture are in it
  too, so a program that stops waiting loses its console after a while.
- `close` takes up to about three seconds. A dropped `Console` says goodbye in a task of its own: the runtime has to live on for
  as long. Without a goodbye the console stays taken.
- When the last console closes, the controller presses Windows+L on the server, unless its `AutoOSLockGroup.1.AutoOSLockState`
  is off. That is not the library's.
- `ConsoleEvent::SessionShared` means that no picture will come.
- `ClientOp::PowerOperation` and `ClientOp::SetBootDevice` act at once.
- Requests to the web pages must not run side by side: the controller answers 404 then.
- `Session::cookie` and `TokenPair` are secrets; their `Debug` shows lengths alone.
- Do not ask the console for another pixel format: it stops sending. `Console` never does.
