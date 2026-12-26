//! A host's desktop: `bohio-gui/1`.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use bohio_proto::gui::{
    Ack, ClipboardGet, ClipboardHeader, ClipboardSet, CursorFrame, GuiInput, GuiOutput, GuiRequest,
    ImageHeader, Input, InputEvent, Point, Ready, Settle, State, Told, Unwatch, UpdateHeader,
    VideoPacket, Want,
};
pub use bohio_proto::gui::{Snapshot, Watch};
use bohio_proto::protocol;
pub use carried::{ClipboardContent, SoundEvent};
use coqui_transport::Channel;
pub use told::{PointerPicture, ToldInfo};
pub use video::VideoEvent;

use crate::{Error, Open};

mod carried;
mod told;
mod video;

/// What a watch's stream says next.
#[derive(Debug, Clone, PartialEq)]
pub enum WatchEvent {
    /// An update, applied to [`Gui::screen`] before this is returned.
    Update(UpdateInfo),
    /// Only the pointer moved.
    Cursor(CursorFrame),
    /// Something happened beside the picture.
    Told(ToldInfo),
}

/// An update that was applied.
#[derive(Debug, Clone, PartialEq)]
pub struct UpdateInfo {
    /// What the host said about it: the frame's size, the rectangles, the pointer, the host's level and ack delay.
    pub header: UpdateHeader,
    /// How many bytes its rectangles took.
    pub bytes: u64,
    /// Whether this side acknowledged it (see [`Gui::set_auto_ack`]).
    pub acknowledged: bool,
}

/// The frame a watch has built so far: RGB, three bytes a pixel, rows from the top.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Screen {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// `width * height * 3` bytes.
    pub rgb: Vec<u8>,
}

/// An image of the screen.
#[derive(Debug, Clone, PartialEq)]
pub struct Image {
    /// What the host said about it: the display, size, region, scale, pointer and settle.
    pub header: ImageHeader,
    /// The encoded image.
    pub bytes: Vec<u8>,
}

/// How a settle ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SettleResult {
    /// The screen stayed unchanged for the quiet time.
    pub settled: bool,
    /// How long the host waited, in milliseconds.
    pub waited_ms: u64,
}

/// An open `bohio-gui/1` stream. Every method takes `&self`, and calls from several threads do not wait for one another: a
/// viewer waits in [`Gui::next_event`] on one thread and sends input from others.
pub struct Gui {
    channel: Box<dyn Channel>,
    ready: Ready,
    state: Mutex<State>,
    next: Mutex<u64>,
    inbox: Mutex<Inbox>,
    /// Told when the inbox changed, or when nobody reads the stream any more.
    arrived: Condvar,
    /// A header whose bytes are still arriving.
    assembling: Mutex<Option<Assembly>>,
    auto_ack: AtomicBool,
    updates: AtomicU64,
    /// The most bytes of one update this side reads.
    update_limit: AtomicU64,
    /// The most bytes of one image this side reads.
    image_limit: AtomicU64,
    /// The most bytes of clipboard content this side reads at once.
    clipboard_limit: AtomicU64,
    video_limit: AtomicU64,
    /// Held while content goes to the host's clipboard.
    putting: Mutex<()>,
    #[cfg(feature = "screen")]
    screen: Mutex<bohio_transfer::screen::Compositor>,
}

/// A header that is waiting for its bytes.
#[derive(Debug)]
struct Assembly {
    header: Header,
    bytes: Vec<u8>,
    /// How many bytes it is to have.
    total: u64,
}

#[derive(Debug)]
enum Header {
    Image(ImageHeader),
    Update(UpdateHeader),
    Clipboard(ClipboardHeader),
    Told(Told),
    Video(VideoPacket),
}

impl Assembly {
    const fn new(header: Header, total: u64) -> Self {
        Self {
            header,
            bytes: Vec::new(),
            total,
        }
    }

    fn whole(self) -> Item {
        match self.header {
            Header::Image(header) => Item::Image(header, self.bytes),
            Header::Update(header) => Item::Update(header, self.bytes),
            Header::Clipboard(header) => Item::Clipboard(header, self.bytes),
            Header::Told(told) => Item::Told(told, self.bytes),
            Header::Video(packet) => Item::Video(packet, self.bytes),
        }
    }
}

/// What arrived and is not yet taken. One waiting caller at a time reads the stream, and puts here what is for another.
#[derive(Debug, Default)]
struct Inbox {
    /// A caller is reading the stream.
    reading: bool,
    /// The requests whose callers wait, oldest first.
    waiting: Vec<u64>,
    /// The requests whose callers left before the answer.
    abandoned: Vec<u64>,
    answers: Vec<(u64, Result<Item, Error>)>,
    /// For [`Gui::next_event`], oldest first.
    events: VecDeque<Result<WatchEvent, Error>>,
    /// For [`Gui::next_sound`].
    sounds: carried::Sounds,
    /// For [`Gui::next_video`].
    videos: video::Videos,
    /// Why the stream is over.
    ended: Option<Error>,
}

/// The most updates that wait for [`Gui::next_event`]. A host stops far earlier, at its `frames_in_flight`, since an
/// update is acknowledged when it is taken.
const MAX_WAITING_EVENTS: usize = 1024;

/// One complete thing the host sent.
#[derive(Debug)]
enum Item {
    /// An image or a clipboard, by its request, or an update that is larger than this side accepts. Its bytes are skipped.
    TooLarge(Option<u64>, Error),
    /// A frame without bytes after it.
    Frame(GuiOutput),
    /// An image and its bytes.
    Image(ImageHeader, Vec<u8>),
    /// An update and its bytes.
    Update(UpdateHeader, Vec<u8>),
    /// A clipboard's content and its bytes.
    Clipboard(ClipboardHeader, Vec<u8>),
    /// What happened beside the picture, and the bytes of a pointer.
    Told(Told, Vec<u8>),
    /// A coded picture and its bytes.
    Video(VideoPacket, Vec<u8>),
}

impl core::fmt::Debug for Gui {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Gui").finish_non_exhaustive()
    }
}

/// How long [`Gui::open`] waits for the host to say it is ready: a host may be waiting for the person at the desk.
pub const OPEN_WAIT: Duration = Duration::from_secs(120);

impl Gui {
    /// Opens a stream on `link` and waits for the host to accept it (up to [`OPEN_WAIT`]).
    ///
    /// # Errors
    ///
    /// [`Error::Remote`] when the host refused (`denied`, `unsupported`, `busy`, `unavailable`...), [`Error::Closed`] and
    /// [`Error::Transport`] otherwise (a grant the host does not give is a `Permission` failure of the transport).
    pub fn open(link: &dyn Open, request: &GuiRequest) -> Result<Self, Error> {
        Self::open_within(link, request, Some(OPEN_WAIT))
    }

    /// As [`Gui::open`], waiting up to `wait` for each frame of the host's answer (`None` without limit): a host that
    /// asks its owner to approve needs as long as the owner takes.
    ///
    /// # Errors
    ///
    /// As [`Gui::open`]; [`Error::Timeout`] when the host says nothing within `wait`.
    pub fn open_within(
        link: &dyn Open,
        request: &GuiRequest,
        wait: Option<Duration>,
    ) -> Result<Self, Error> {
        let channel = link.open(protocol::GUI, &request.to_metadata()?)?;
        loop {
            let Some(frame) = channel.receive(wait)? else {
                return Err(Error::Closed);
            };
            match GuiOutput::decode(&frame) {
                Ok(GuiOutput::Ready(ready)) => {
                    return Ok(Self {
                        state: Mutex::new(ready.state.clone()),
                        ready,
                        channel,
                        next: Mutex::new(0),
                        inbox: Mutex::new(Inbox::default()),
                        arrived: Condvar::new(),
                        assembling: Mutex::new(None),
                        auto_ack: AtomicBool::new(true),
                        updates: AtomicU64::new(0),
                        update_limit: AtomicU64::new(DEFAULT_UPDATE_BYTES),
                        image_limit: AtomicU64::new(DEFAULT_UPDATE_BYTES),
                        clipboard_limit: AtomicU64::new(DEFAULT_UPDATE_BYTES),
                        video_limit: AtomicU64::new(DEFAULT_UPDATE_BYTES),
                        putting: Mutex::new(()),
                        #[cfg(feature = "screen")]
                        screen: Mutex::new(bohio_transfer::screen::Compositor::new(
                            bohio_transfer::screen::Limits::default(),
                        )),
                    });
                }
                Ok(GuiOutput::Error(body)) => return Err(Error::Remote(body)),
                Ok(_) | Err(bohio_proto::Error::Tag(_)) => {}
                Err(error) => return Err(error.into()),
            }
        }
    }

    /// What the stream was opened for and the host granted.
    pub fn granted(&self) -> &[Want] {
        &self.ready.granted
    }

    /// The desktop session served.
    pub fn session(&self) -> &str {
        &self.ready.session
    }

    /// The desktop as the host last said it (at the open, and in each `state` frame read since).
    pub fn state(&self) -> State {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn seq(&self) -> u64 {
        let mut next = self.next.lock().unwrap_or_else(PoisonError::into_inner);
        *next += 1;
        *next
    }

    /// Reads frames until one complete thing arrived: an image, an update or a clipboard with all its bytes, or any other frame. A
    /// header whose bytes did not all arrive in time stays, and the next read goes on with it.
    fn read(&self, left: Option<Duration>) -> Result<Item, Error> {
        let deadline = left.map(|limit| Instant::now() + limit);
        loop {
            let left = deadline.map(|at| at.saturating_duration_since(Instant::now()));
            let Some(bytes) = self.channel.receive(left)? else {
                return Err(Error::Closed);
            };
            let mut assembling = self
                .assembling
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            match GuiOutput::decode(&bytes) {
                Ok(GuiOutput::Image(header)) => {
                    if header.length > self.image_limit.load(Ordering::Relaxed) {
                        let error = "an image holds more bytes than this side accepts";
                        return Ok(Item::TooLarge(
                            Some(header.seq),
                            Error::Screen(error.to_owned()),
                        ));
                    }
                    if header.length == 0 {
                        return Ok(Item::Image(header, Vec::new()));
                    }
                    let total = header.length;
                    *assembling = Some(Assembly::new(Header::Image(header), total));
                }
                Ok(GuiOutput::Update(header)) => {
                    let total = header
                        .rects
                        .iter()
                        .fold(0_u64, |sum, part| sum.saturating_add(part.length));
                    if total > self.update_limit.load(Ordering::Relaxed) {
                        let error = "an update holds more bytes than this side accepts";
                        return Ok(Item::TooLarge(None, Error::Screen(error.to_owned())));
                    }
                    if total == 0 {
                        return Ok(Item::Update(header, Vec::new()));
                    }
                    *assembling = Some(Assembly::new(Header::Update(header), total));
                }
                Ok(GuiOutput::ClipboardHeader(header)) => {
                    let total = header
                        .items
                        .iter()
                        .fold(0_u64, |sum, part| sum.saturating_add(part.length));
                    if total > self.clipboard_limit.load(Ordering::Relaxed) {
                        let error = "the clipboard holds more bytes than this side accepts";
                        return Ok(Item::TooLarge(
                            Some(header.seq),
                            Error::Screen(error.to_owned()),
                        ));
                    }
                    if total == 0 {
                        return Ok(Item::Clipboard(header, Vec::new()));
                    }
                    *assembling = Some(Assembly::new(Header::Clipboard(header), total));
                }
                Ok(GuiOutput::Told(told)) => {
                    let Some(total) = told.length() else {
                        return Err(Error::Protocol(bohio_proto::Error::Decode));
                    };
                    if total == 0 {
                        return Ok(Item::Told(told, Vec::new()));
                    }
                    *assembling = Some(Assembly::new(Header::Told(told), total));
                }
                Ok(GuiOutput::VideoPacket(packet)) => {
                    // The pictures after one that is left out cannot be decoded.
                    if packet.length > self.video_limit.load(Ordering::Relaxed) {
                        return Err(Error::Screen(
                            "a coded picture holds more bytes than this side accepts".to_owned(),
                        ));
                    }
                    if packet.length == 0 {
                        return Ok(Item::Video(packet, Vec::new()));
                    }
                    let total = packet.length;
                    *assembling = Some(Assembly::new(Header::Video(packet), total));
                }
                Ok(GuiOutput::Data(piece)) => {
                    if let Some(mut assembly) = assembling.take() {
                        assembly.bytes.extend_from_slice(&piece);
                        match (assembly.bytes.len() as u64).cmp(&assembly.total) {
                            core::cmp::Ordering::Less => *assembling = Some(assembly),
                            core::cmp::Ordering::Equal => return Ok(assembly.whole()),
                            core::cmp::Ordering::Greater => {
                                return Err(Error::Protocol(bohio_proto::Error::Decode));
                            }
                        }
                    }
                }
                Ok(output) => return Ok(Item::Frame(output)),
                Err(bohio_proto::Error::Tag(_)) => {}
                Err(error) => return Err(error.into()),
            }
        }
    }

    /// Composes an update into the frame.
    fn apply(&self, header: &UpdateHeader, bytes: &[u8]) -> Result<(), Error> {
        #[cfg(feature = "screen")]
        self.screen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .apply(header, bytes)
            .map_err(|error| Error::Screen(error.to_string()))?;
        #[cfg(not(feature = "screen"))]
        let _ = (header, bytes);
        self.updates.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    fn inbox(&self) -> MutexGuard<'_, Inbox> {
        self.inbox.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits until `take` finds its own in the inbox, reading the stream meanwhile when nobody else does.
    fn wait<T>(
        &self,
        timeout: Option<Duration>,
        mut take: impl FnMut(&mut Inbox) -> Option<Result<T, Error>>,
    ) -> Result<T, Error> {
        let deadline = timeout.and_then(|limit| Instant::now().checked_add(limit));
        let mut inbox = self.inbox();
        loop {
            if let Some(taken) = take(&mut inbox) {
                return taken;
            }
            if let Some(error) = &inbox.ended {
                return Err(error.clone());
            }
            let left = deadline.map(|at| at.saturating_duration_since(Instant::now()));
            if inbox.reading {
                inbox = match left {
                    Some(left) if left.is_zero() => return Err(Error::Timeout),
                    Some(left) => {
                        self.arrived
                            .wait_timeout(inbox, left)
                            .unwrap_or_else(PoisonError::into_inner)
                            .0
                    }
                    None => self
                        .arrived
                        .wait(inbox)
                        .unwrap_or_else(PoisonError::into_inner),
                };
                continue;
            }
            inbox.reading = true;
            drop(inbox);
            let read = self.read(left);
            inbox = self.inbox();
            inbox.reading = false;
            let timed_out = matches!(read, Err(Error::Timeout));
            if !timed_out {
                self.deliver(&mut inbox, read);
            }
            // Whoever this was for wakes, and another caller reads on when this one leaves.
            self.arrived.notify_all();
            if timed_out {
                return Err(Error::Timeout);
            }
        }
    }

    /// Puts what was read where its caller looks.
    fn deliver(&self, inbox: &mut Inbox, read: Result<Item, Error>) {
        let answer = |inbox: &mut Inbox, seq: u64, result| {
            if inbox.waiting.contains(&seq) {
                inbox.answers.push((seq, result));
            } else {
                inbox.abandoned.retain(|left| *left != seq);
            }
        };
        let event = match read {
            Ok(Item::Frame(GuiOutput::State(state))) => {
                *self.state.lock().unwrap_or_else(PoisonError::into_inner) = state;
                return;
            }
            Ok(Item::Frame(GuiOutput::Cursor(cursor))) => {
                // Only where the pointer is now matters.
                if let Some(Ok(WatchEvent::Cursor(last))) = inbox.events.back_mut() {
                    *last = cursor;
                    return;
                }
                Ok(WatchEvent::Cursor(cursor))
            }
            Ok(Item::Told(told, rgba)) => {
                let told = ToldInfo::new(told, rgba);
                if let Some(Ok(WatchEvent::Told(last))) = inbox.events.back_mut() {
                    last.and(told);
                    return;
                }
                Ok(WatchEvent::Told(told))
            }
            Ok(Item::Update(header, bytes)) => match self.apply(&header, &bytes) {
                Ok(()) => Ok(WatchEvent::Update(UpdateInfo {
                    bytes: bytes.len() as u64,
                    header,
                    acknowledged: false,
                })),
                Err(error) => Err(error),
            },
            Ok(Item::Frame(GuiOutput::RequestError(failure))) => {
                // `0` names no request: the oldest one waiting is as near as it gets.
                let seq = match failure.seq {
                    0 => inbox.waiting.first().copied().unwrap_or(0),
                    seq => seq,
                };
                if inbox.waiting.contains(&seq) || inbox.abandoned.contains(&seq) {
                    return answer(inbox, seq, Err(Error::Remote(failure.body())));
                }
                Err(Error::Remote(failure.body()))
            }
            Ok(Item::TooLarge(Some(seq), error)) => return answer(inbox, seq, Err(error)),
            Ok(Item::TooLarge(None, error)) => Err(error),
            Ok(Item::Frame(GuiOutput::Error(body))) => {
                inbox.ended = Some(Error::Remote(body));
                return;
            }
            Ok(Item::Frame(GuiOutput::SoundPiece(piece))) => {
                return Self::heard(inbox, SoundEvent::Piece(piece));
            }
            Ok(Item::Frame(GuiOutput::SoundBegins(begins)))
                if !inbox.waiting.contains(&begins.seq) =>
            {
                if !inbox.abandoned.contains(&begins.seq) {
                    Self::heard(inbox, SoundEvent::Begins(begins));
                }
                return;
            }
            Ok(Item::Frame(GuiOutput::SoundOver(over))) if !inbox.waiting.contains(&over.seq) => {
                return Self::heard(inbox, SoundEvent::Over(over.reason));
            }
            Ok(Item::Video(packet, bytes)) => {
                return Self::viewed(inbox, VideoEvent::Packet(packet, bytes));
            }
            Ok(Item::Frame(GuiOutput::VideoBegins(begins)))
                if !inbox.waiting.contains(&begins.seq) =>
            {
                if !inbox.abandoned.contains(&begins.seq) {
                    Self::viewed(inbox, VideoEvent::Begins(begins));
                }
                return;
            }
            Ok(Item::Frame(GuiOutput::VideoOver(over))) if !inbox.waiting.contains(&over.seq) => {
                return Self::viewed(inbox, VideoEvent::Over(over.reason));
            }
            Ok(item) => {
                let seq = match &item {
                    // What waits is of the video before.
                    Item::Frame(GuiOutput::VideoBegins(begins)) => {
                        inbox.videos.clear();
                        begins.seq
                    }
                    Item::Frame(GuiOutput::VideoOver(over)) => {
                        inbox.videos.clear();
                        over.seq
                    }
                    Item::Image(header, _) => header.seq,
                    Item::Clipboard(header, _) => header.seq,
                    Item::Frame(GuiOutput::ClipboardHolds(holds)) => holds.seq,
                    Item::Frame(GuiOutput::ClipboardTaken(taken)) => taken.seq,
                    // What waits is of the sound before.
                    Item::Frame(GuiOutput::SoundBegins(begins)) => {
                        inbox.sounds.clear();
                        begins.seq
                    }
                    Item::Frame(GuiOutput::SoundOver(over)) => {
                        inbox.sounds.clear();
                        over.seq
                    }
                    Item::Frame(GuiOutput::InputDone(done)) => done.seq,
                    Item::Frame(GuiOutput::Done(done)) => done.seq,
                    Item::Frame(GuiOutput::Settled(done)) => done.seq,
                    Item::Frame(GuiOutput::Clipboard(text)) => text.seq,
                    _ => return,
                };
                return answer(inbox, seq, Ok(item));
            }
            Err(error) => {
                inbox.ended = Some(error);
                return;
            }
        };
        if inbox.events.len() >= MAX_WAITING_EVENTS {
            inbox.ended = Some(Error::Screen(
                "the host sent updates past the ones that were acknowledged".to_owned(),
            ));
            return;
        }
        inbox.events.push_back(event);
    }

    fn viewed(inbox: &mut Inbox, event: VideoEvent) {
        if !inbox.videos.push(event) {
            inbox.ended = Some(Error::Screen(
                "the host sent video past what was acknowledged".to_owned(),
            ));
        }
    }

    fn heard(inbox: &mut Inbox, event: SoundEvent) {
        if !inbox.sounds.push(event) {
            inbox.ended = Some(Error::Screen(
                "the host began its sound again and again".to_owned(),
            ));
        }
    }

    /// Sends a request and waits for its answer, up to `timeout` in all.
    fn ask<T>(
        &self,
        seq: u64,
        frame: &GuiInput,
        timeout: Option<Duration>,
        take: impl FnOnce(Item) -> Option<T>,
    ) -> Result<T, Error> {
        self.ask_with(seq, std::iter::once(frame.clone()), timeout, take)
    }

    /// As [`Gui::ask`], for a request of several frames.
    fn ask_with<T>(
        &self,
        seq: u64,
        mut frames: impl Iterator<Item = GuiInput>,
        timeout: Option<Duration>,
        take: impl FnOnce(Item) -> Option<T>,
    ) -> Result<T, Error> {
        let deadline = timeout.and_then(|limit| Instant::now().checked_add(limit));
        let left = || deadline.map(|at| at.saturating_duration_since(Instant::now()));
        self.inbox().waiting.push(seq);
        let answered = frames
            .try_for_each(|frame| -> Result<(), Error> {
                Ok(self.channel.send_timeout(&frame.encode()?, left())?)
            })
            .and_then(|()| {
                self.wait(left(), |inbox| {
                    let place = inbox.answers.iter().position(|(of, _)| *of == seq)?;
                    Some(inbox.answers.swap_remove(place).1)
                })
            });
        let mut inbox = self.inbox();
        inbox.waiting.retain(|waiting| *waiting != seq);
        if matches!(answered, Err(Error::Timeout)) {
            inbox.abandoned.push(seq);
        }
        drop(inbox);
        take(answered?).ok_or(Error::Protocol(bohio_proto::Error::Decode))
    }

    /// An image of a display or a region of one. The frame's `seq` is set here; the one in `request` is ignored.
    ///
    /// # Errors
    ///
    /// [`Error::Remote`] with the host's reason (`denied`, `busy` past `snapshots_per_minute`, `bad_request`,
    /// `unsupported` for a format it does not offer...), [`Error::Timeout`], [`Error::Closed`].
    pub fn snapshot(&self, request: &Snapshot, timeout: Option<Duration>) -> Result<Image, Error> {
        let seq = self.seq();
        let wire = Snapshot {
            seq,
            ..request.clone()
        };
        self.ask(seq, &GuiInput::Snapshot(wire), timeout, |item| match item {
            Item::Image(header, bytes) => Some(Image { header, bytes }),
            _ => None,
        })
    }

    /// Applies `events` in order; how many the desktop took.
    ///
    /// # Errors
    ///
    /// As [`Gui::snapshot`]; `unavailable` while the screen is locked or the session is not at the screen.
    pub fn input(&self, events: &[InputEvent], timeout: Option<Duration>) -> Result<u32, Error> {
        let seq = self.seq();
        let frame = GuiInput::Input(Input {
            seq,
            events: events.to_vec(),
        });
        self.ask(seq, &frame, timeout, |item| match item {
            Item::Frame(GuiOutput::InputDone(done)) => Some(done.applied),
            _ => None,
        })
    }

    /// Waits on the host for the screen to stop changing.
    ///
    /// # Errors
    ///
    /// As [`Gui::snapshot`].
    pub fn settle(
        &self,
        request: &Settle,
        timeout: Option<Duration>,
    ) -> Result<SettleResult, Error> {
        let seq = self.seq();
        let frame = GuiInput::Settle(Settle {
            seq,
            ..request.clone()
        });
        self.ask(seq, &frame, timeout, |item| match item {
            Item::Frame(GuiOutput::Settled(done)) => Some(SettleResult {
                settled: done.settled,
                waited_ms: done.waited_ms,
            }),
            _ => None,
        })
    }

    /// The desktop clipboard text.
    ///
    /// # Errors
    ///
    /// As [`Gui::snapshot`]; `denied` without `gui.clipboard`.
    pub fn clipboard(&self, timeout: Option<Duration>) -> Result<String, Error> {
        let seq = self.seq();
        self.ask(
            seq,
            &GuiInput::ClipboardGet(ClipboardGet { seq }),
            timeout,
            |item| match item {
                Item::Frame(GuiOutput::Clipboard(text)) => Some(text.text),
                _ => None,
            },
        )
    }

    /// Replaces the desktop clipboard text.
    ///
    /// # Errors
    ///
    /// As [`Gui::clipboard`].
    pub fn set_clipboard(&self, text: &str, timeout: Option<Duration>) -> Result<(), Error> {
        let seq = self.seq();
        let frame = GuiInput::ClipboardSet(ClipboardSet {
            seq,
            text: text.to_owned(),
        });
        self.ask(seq, &frame, timeout, |item| match item {
            Item::Frame(GuiOutput::Clipboard(_)) => Some(()),
            _ => None,
        })
    }

    /// Holds updates to `max_rect_bytes` for one rectangle (and for the rectangles of one update together) and to
    /// `max_frame_pixels` for the frame they build: what a host that sends more is refused with, so it cannot grow this
    /// side. The defaults are `[gui] max_rect_bytes` and `max_snapshot_pixels` of a host that sets nothing.
    #[cfg(feature = "screen")]
    pub fn set_screen_limits(&self, max_rect_bytes: u64, max_frame_pixels: u64) {
        self.update_limit.store(max_rect_bytes, Ordering::Relaxed);
        self.screen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .set_limits(bohio_transfer::screen::Limits {
                max_rect_bytes,
                max_frame_pixels,
            });
    }

    /// Holds an image (a snapshot) to `max_bytes`: a host that announces more is refused at the header, so it cannot grow
    /// this side. The default is `[gui] max_rect_bytes` of a host that sets nothing.
    pub fn set_image_limit(&self, max_bytes: u64) {
        self.image_limit.store(max_bytes, Ordering::Relaxed);
    }

    /// How many updates this side has applied.
    pub fn updates(&self) -> u64 {
        self.updates.load(Ordering::Relaxed)
    }

    /// Whether an update is acknowledged as soon as it is applied (the default). Without it the host stops after
    /// `frames_in_flight` updates until [`Gui::ack`] says each is applied.
    pub fn set_auto_ack(&self, on: bool) {
        self.auto_ack.store(on, Ordering::Relaxed);
    }

    /// Acknowledges the update `frame`.
    ///
    /// # Errors
    ///
    /// [`Error::Transport`] or [`Error::Timeout`] when the frame cannot be sent.
    pub fn ack(&self, frame: u64) -> Result<(), Error> {
        self.channel
            .send_timeout(&GuiInput::Ack(Ack { frame }).encode()?, Some(OPEN_WAIT))?;
        Ok(())
    }

    /// Starts a watch of the screen, or replaces the settings of the running one. Updates arrive through
    /// [`Gui::next_event`].
    ///
    /// # Errors
    ///
    /// [`Error::Transport`] or [`Error::Timeout`] when the frame cannot be sent; the host's refusal (`denied`,
    /// `bad_request`...) arrives as [`Error::Remote`] from the next [`Gui::next_event`].
    pub fn watch(&self, request: &Watch) -> Result<(), Error> {
        let seq = self.seq();
        let frame = GuiInput::Watch(Watch {
            seq,
            ..request.clone()
        });
        self.channel
            .send_timeout(&frame.encode()?, Some(OPEN_WAIT))?;
        Ok(())
    }

    /// Stops the watch; updates already sent may still arrive.
    ///
    /// # Errors
    ///
    /// As [`Gui::watch`].
    pub fn unwatch(&self) -> Result<(), Error> {
        let seq = self.seq();
        self.channel.send_timeout(
            &GuiInput::Unwatch(Unwatch { seq }).encode()?,
            Some(OPEN_WAIT),
        )?;
        Ok(())
    }

    /// The next thing a watch says: an update (already applied to [`Gui::screen`]), a pointer move, or what
    /// happened beside the picture. What arrives while
    /// another call waits for its answer is kept for this one, and an update is acknowledged when it is taken here, so a
    /// caller that falls behind slows the host.
    ///
    /// # Errors
    ///
    /// [`Error::Timeout`] when nothing came within `timeout` (call again), [`Error::Remote`] when the host refused or ended
    /// the watch, [`Error::Screen`] for an update that cannot be used, [`Error::Closed`].
    pub fn next_event(&self, timeout: Option<Duration>) -> Result<WatchEvent, Error> {
        let mut event = self.wait(timeout, |inbox| inbox.events.pop_front())?;
        if let WatchEvent::Update(update) = &mut event
            && self.auto_ack.load(Ordering::Relaxed)
        {
            self.ack(update.header.frame)?;
            update.acknowledged = true;
        }
        Ok(event)
    }

    /// A copy of the frame the updates have built, `None` before the first one (and always without the `screen` feature,
    /// which builds the frame). [`Gui::read_screen`] reads it without the copy.
    pub fn screen(&self) -> Option<Screen> {
        self.read_screen(|width, height, rgb| Screen {
            width,
            height,
            rgb: rgb.to_vec(),
        })
    }

    /// Hands `read` the width, the height and the pixels of [`Gui::screen`] in place; `None` as there. No update is applied
    /// until `read` returns, so it copies what it needs and calls nothing of this `Gui`.
    pub fn read_screen<T>(&self, read: impl FnOnce(u32, u32, &[u8]) -> T) -> Option<T> {
        #[cfg(feature = "screen")]
        {
            let screen = self.screen.lock().unwrap_or_else(PoisonError::into_inner);
            screen
                .frame()
                .map(|pixels| read(pixels.width(), pixels.height(), pixels.rgb()))
        }
        #[cfg(not(feature = "screen"))]
        {
            let _ = read;
            None
        }
    }

    /// Closes the stream.
    pub fn close(&self) {
        self.channel.close();
    }
}

impl Drop for Gui {
    fn drop(&mut self) {
        self.channel.close();
    }
}

/// What a rectangle, an update's rectangles together, and an image may hold when the caller sets no limit: `[gui] max_rect_bytes`.
const DEFAULT_UPDATE_BYTES: u64 = 32 * 1024 * 1024;

/// The pointer position of a snapshot, when the host reported one.
pub fn pointer(image: &Image) -> Option<Point> {
    image.header.cursor
}
