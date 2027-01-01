//! A real node on loopback, in the test's own process, and an app's side of the core.

#![allow(dead_code)]

pub mod kept;
pub mod sftp;
pub mod ssh;
pub mod vnc;

use std::collections::VecDeque;
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use bohio::config::{GuiConfig, LinkConfig, ListenConfig, NodeConfig, Span};
use bohio::gui::{Capabilities, Changes, Desktop, DesktopState, Frame, GuiError, Pointer};
use bohio::listen;
use bohio::node::{MemoryGrants, MemoryKeys, Node};
use bohio::policy::{Grant, Permission};
use bohio_api::guatiao::Bytes;
use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::sound::{SoundFormat, SoundHeard, SoundPacket, SoundSession, SoundWanted};
use bohio_api::video::{VideoFormat, VideoPacket, VideoSeen, VideoSession, VideoWanted};
use bohio_api::vocab;
use bohio_api::{ClipboardContents, ClipboardFormat, ClipboardFormats, ClipboardItem};
use bohio_app::model::{
    Area, Clip, Ending, Event, Locks, Open, Question, Reply, Settings, Surface,
};
use bohio_app::{BohioApp, Session};
use bohio_proto::gui::{Display, DisplayId, InputEvent, Rect};
use cabuya::auth::{Identity, Method};
use coqui_peer::PeerId;

pub const WAIT: Duration = Duration::from_secs(20);

/// A shell every machine these tests run on has.
pub const SHELL: &str = if cfg!(windows) { "cmd" } else { "sh" };
/// A line that makes it print [`NEEDLE`], which the line itself does not hold.
pub const SAY: &str = if cfg!(windows) {
    "set /a 40000+2345\r"
} else {
    "echo $((40000+2345))\r"
};
pub const NEEDLE: &str = "42345";
pub const LEAVE: &str = "exit 3\r";

/// A node on a port of its own, ended with the test.
pub struct TestNode {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    pub port: u16,
    pub id: PeerId,
    keys: Arc<MemoryKeys>,
    grants: Arc<MemoryGrants>,
}

impl TestNode {
    pub fn start(carrier: &str, proof_timeout: Duration) -> Self {
        Self::with(carrier, proof_timeout, None)
    }

    /// A node whose desktop is `desktop`.
    pub fn showing(desktop: &Arc<Painted>) -> Self {
        Self::with("tcp", Duration::from_secs(10), Some(Arc::clone(desktop)))
    }

    pub fn with(carrier: &str, proof_timeout: Duration, desktop: Option<Arc<Painted>>) -> Self {
        let config = NodeConfig {
            link: LinkConfig {
                proof_timeout: Span(proof_timeout),
                ..LinkConfig::default()
            },
            gui: GuiConfig {
                enabled: desktop.is_some(),
                ..GuiConfig::default()
            },
            ..NodeConfig::default()
        };
        let identity = Identity::generate(Method::DEFAULT).expect("an identity");
        let id = identity.peer_id();
        let (keys, grants) = (Arc::new(MemoryKeys::new()), Arc::new(MemoryGrants::new()));
        let mut node = Node::new(config.clone(), identity, keys.clone(), grants.clone())
            .expect("the node is built")
            .with_path(std::env::var_os("PATH").unwrap_or_default());
        if let Some(desktop) = desktop {
            node = node.with_desktop(desktop);
        }
        let entry = ListenConfig {
            endpoint: format!("{carrier}://127.0.0.1:0"),
            ..ListenConfig::default()
        };
        let listening =
            listen::bind(&entry, &config.link.settings(), None).expect("the listener binds");
        let bound = listening.address().clone();
        let bound = bound.to_string();
        let port = bound
            .trim_end_matches('/')
            .rsplit_once(':')
            .and_then(|(_, port)| port.parse().ok())
            .unwrap_or_else(|| panic!("{bound} names a port"));
        let stop = Arc::new(AtomicBool::new(false));
        let thread = thread::spawn({
            let stop = Arc::clone(&stop);
            move || {
                let _ = Arc::new(node).serve_listening(&listening, &stop);
            }
        });
        Self {
            stop,
            thread: Some(thread),
            port,
            id,
            keys,
            grants,
        }
    }

    pub fn tcp() -> Self {
        Self::start("tcp", Duration::from_secs(10))
    }

    pub fn address(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }

    pub fn end(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }

    /// Lets `app` do what `allow` names.
    pub fn admit(&self, app: &App, allow: impl IntoIterator<Item = Permission>) {
        self.admit_peer(app.core.client_id(), allow);
    }

    pub fn admit_peer(&self, peer: PeerId, allow: impl IntoIterator<Item = Permission>) {
        self.keys.accept(peer);
        self.grants.set(peer, Grant::allowing(allow));
    }

    /// Lets `app` have it connect to what `rules` match, and nothing else.
    pub fn admit_forwarding(&self, app: &App, rules: &[String]) {
        let peer = app.core.client_id();
        self.keys.accept(peer);
        let grant = Grant::allowing([Permission::ForwardConnect]).with_connect(rules.to_vec());
        self.grants.set(peer, grant);
    }
}

impl Drop for TestNode {
    fn drop(&mut self) {
        self.end();
    }
}

/// An app: a core with a key of its own, in a folder that goes with the test.
pub struct App {
    pub core: BohioApp,
    pub settings: Settings,
    /// The samples it has played, which reach no loudspeaker.
    pub played: Arc<Mutex<Vec<u8>>>,
    _folder: tempfile::TempDir,
}

struct Played(Arc<Mutex<Vec<u8>>>);

impl bohio_app_sound::Plays for Played {
    fn play(&mut self, samples: &[u8]) {
        self.0.lock().expect("whole").extend(samples);
    }

    fn silence(&mut self, _frames: u64) {}

    fn broken(&self) -> Option<String> {
        None
    }
}

/// Decodes [`Film`]s, which are not coded at all.
struct Plain {
    pictures: Vec<bohio_app_video::Picture>,
}

impl bohio_app_video::Decoders for Plain {
    fn codecs(&self) -> Vec<String> {
        vec![PLAIN.to_owned()]
    }

    fn open(&self, format: &VideoFormat) -> Result<Box<dyn bohio_app_video::Decodes>, String> {
        assert_eq!(format.codec, PLAIN);
        Ok(Box::new(Plain {
            pictures: Vec::new(),
        }))
    }
}

impl bohio_app_video::Decodes for Plain {
    fn give(&mut self, packet: VideoPacket) -> Result<(), String> {
        let [width, height, blue, green, red] = packet.data.0[..] else {
            return Err("it is torn".to_owned());
        };
        let pixels = usize::from(width) * usize::from(height);
        self.pictures.push(bohio_app_video::Picture {
            width: width.into(),
            height: height.into(),
            bgra: [blue, green, red, 255].repeat(pixels),
        });
        Ok(())
    }

    fn newest(&mut self, _wait: Duration) -> Result<Option<bohio_app_video::Picture>, String> {
        let newest = self.pictures.pop();
        self.pictures.clear();
        Ok(newest)
    }

    fn wants_key(&mut self) -> bool {
        false
    }
}

impl App {
    pub fn new() -> Self {
        Self::with(|_, settings| settings)
    }

    /// An app whose settings are what `set` makes of the usual ones and the folder.
    pub fn with(set: impl FnOnce(&Path, Settings) -> Settings) -> Self {
        let plain = Plain {
            pictures: Vec::new(),
        };
        Self::made(plain, set, false)
    }

    /// One whose caller reads the sound, in place of a loudspeaker.
    pub fn calling() -> Self {
        let plain = Plain {
            pictures: Vec::new(),
        };
        Self::made(plain, |_, settings| settings, true)
    }

    /// One that decodes video with `videos`, in place of the test's own codec.
    pub fn decoding(videos: impl bohio_app_video::Decoders + 'static) -> Self {
        Self::made(videos, |_, settings| settings, false)
    }

    fn made(
        videos: impl bohio_app_video::Decoders + 'static,
        set: impl FnOnce(&Path, Settings) -> Settings,
        caller_plays: bool,
    ) -> Self {
        let folder = tempfile::tempdir().expect("a folder");
        let key: PathBuf = folder.path().join("made").join("bohio.key");
        // A file of its own, or the one of whoever runs the test would count.
        let config = folder.path().join("bohio-app.cfg");
        std::fs::write(&config, "").expect("written");
        let settings =
            Settings::new(key).collection(folder.path().join("collection.sqlite3"), Some(config));
        let settings = set(folder.path(), settings);
        let played = Arc::<Mutex<Vec<u8>>>::default();
        let heard = Arc::clone(&played);
        let core = BohioApp::new(&settings).expect("a core").videos(videos);
        let core = if caller_plays {
            core.caller_plays()
        } else {
            core.speakers(move |rate, channels| {
                assert_eq!((rate, channels), (48_000, 2));
                Ok(Box::new(Played(Arc::clone(&heard))))
            })
        };
        Self {
            core,
            settings,
            played,
            _folder: folder,
        }
    }

    /// Opens `surface` of `node`, trusted by its id, and waits until it is open.
    pub fn opened(&self, node: &TestNode, surface: Surface) -> Opened<'_> {
        let request = Open::new(node.address(), surface).node(node.id.to_string());
        let mut opened = self.begin(request);
        opened.until("it opens", |heard| heard.opened);
        opened
    }

    pub fn begin(&self, request: Open) -> Opened<'_> {
        self.hears(self.core.open(request).expect("it begins"))
    }

    pub fn hears(&self, id: u64) -> Opened<'_> {
        Opened {
            app: self,
            id,
            session: self.core.session(id).expect("the session"),
            heard: Heard::default(),
        }
    }

    /// How opening `surface` of `node` ended.
    pub fn refused(&self, node: &TestNode, surface: Surface) -> (Ending, String) {
        let request = Open::new(node.address(), surface).node(node.id.to_string());
        let mut opened = self.begin(request);
        let ended = opened.ended();
        assert!(!opened.heard.opened);
        ended
    }
}

pub fn terminal() -> Surface {
    shell(Some(SHELL), None)
}

pub fn shell(shell: Option<&str>, term: Option<&str>) -> Surface {
    Surface::Terminal {
        shell: shell.map(str::to_owned),
        folder: None,
        term: term.map(str::to_owned),
        columns: None,
        rows: None,
    }
}

pub fn desktop(display: Option<&str>) -> Surface {
    Surface::Desktop {
        display: display.map(str::to_owned),
    }
}

/// Across and down.
pub type Pair = (u32, u32);

/// What the app heard of one session.
#[derive(Default, Debug)]
pub struct Heard {
    pub opened: bool,
    pub controls: bool,
    pub clipboard: bool,
    pub resizes: bool,
    pub breaks: bool,
    pub view_only: bool,
    /// How often it said that something else was copied there.
    pub clipboard_changes: usize,
    pub bells: usize,
    /// Whether it has sound, and whether that was said to be played, each time.
    pub sound: bool,
    pub playing: Vec<bool>,
    pub name: Option<String>,
    pub locks: Option<Locks>,
    /// The machine's pointer: its size, where it points and its pixels.
    pub pointer: Option<(Pair, Pair, Vec<u8>)>,
    pub output: String,
    pub size: (u32, u32),
    pub changed: Vec<Area>,
    pub notices: Vec<String>,
    pub copied: Vec<Clip>,
    /// The questions, by their numbers.
    pub asked: Vec<(u64, Question)>,
    /// The vaults the answer to the last question can be kept in.
    pub vaults: Vec<String>,
    pub from_vault: bool,
    pub withdrawn: Vec<u64>,
    /// The id the node proved.
    pub node: Option<String>,
    pub ended: Option<(Ending, Option<i32>, String)>,
}

/// A session, watched by the one reader its app has.
pub struct Opened<'a> {
    pub app: &'a App,
    pub id: u64,
    pub session: Arc<Session>,
    pub heard: Heard,
}

impl Opened<'_> {
    pub fn listen(&mut self, wait: Duration) {
        for event in self.app.core.events(wait) {
            assert_eq!(event.session(), self.id);
            let heard = &mut self.heard;
            assert!(heard.ended.is_none(), "after its end: {event:?}");
            match event {
                Event::Asked {
                    number,
                    question,
                    keepable,
                    vaults,
                    from_vault,
                    ..
                } => {
                    heard.vaults = vaults;
                    heard.from_vault = from_vault;
                    assert_eq!(keepable, question.identity.is_some());
                    heard.asked.push((number, question));
                }
                Event::Withdrawn { number, .. } => heard.withdrawn.push(number),
                Event::Opened {
                    node,
                    controls,
                    clipboard,
                    resizes,
                    breaks,
                    view_only,
                    ..
                } => {
                    heard.opened = true;
                    (heard.breaks, heard.view_only) = (breaks, view_only);
                    heard.node = node;
                    (heard.controls, heard.clipboard) = (controls, clipboard);
                    heard.resizes = resizes;
                }
                Event::Output { data, .. } => {
                    heard.output.push_str(&String::from_utf8_lossy(&data.0));
                }
                Event::Picture {
                    width,
                    height,
                    changed,
                    ..
                } => {
                    heard.size = (width, height);
                    heard.changed.push(changed);
                }
                Event::ClipboardChanged { .. } => heard.clipboard_changes += 1,
                Event::Bell { .. } => heard.bells += 1,
                Event::Sound { playing, .. } => heard.playing.push(playing),
                Event::Screen {
                    name, locks, sound, ..
                } => (heard.name, heard.locks, heard.sound) = (name, locks, sound),
                Event::Pointer {
                    width,
                    height,
                    hot_x,
                    hot_y,
                    rgba,
                    ..
                } => heard.pointer = Some(((width, height), (hot_x, hot_y), rgba.0)),
                Event::Notice { words, .. } => heard.notices.push(words),
                Event::Copied { clip, .. } => heard.copied.push(clip),
                Event::Ended {
                    ending,
                    code,
                    words,
                    ..
                } => heard.ended = Some((ending, code, words)),
                other => panic!("{other:?}"),
            }
        }
    }

    pub fn until(&mut self, what: &str, done: impl Fn(&Heard) -> bool) {
        let until = Instant::now() + WAIT;
        while !done(&self.heard) {
            assert!(Instant::now() < until, "{what}: {:?}", self.heard);
            self.listen(Duration::from_millis(50));
        }
    }

    /// The connection it makes to `machine`, whose reads have a limit.
    pub fn arrives(&mut self, machine: &TcpListener) -> TcpStream {
        machine.set_nonblocking(true).expect("a listener that asks");
        let mut came = None;
        let until = Instant::now() + WAIT;
        while came.is_none() {
            assert!(Instant::now() < until, "nobody comes: {:?}", self.heard);
            came = machine.accept().ok();
            self.listen(Duration::from_millis(10));
        }
        let (stream, _) = came.expect("it came");
        stream.set_nonblocking(false).expect("a stream that waits");
        stream.set_read_timeout(Some(WAIT)).expect("a limit");
        stream
    }

    /// Answers the question about the node, the only one there is.
    pub fn trust(&self, always: bool) {
        let (number, question) = &self.heard.asked[0];
        let shown = question.identity.as_ref().expect("who it says it is");
        let reply = Reply::trusting(&shown.fingerprint, always);
        self.session.answer(*number, reply).expect("it waits");
    }

    pub fn type_in(&mut self, line: &str) {
        self.session.write(line.as_bytes()).expect("it is taken");
    }

    pub fn ended(&mut self) -> (Ending, String) {
        self.until("it ends", |heard| heard.ended.is_some());
        let (ending, _, words) = self.heard.ended.clone().unwrap();
        (ending, words)
    }

    /// The whole picture, as BGRA.
    pub fn picture(&self, width: u32, height: u32) -> Vec<u8> {
        let mut pixels = vec![0; (width * height * 4) as usize];
        let whole = Area {
            x: 0,
            y: 0,
            width,
            height,
        };
        self.session
            .read_picture(whole, width as usize * 4, &mut pixels)
            .expect("the picture is read");
        pixels
    }

    /// Waits until it shows display `id` of `desktop` as it is.
    pub fn shows(&mut self, desktop: &Painted, id: &str, width: u32, height: u32) {
        self.until("the size is told", |heard| heard.size == (width, height));
        let mut wanted = Vec::new();
        for y in 0..height {
            for x in 0..width {
                let [r, g, b] = desktop.pixel(id, x, y);
                wanted.extend([b, g, r, 255]);
            }
        }
        let until = Instant::now() + WAIT;
        while self.picture(width, height) != wanted {
            assert!(Instant::now() < until, "the picture is not the desktop's");
            self.listen(Duration::from_millis(20));
        }
    }
}

pub const WIDE: u32 = 90;
pub const HIGH: u32 = 70;

/// A desktop in memory: two displays, the second one half the size, and a
/// record of what was done to it.
#[derive(Default)]
pub struct Painted {
    /// Squares painted over the first picture.
    pub painted: Mutex<Vec<(Rect, [u8; 3])>>,
    pub done: Mutex<Vec<InputEvent>>,
    pub clipboard: Mutex<String>,
    /// What its clipboard holds in its formats; it has only text while there is none.
    pub clips: Option<Mutex<Vec<ClipboardItem>>>,
    /// What each who listens to it hears; nobody can while there is none.
    pub tune: Option<Vec<u8>>,
    /// Sound sent one step at a time. Used in place of `tune` while there is one.
    pub feed: Option<SoundFeed>,
    /// Its picture as video; it sends none while there is none.
    pub film: Option<Film>,
    /// What happened since it was last asked; it tells nothing while there is none.
    pub news: Option<Mutex<Changes>>,
    /// How its pointer looks.
    pub pointer: Mutex<Option<Pointer>>,
    /// The sizes its displays were asked to have.
    pub sizes: Mutex<Vec<(DisplayId, Pair)>>,
}

/// The one codec of the videos here.
const PLAIN: &str = "plain";

/// A video somebody can watch, and what they are given next.
#[derive(Clone, Default)]
pub struct Film(Arc<Mutex<Vec<VideoSeen>>>);

impl Film {
    /// Shows a picture of one colour from here on.
    pub fn show(&self, width: u8, height: u8, [red, green, blue]: [u8; 3]) {
        self.send(vec![width, height, blue, green, red]);
    }

    /// Sends `data` as the next packet.
    pub fn send(&self, data: Vec<u8>) {
        let mut seen = VideoSeen::default();
        seen.packets.push(VideoPacket {
            at_us: 0,
            key: true,
            data: Bytes(data),
        });
        self.0.lock().unwrap().push(seen);
    }
}

impl VideoSession for Film {
    fn format(&self) -> Result<VideoFormat, ProviderError> {
        Ok(VideoFormat::new(PLAIN, 16, 16))
    }

    fn read(&self, wait_ms: u64) -> Result<VideoSeen, ProviderError> {
        let mut waiting = self.0.lock().unwrap();
        if waiting.is_empty() {
            drop(waiting);
            thread::sleep(Duration::from_millis(wait_ms.min(5)));
            return Ok(VideoSeen::default());
        }
        Ok(waiting.remove(0))
    }
}

/// What a [`SoundFeed`] gives, one piece at a time.
pub enum SoundStep {
    /// Samples at the feed's rate and channel count.
    Samples(Vec<u8>),
    /// Nothing, for this many frames.
    Quiet(u64),
    /// What the next samples use.
    Format(u32, u16),
}

/// Sound a test desktop sends, one step at a time, in the order they were added.
#[derive(Clone)]
pub struct SoundFeed {
    format: Arc<Mutex<SoundFormat>>,
    steps: Arc<Mutex<VecDeque<SoundStep>>>,
}

impl SoundFeed {
    /// Sound at `rate` frames a second of `channels` samples each, with nothing queued.
    pub fn at(rate: u32, channels: u16) -> Self {
        Self {
            format: Arc::new(Mutex::new(SoundFormat {
                codec: vocab::sound::PCM_S16LE.to_owned(),
                rate: rate.into(),
                channels: channels.into(),
                scope: None,
            })),
            steps: Arc::default(),
        }
    }

    /// Queues `step` after what is already there.
    #[must_use]
    pub fn then(self, step: SoundStep) -> Self {
        self.steps.lock().unwrap().push_back(step);
        self
    }
}

impl SoundSession for SoundFeed {
    fn format(&self) -> Result<SoundFormat, ProviderError> {
        Ok(self.format.lock().unwrap().clone())
    }

    fn read(&self, wait_ms: u64) -> Result<SoundHeard, ProviderError> {
        let step = self.steps.lock().unwrap().pop_front();
        let Some(step) = step else {
            thread::sleep(Duration::from_millis(wait_ms.min(50)));
            return Ok(SoundHeard::default());
        };
        let mut heard = SoundHeard::default();
        match step {
            SoundStep::Format(rate, channels) => {
                let format = SoundFormat {
                    codec: vocab::sound::PCM_S16LE.to_owned(),
                    rate: rate.into(),
                    channels: channels.into(),
                    scope: None,
                };
                *self.format.lock().unwrap() = format.clone();
                heard.format = Some(format);
            }
            SoundStep::Samples(data) => {
                let channels = self.format.lock().unwrap().channels as usize;
                let frame = (channels * 2).max(1);
                heard.packets.push(SoundPacket {
                    at_us: 0,
                    frames: (data.len() / frame) as u64,
                    data: Bytes(data),
                });
            }
            SoundStep::Quiet(frames) => {
                heard.packets.push(SoundPacket {
                    at_us: 0,
                    frames,
                    data: Bytes(Vec::new()),
                });
            }
        }
        Ok(heard)
    }
}

/// Somebody who hears a tune once.
struct Tune(Mutex<Option<Vec<u8>>>);

impl SoundSession for Tune {
    fn format(&self) -> Result<SoundFormat, ProviderError> {
        Ok(SoundFormat {
            codec: vocab::sound::PCM_S16LE.to_owned(),
            rate: 48_000,
            channels: 2,
            scope: None,
        })
    }

    fn read(&self, _wait_ms: u64) -> Result<SoundHeard, ProviderError> {
        let mut heard = SoundHeard::default();
        if let Some(data) = self.0.lock().unwrap().take() {
            heard.packets.push(SoundPacket {
                at_us: 0,
                frames: data.len() as u64 / 4,
                data: Bytes(data),
            });
        }
        Ok(heard)
    }
}

impl Painted {
    pub fn pixel(&self, display: &str, x: u32, y: u32) -> [u8; 3] {
        let painted = self.painted.lock().unwrap();
        let over = painted
            .iter()
            .rev()
            .find(|(at, _)| x >= at.x && x < at.x + at.width && y >= at.y && y < at.y + at.height);
        match over {
            Some((_, color)) if display == "0" => *color,
            _ => [x as u8, y as u8, 40 + display.len() as u8],
        }
    }

    pub fn wait_for(&self, what: &str, done: impl Fn(&[InputEvent]) -> bool) {
        let until = Instant::now() + WAIT;
        while !done(&self.done.lock().unwrap()) {
            assert!(
                Instant::now() < until,
                "{what}: {:?}",
                self.done.lock().unwrap()
            );
            thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Desktop for Painted {
    fn state(&self) -> Result<DesktopState, GuiError> {
        let display = |id: &str, x, width, height| Display {
            id: DisplayId(id.to_owned()),
            name: None,
            primary: id == "0",
            x,
            y: 0,
            width,
            height,
            scale: 1.0,
            rotation: None,
        };
        let displays = vec![
            display("0", 0, WIDE, HIGH),
            display("side", WIDE as i32, WIDE / 2, HIGH / 2),
        ];
        Ok(DesktopState::new(true, Some(false), displays))
    }

    fn capture(&self, display: &DisplayId, region: Option<Rect>) -> Result<Frame, GuiError> {
        let whole = if display.0 == "0" {
            Rect::new(0, 0, WIDE, HIGH)
        } else {
            Rect::new(0, 0, WIDE / 2, HIGH / 2)
        };
        let part = region.unwrap_or(whole);
        let mut rgb = Vec::new();
        for y in part.y..part.y + part.height {
            for x in part.x..part.x + part.width {
                rgb.extend(self.pixel(&display.0, x, y));
            }
        }
        Frame::new(part.width, part.height, rgb)
    }

    fn input(&self, events: &[InputEvent]) -> Result<u32, GuiError> {
        self.done.lock().unwrap().extend_from_slice(events);
        Ok(events.len() as u32)
    }

    fn cursor(&self) -> Option<(DisplayId, i32, i32)> {
        None
    }

    fn clipboard_text(&self) -> Result<String, GuiError> {
        Ok(self.clipboard.lock().unwrap().clone())
    }

    fn set_clipboard_text(&self, text: &str) -> Result<(), GuiError> {
        text.clone_into(&mut self.clipboard.lock().unwrap());
        Ok(())
    }

    fn clipboard_formats(&self) -> Result<ClipboardFormats, GuiError> {
        let clips = self.clips.as_ref().expect("it said so").lock().unwrap();
        let format = |item: &ClipboardItem| ClipboardFormat::new(&item.format, None);
        Ok(ClipboardFormats::new(1, clips.iter().map(format).collect()))
    }

    fn clipboard(&self, formats: Vec<String>, limit: u64) -> Result<ClipboardContents, GuiError> {
        let clips = self.clips.as_ref().expect("it said so").lock().unwrap();
        Ok(ClipboardContents::within(1, &clips, &formats, limit))
    }

    fn set_clipboard(&self, items: Vec<ClipboardItem>) -> Result<Vec<String>, GuiError> {
        let taken = items.iter().map(|item| item.format.clone()).collect();
        *self.clips.as_ref().expect("it said so").lock().unwrap() = items;
        Ok(taken)
    }

    fn changes(&self) -> Option<Changes> {
        let news = self.news.as_ref()?;
        Some(std::mem::take(&mut *news.lock().unwrap()))
    }

    fn pointer_picture(&self) -> Result<Option<Pointer>, GuiError> {
        Ok(self.pointer.lock().unwrap().clone())
    }

    fn resize(&self, display: &DisplayId, width: u32, height: u32) -> Result<bool, GuiError> {
        let mut sizes = self.sizes.lock().unwrap();
        sizes.push((display.clone(), (width, height)));
        Ok(false)
    }

    fn capabilities(&self) -> Capabilities {
        let mut can = Capabilities::new("painted", true, true, true);
        can.sound = self.tune.is_some() || self.feed.is_some();
        can.video = self.film.is_some();
        can.news = self.news.is_some();
        can.resize = self.news.is_some();
        can.clipboard_formats = self.clips.is_some();
        can
    }

    fn sound(&self, _wanted: SoundWanted) -> Result<Object<dyn SoundSession>, GuiError> {
        if let Some(feed) = &self.feed {
            return Ok(feed.clone().into_object());
        }
        Ok(Tune(Mutex::new(self.tune.clone())).into_object())
    }

    fn video(&self, wanted: VideoWanted) -> Result<Object<dyn VideoSession>, GuiError> {
        assert_eq!(wanted.codecs, [PLAIN]);
        Ok(self.film.clone().expect("it has one").into_object())
    }
}

pub const ALL: [Permission; 3] = [
    Permission::GuiView,
    Permission::GuiInput,
    Permission::GuiClipboard,
];
