//! A machine that speaks RDP, in the test's own process: the server of `ironrdp-server` on a loopback port, with TLS,
//! network level authentication, a painted display, and handlers that write down what reaches them.

use std::net::{Ipv4Addr, SocketAddr};
use std::num::{NonZeroU16, NonZeroUsize};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use ironrdp_cliprdr::backend::{ClipboardMessage, CliprdrBackend, CliprdrBackendFactory};
use ironrdp_cliprdr::pdu::{
    ClipboardFormat, ClipboardFormatId, ClipboardGeneralCapabilityFlags, FileContentsRequest,
    FileContentsResponse, FormatDataRequest, FormatDataResponse, LockDataId,
};
use ironrdp_egfx::pdu::{CapabilitiesAdvertisePdu, CapabilitySet};
use ironrdp_egfx::server::{GraphicsPipelineHandler, GraphicsPipelineServer};
use ironrdp_rdpsnd::pdu::{AudioFormat, WaveFormat};
use ironrdp_rdpsnd::server::{
    NegotiatedFormat, RdpsndError, RdpsndServerHandler, RdpsndServerMessage, RdpsndTransport,
};
use ironrdp_server::{
    BitmapUpdate, CliprdrServerFactory, Credentials, DesktopSize, DisplayUpdate, EgfxServerMessage,
    GfxContext, GfxDvcBridge, GfxServerFactory, GfxServerHandle, KeyboardEvent, MouseEvent,
    PixelFormat, RdpServer, RdpServerDisplay, RdpServerDisplayUpdates, RdpServerInputHandler,
    ServerEvent, ServerEventSender, ServerResult, SoundServerFactory,
};
use sha2::{Digest as _, Sha256};
use tokio::net::TcpListener;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls;

pub const USER: &str = "ana";
pub const PASSWORD: &str = "correct horse";

/// The colour the desktop is painted with at first: blue, green, red and a fourth byte.
pub const GROUND: [u8; 4] = [200, 120, 40, 255];

/// How long a test waits for what should happen at once.
pub const WAIT: Duration = Duration::from_secs(20);

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What reached the machine, a line each.
#[derive(Debug, Default)]
pub struct Log {
    lines: Mutex<Vec<String>>,
    added: Condvar,
}

impl Log {
    fn add(&self, line: String) {
        lock(&self.lines).push(line);
        self.added.notify_all();
    }

    pub fn lines(&self) -> Vec<String> {
        lock(&self.lines).clone()
    }

    /// Waits until `enough` of the lines so far, and gives them.
    pub fn until(&self, enough: impl Fn(&[String]) -> bool) -> Vec<String> {
        let (lines, late) = self
            .added
            .wait_timeout_while(lock(&self.lines), WAIT, |lines| !enough(lines))
            .unwrap_or_else(PoisonError::into_inner);
        assert!(!late.timed_out(), "the machine got only {:#?}", *lines);
        lines.clone()
    }

    /// Waits for a line that begins with `start`.
    pub fn has(&self, start: &str) -> String {
        let lines = self.until(|lines| lines.iter().any(|line| line.starts_with(start)));
        let found = lines.iter().find(|line| line.starts_with(start));
        found.cloned().unwrap_or_default()
    }
}

#[derive(Default)]
struct Pipeline(Mutex<Option<GfxServerHandle>>);

// The server it holds has no `Debug`.
impl std::fmt::Debug for Pipeline {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Pipeline")
    }
}

/// What the server's handlers share with the test.
#[derive(Debug, Clone, Default)]
struct Shared {
    log: Arc<Log>,
    events: Arc<Mutex<Option<UnboundedSender<ServerEvent>>>>,
    /// The text on the machine's clipboard.
    clipboard: Arc<Mutex<String>>,
    /// The graphics pipeline of the connection being served.
    graphics: Arc<Pipeline>,
}

impl Shared {
    fn tell(&self, event: ServerEvent) {
        let events = lock(&self.events);
        let sender = events.as_ref().expect("the server gave its sender");
        sender.send(event).expect("the server runs");
    }
}

struct Input(Shared);

impl RdpServerInputHandler for Input {
    fn keyboard(&mut self, event: KeyboardEvent) {
        self.0.log.add(format!("key {event:?}"));
    }

    fn mouse(&mut self, event: MouseEvent) {
        self.0.log.add(format!("mouse {event:?}"));
    }
}

/// A rectangle of one colour.
pub fn paint(x: u16, y: u16, width: u16, height: u16, colour: [u8; 4]) -> DisplayUpdate {
    let data: Vec<u8> = colour
        .iter()
        .copied()
        .cycle()
        .take(usize::from(width) * usize::from(height) * 4)
        .collect();
    DisplayUpdate::Bitmap(BitmapUpdate {
        x,
        y,
        width: NonZeroU16::new(width).expect("a width"),
        height: NonZeroU16::new(height).expect("a height"),
        format: PixelFormat::BgrA32,
        data: data.into(),
        stride: NonZeroUsize::new(usize::from(width) * 4).expect("a row"),
    })
}

type Updates = Arc<tokio::sync::Mutex<UnboundedReceiver<DisplayUpdate>>>;

struct Display {
    shared: Shared,
    size: DesktopSize,
    updates: Updates,
    resize: UnboundedSender<DisplayUpdate>,
}

struct Painting {
    first: Option<DisplayUpdate>,
    updates: Updates,
}

#[async_trait::async_trait]
impl RdpServerDisplayUpdates for Painting {
    async fn next_update(&mut self) -> ServerResult<Option<DisplayUpdate>> {
        if let Some(first) = self.first.take() {
            return Ok(Some(first));
        }
        Ok(self.updates.lock().await.recv().await)
    }
}

#[async_trait::async_trait]
impl RdpServerDisplay for Display {
    async fn size(&mut self) -> DesktopSize {
        self.size
    }

    async fn request_initial_size(&mut self, client: DesktopSize) -> DesktopSize {
        self.size = client;
        client
    }

    async fn updates(
        &mut self,
        _: ironrdp_server::DisplayContext,
    ) -> ServerResult<Box<dyn RdpServerDisplayUpdates>> {
        let DesktopSize { width, height } = self.size;
        Ok(Box::new(Painting {
            first: Some(paint(0, 0, width, height, GROUND)),
            updates: Arc::clone(&self.updates),
        }))
    }

    fn request_layout(&mut self, layout: ironrdp_displaycontrol::pdu::DisplayControlMonitorLayout) {
        let Some(monitor) = layout.monitors().first() else {
            return;
        };
        let (width, height) = monitor.dimensions();
        self.shared.log.add(format!("layout {width}x{height}"));
        self.size = DesktopSize {
            width: u16::try_from(width).expect("a width"),
            height: u16::try_from(height).expect("a height"),
        };
        let _ = self.resize.send(DisplayUpdate::Resize(self.size));
    }
}

#[derive(Debug)]
struct Clipboard(Shared);

ironrdp_core::impl_as_any!(Clipboard);

impl CliprdrBackend for Clipboard {
    fn temporary_directory(&self) -> &str {
        "."
    }

    fn client_capabilities(&self) -> ClipboardGeneralCapabilityFlags {
        ClipboardGeneralCapabilityFlags::USE_LONG_FORMAT_NAMES
    }

    fn on_ready(&mut self) {
        self.0.log.add("clipboard ready".to_owned());
    }

    fn on_request_format_list(&mut self) {}

    fn on_process_negotiated_capabilities(&mut self, _: ClipboardGeneralCapabilityFlags) {}

    fn on_remote_copy(&mut self, available: &[ClipboardFormat]) {
        let formats: Vec<u32> = available.iter().map(|format| format.id().value()).collect();
        self.0.log.add(format!("clipboard offered {formats:?}"));
    }

    fn on_format_data_request(&mut self, request: FormatDataRequest) {
        self.0
            .log
            .add(format!("clipboard wanted {}", request.format.value()));
        let text = lock(&self.0.clipboard).clone();
        let response = FormatDataResponse::new_unicode_string(&text);
        self.0
            .tell(ServerEvent::Clipboard(ClipboardMessage::SendFormatData(
                response,
            )));
    }

    fn on_format_data_response(&mut self, response: FormatDataResponse<'_>) {
        let text = response.to_unicode_string().expect("text");
        self.0.log.add(format!("clipboard data {text:?}"));
    }

    fn on_file_contents_request(&mut self, _: FileContentsRequest) {}

    fn on_file_contents_response(&mut self, _: FileContentsResponse<'_>) {}

    fn on_lock(&mut self, _: LockDataId) {}

    fn on_unlock(&mut self, _: LockDataId) {}
}

struct ClipboardFactory(Shared);

impl CliprdrBackendFactory for ClipboardFactory {
    fn build_cliprdr_backend(&self) -> Box<dyn CliprdrBackend> {
        Box::new(Clipboard(self.0.clone()))
    }
}

impl ServerEventSender for ClipboardFactory {
    fn set_sender(&mut self, sender: UnboundedSender<ServerEvent>) {
        *lock(&self.0.events) = Some(sender);
    }
}

impl CliprdrServerFactory for ClipboardFactory {}

/// The sound a machine of these tests sends.
#[derive(Debug)]
struct Sound {
    shared: Shared,
    formats: Vec<AudioFormat>,
}

impl RdpsndServerHandler for Sound {
    fn get_formats(&self) -> &[AudioFormat] {
        &self.formats
    }

    fn choose_format<'a>(
        &mut self,
        common: &'a [NegotiatedFormat],
    ) -> Option<&'a NegotiatedFormat> {
        common.first()
    }

    fn start(&mut self, _: &NegotiatedFormat) -> Result<(), Box<dyn RdpsndError>> {
        self.shared.log.add("sound started".to_owned());
        Ok(())
    }

    fn stop(&mut self) {}
}

struct SoundFactory {
    shared: Shared,
    transport: RdpsndTransport,
}

impl ServerEventSender for SoundFactory {
    fn set_sender(&mut self, sender: UnboundedSender<ServerEvent>) {
        *lock(&self.shared.events) = Some(sender);
    }
}

impl SoundServerFactory for SoundFactory {
    fn build_backend(&self) -> Box<dyn RdpsndServerHandler> {
        Box::new(Sound {
            shared: self.shared.clone(),
            formats: vec![AudioFormat {
                format: WaveFormat::PCM,
                n_channels: 2,
                n_samples_per_sec: 44_100,
                n_avg_bytes_per_sec: 176_400,
                n_block_align: 4,
                bits_per_sample: 16,
                data: None,
            }],
        })
    }

    fn transport(&self) -> RdpsndTransport {
        self.transport
    }
}

/// Writes down what the client says on the graphics pipeline channel.
struct Graphics(Shared);

impl GraphicsPipelineHandler for Graphics {
    fn capabilities_advertise(&mut self, pdu: &CapabilitiesAdvertisePdu) {
        for offered in &pdu.0 {
            self.0
                .log
                .add(format!("graphics offered {:?}", offered.parsed()));
        }
    }

    fn on_ready(&mut self, _: &CapabilitySet) {
        self.0.log.add("graphics ready".to_owned());
    }

    fn on_frame_ack(&mut self, frame: u32, _: u32, _: u32) {
        self.0.log.add(format!("graphics acknowledged {frame}"));
    }
}

struct GraphicsFactory(Shared);

impl ServerEventSender for GraphicsFactory {
    fn set_sender(&mut self, sender: UnboundedSender<ServerEvent>) {
        *lock(&self.0.events) = Some(sender);
    }
}

impl GfxServerFactory for GraphicsFactory {
    fn build_gfx_handler(&self, _: GfxContext) -> Box<dyn GraphicsPipelineHandler> {
        Box::new(Graphics(self.0.clone()))
    }

    fn build_server_with_handle(&self, ctx: GfxContext) -> Option<(GfxDvcBridge, GfxServerHandle)> {
        let server = GraphicsPipelineServer::new(self.build_gfx_handler(ctx));
        let handle = Arc::new(Mutex::new(server));
        *lock(&self.0.graphics.0) = Some(Arc::clone(&handle));
        Some((GfxDvcBridge::new(Arc::clone(&handle)), handle))
    }
}

/// How a machine is set up.
#[derive(Default)]
pub struct Options {
    /// Whether it sends the picture with the codec both sides know, which loses a little of the colours.
    pub codec: bool,
    pub sound_over_dynamic: bool,
    /// Whether it opens the graphics pipeline channel to a client that asks for it.
    pub graphics: bool,
}

enum Order {
    /// Ends the connection being served without a word.
    Cut,
    /// Stops the whole server from reading and writing for so long.
    Stall(Duration),
}

pub struct Machine {
    pub port: u16,
    /// Of its certificate, as the setting names it.
    pub fingerprint: String,
    shared: Shared,
    display: UnboundedSender<DisplayUpdate>,
    orders: UnboundedSender<Order>,
}

impl Machine {
    pub fn new() -> Self {
        Self::with(Options::default())
    }

    pub fn with(options: Options) -> Self {
        let own = rcgen::generate_simple_self_signed(["127.0.0.1".to_owned()]).unwrap();
        let mut fingerprint = String::from("sha256:");
        for byte in Sha256::digest(own.cert.der()) {
            fingerprint.push_str(&format!("{byte:02x}"));
        }
        #[allow(
            deprecated,
            reason = "the workspace's TLS is ring, whose provider is not replaced yet"
        )]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let key = rustls::pki_types::PrivatePkcs8KeyDer::from(own.signing_key.serialize_der());
        let tls = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![own.cert.der().clone()], key.into())
            .unwrap();
        let public_key = own.signing_key.public_key_raw().to_vec();

        let shared = Shared::default();
        let (display, updates) = unbounded_channel();
        let (orders, mut ordered) = unbounded_channel();
        let (port, listening) = std::sync::mpsc::channel();
        let theirs = shared.clone();
        let resize = display.clone();
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async move {
                let loopback = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
                let listener = TcpListener::bind(loopback).await.unwrap();
                port.send(listener.local_addr().unwrap().port()).unwrap();
                let builder = RdpServer::builder()
                    .with_addr(loopback)
                    .with_hybrid(TlsAcceptor::from(Arc::new(tls)), public_key)
                    .with_input_handler(Input(theirs.clone()))
                    .with_display_handler(Display {
                        shared: theirs.clone(),
                        size: DesktopSize {
                            width: 1024,
                            height: 768,
                        },
                        updates: Arc::new(tokio::sync::Mutex::new(updates)),
                        resize,
                    })
                    .with_honor_client_desktop_size(Some(DesktopSize {
                        width: 8192,
                        height: 8192,
                    }))
                    .with_cliprdr_factory(Some(Box::new(ClipboardFactory(theirs.clone()))))
                    .with_sound_factory(Some(Box::new(SoundFactory {
                        shared: theirs.clone(),
                        transport: if options.sound_over_dynamic {
                            RdpsndTransport::Dynamic
                        } else {
                            RdpsndTransport::Static
                        },
                    })))
                    .with_gfx_factory(options.graphics.then(|| {
                        Box::new(GraphicsFactory(theirs.clone())) as Box<dyn GfxServerFactory>
                    }));
                let builder = if options.codec {
                    builder
                } else {
                    builder.with_bitmap_codecs(ironrdp_pdu::rdp::capability_sets::BitmapCodecs(
                        Vec::new(),
                    ))
                };
                let mut server = builder.build();
                server.set_credentials(Some(Credentials {
                    username: USER.to_owned(),
                    password: PASSWORD.to_owned(),
                    domain: None,
                }));
                loop {
                    let stream = tokio::select! {
                        accepted = listener.accept() => accepted.unwrap().0,
                        order = ordered.recv() => match order {
                            Some(_) => continue,
                            None => return,
                        },
                    };
                    theirs.log.add("connection".to_owned());
                    let served = server.run_connection(stream);
                    let mut served = std::pin::pin!(served);
                    loop {
                        tokio::select! {
                            ended = &mut served => {
                                theirs.log.add(format!("ended {ended:?}"));
                                break;
                            }
                            order = ordered.recv() => match order {
                                Some(Order::Cut) => break,
                                Some(Order::Stall(long)) => std::thread::sleep(long),
                                None => return,
                            },
                        }
                    }
                }
            });
        });
        Self {
            port: listening.recv().expect("the server listens"),
            fingerprint,
            shared,
            display,
            orders,
        }
    }

    pub fn log(&self) -> &Log {
        &self.shared.log
    }

    /// Draws on the graphics pipeline with `draw`, and sends what that made.
    pub fn draw(&self, draw: impl FnOnce(&mut GraphicsPipelineServer)) {
        let handle = lock(&self.shared.graphics.0).clone();
        let handle = handle.expect("a graphics pipeline");
        let messages = {
            let mut server = lock(&handle);
            draw(&mut server);
            let channel = server.channel_id().expect("the channel is open");
            let drawn = server.drain_output();
            ironrdp_dvc::encode_dvc_messages(
                channel,
                drawn,
                ironrdp_svc::ChannelFlags::SHOW_PROTOCOL,
            )
            .expect("messages")
        };
        self.shared
            .tell(ServerEvent::Egfx(EgfxServerMessage::SendMessages {
                messages,
            }));
    }

    /// Changes what the display shows.
    pub fn show(&self, update: DisplayUpdate) {
        self.display.send(update).unwrap();
    }

    /// Puts `text` on the machine's clipboard and says so.
    pub fn copy(&self, text: &str) {
        text.clone_into(&mut lock(&self.shared.clipboard));
        let formats = vec![ClipboardFormat::new(ClipboardFormatId::CF_UNICODETEXT)];
        self.shared
            .tell(ServerEvent::Clipboard(ClipboardMessage::SendInitiateCopy(
                formats,
            )));
    }

    /// Asks the client for the text it offered.
    pub fn paste(&self) {
        self.shared
            .tell(ServerEvent::Clipboard(ClipboardMessage::SendInitiatePaste(
                ClipboardFormatId::CF_UNICODETEXT,
            )));
    }

    pub fn play(&self, samples: Vec<u8>) {
        self.shared
            .tell(ServerEvent::Rdpsnd(RdpsndServerMessage::Wave(samples, 0)));
    }

    pub fn cut(&self) {
        let _ = self.orders.send(Order::Cut);
    }

    pub fn stall(&self, long: Duration) {
        let _ = self.orders.send(Order::Stall(long));
    }
}
