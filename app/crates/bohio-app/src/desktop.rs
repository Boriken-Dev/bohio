//! A desktop: a node's, or one of a machine this program reaches itself.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use bohio_api::model::{DesktopNews, KeyLocks, PointerModel, RectModel, StateModel};
use bohio_api::video::{VideoSession, VideoWanted};
use bohio_api::{ClipboardItem, DesktopSession, DesktopSource, SoundSession, SoundWanted, vocab};
use bohio_app_video::Picture;
use bohio_client::Error;
use bohio_client::connect::Connection;
use bohio_client::gui::{Gui, ToldInfo, Watch, WatchEvent};
use bohio_proto::ErrorCode;
use bohio_proto::gui::{
    CLIPBOARD_FORMATS, DisplayId, GuiRequest, REFRESH, RESIZE, SOUND, State, UpdateHeader, VIDEO,
    Want,
};
use coqui_peer::PeerId;
use coqui_transport::Failure;
use guatiao::Status;
use guatiao::library::{Instance, Object, ProviderError};

use crate::clip;
use crate::hands::{self, Act, Hands};
use crate::link::Over;
use crate::model::{Area, Clip, Ending};
use crate::sound::{self, NodeSound, Speakers};
use crate::terminal::words_of;
use crate::video::{self, NodeVideo, Videos};

/// What the node must allow this side for a desktop it can use, as
/// `bohio peer approve` writes it.
pub(crate) const NEEDS: &str = "gui.view,gui.input,gui.clipboard";

/// How long a desktop opened here is waited on before it is seen that it was closed.
const LOOK: Duration = Duration::from_millis(100);

/// The most updates asked for in a second. A node that is not asked sends 5.
const FPS: u32 = 30;

/// How many while its video is shown, which are only to hear of what is beside the picture.
const FPS_BESIDE: u32 = 1;

/// How long the node may take to answer an input.
const ANSWER: Duration = Duration::from_secs(10);

/// How long a clipboard's content may take on its way, a large picture on a slow link.
const CARRYING: Duration = Duration::from_secs(60);

/// How long an input is offered again to a node that says it had too many.
const BUSY: Duration = Duration::from_secs(2);

/// How long the keys still held may take to be let go when the session closes.
const LETTING_GO: Duration = Duration::from_secs(2);

/// How many inputs may wait for a node that is slow to take them.
const WAITING_INPUTS: usize = 1024;

/// The most events sent at once. A node takes 256 unless it was told otherwise.
const BATCH: usize = 64;

/// What the app does, on its way to the machine in the order it was done.
pub(crate) enum Command {
    Key {
        keysym: u32,
        code: u32,
        down: bool,
    },
    Pointer {
        at: (i32, i32),
        buttons: u16,
    },
    /// Let go of every key and button that is down.
    LetGo,
    Clipboard(Clip),
    AskClipboard,
    Refresh,
    Resize(u32, u32),
    /// Play its sound, or stop.
    Sound(bool),
    Close,
}

/// What the app is told while the session goes on.
pub(crate) enum Said {
    /// Something that did not work.
    Wrong(String),
    /// What the machine's clipboard holds, which was asked for.
    Copied(Clip),
    /// Something else is on it.
    ClipboardChanged,
    /// The machine's own pointer, and its picture.
    Pointer(PointerModel, Vec<u8>),
    /// What the desktop is called, the locks of its keyboard, and whether it has sound.
    Screen(Option<String>, Option<KeyLocks>, bool),
    /// Whether its sound is played.
    Sound(bool),
    Bell,
}

/// The most bytes of a pointer's picture: 512 by 512 pixels.
const POINTER: u64 = 512 * 512 * 4;

/// The picture the app was last told of.
#[derive(Debug, Clone, Copy)]
struct Shape {
    width: u32,
    height: u32,
    /// Frame pixels to a display pixel: a node on a slow link scales down.
    scale: f64,
}

impl Default for Shape {
    fn default() -> Self {
        Self {
            width: 0,
            height: 0,
            scale: 1.0,
        }
    }
}

/// An open desktop.
pub(crate) struct Desktop {
    far: Far,
    shape: Mutex<Shape>,
    /// The last picture of its video, for as long as that is what is shown.
    film: Mutex<Option<Picture>>,
    controls: bool,
    clipboard: bool,
    resizes: bool,
}

/// Where it is.
enum Far {
    Node {
        node: PeerId,
        gui: Arc<Gui>,
        watch: Box<Watch>,
    },
    Here {
        // The session goes before its source.
        session: Object<dyn DesktopSession>,
        _source: Instance<dyn DesktopSource>,
        display: String,
        /// It fetches everything again when it is asked to.
        refreshes: bool,
        /// Its clipboard has formats beside its text.
        formats: bool,
        /// Its provider can have sound, unless the session says that this machine has none.
        sounds: bool,
        /// It can send its picture as video.
        films: bool,
        closed: AtomicBool,
        /// A session is called one call at a time, but for its news.
        turn: Mutex<()>,
    },
}

/// What became of something the machine was asked.
enum Trouble {
    /// It has too much to do; it may be asked again.
    Busy(String),
    /// It did not work, and the session goes on.
    Told(String),
    /// The link is gone, which the reader reports.
    Over,
}

impl From<Error> for Trouble {
    fn from(error: Error) -> Self {
        match error {
            Error::Remote(body) if body.code == ErrorCode::Busy => Self::Busy(body.to_string()),
            Error::Remote(body) => Self::Told(body.to_string()),
            Error::Timeout => Self::Told("the node did not answer in time".to_owned()),
            _ => Self::Over,
        }
    }
}

impl From<ProviderError> for Trouble {
    fn from(error: ProviderError) -> Self {
        let words = error.message().to_string();
        if error.status == Status::GUATIAO_ERR_BUSY {
            Self::Busy(words)
        } else {
            Self::Told(words)
        }
    }
}

/// Opens the desktop of the node at the other end for as much as the node
/// allows this side, at least to look at it.
pub(crate) fn open(connection: &Connection) -> Result<Gui, Error> {
    // A node refuses a request whole when it does not allow a part of it.
    let less = [
        &[Want::View, Want::Input, Want::Clipboard, Want::Sound][..],
        &[Want::View, Want::Input, Want::Clipboard],
        &[Want::View, Want::Input, Want::Sound],
        &[Want::View, Want::Input],
        &[Want::View, Want::Clipboard, Want::Sound],
        &[Want::View, Want::Clipboard],
        &[Want::View, Want::Sound],
    ];
    for wants in less {
        match open_for(connection, wants) {
            Err(Error::Transport(Failure::Permission)) => {}
            opened => return opened,
        }
    }
    open_for(connection, &[Want::View])
}

fn open_for(connection: &Connection, wants: &[Want]) -> Result<Gui, Error> {
    Gui::open(connection, &GuiRequest::new(wants.iter().copied()))
}

/// The display named `wanted`; `None`, the primary one, when none is.
pub(crate) fn display(state: &State, wanted: Option<&str>) -> Result<Option<DisplayId>, String> {
    let ids = state.displays.iter().map(|display| display.id.0.as_str());
    match wanted {
        Some(wanted) => named(wanted, ids).map(|id| Some(DisplayId(id))),
        None => Ok(None),
    }
}

fn named<'a>(wanted: &str, ids: impl Iterator<Item = &'a str>) -> Result<String, String> {
    let ids: Vec<&str> = ids.collect();
    if ids.contains(&wanted) {
        return Ok(wanted.to_owned());
    }
    let known = ids.join(", ");
    Err(format!(
        "the machine has no display {wanted:?}; it has {known}"
    ))
}

impl Desktop {
    /// Begins to watch `display` of the desktop `gui`.
    pub(crate) fn node(node: PeerId, gui: Gui, display: Option<DisplayId>) -> Result<Self, Error> {
        let watch = Watch {
            display,
            fps: Some(FPS),
            tell: true,
            ..Watch::default()
        };
        gui.watch(&watch)?;
        let may = |want| gui.granted().contains(&want);
        let (controls, clipboard) = (may(Want::Input), may(Want::Clipboard));
        let resizes = gui.serves(RESIZE);
        Ok(Self {
            far: Far::Node {
                node,
                gui: Arc::new(gui),
                watch: Box::new(watch),
            },
            shape: Mutex::default(),
            film: Mutex::default(),
            controls,
            clipboard,
            resizes,
        })
    }

    /// The desktop of `session`, which `source` opened, on the display `wanted` or its primary one.
    pub(crate) fn here(
        source: Instance<dyn DesktopSource>,
        session: Object<dyn DesktopSession>,
        wanted: Option<&str>,
    ) -> Result<Self, String> {
        let words = |error: ProviderError| error.message().to_string();
        let state = session.state().map_err(words)?;
        let display = match wanted {
            Some(wanted) => named(wanted, state.displays.iter().map(|each| each.id.as_str()))?,
            None => {
                let first = state.displays.iter().find(|each| each.primary);
                let first = first.or(state.displays.first());
                first.ok_or("the machine has no display")?.id.clone()
            }
        };
        let offers = source.describe().map_err(words)?.offers;
        let may = |what: &str| {
            let has = |all: &[String]| all.iter().any(|each| each == what);
            has(&offers) && !has(&state.lacks)
        };
        use vocab::desktop as word;
        if !may(word::NEWS) {
            return Err("its provider does not tell what changes on the screen".to_owned());
        }
        let desktop = Self {
            controls: may(word::INPUT),
            clipboard: may(word::CLIPBOARD),
            resizes: may(word::RESIZE) && may(word::INPUT),
            shape: Mutex::default(),
            film: Mutex::default(),
            far: Far::Here {
                refreshes: may(word::REFRESH),
                formats: may(word::CLIPBOARD_FORMATS),
                sounds: offers.iter().any(|each| each == word::SOUND),
                films: may(word::VIDEO),
                session,
                _source: source,
                display,
                closed: AtomicBool::new(false),
                turn: Mutex::default(),
            },
        };
        desktop.measure(&state);
        Ok(desktop)
    }

    /// Takes the size of the display from `state`.
    fn measure(&self, state: &StateModel) {
        let Far::Here { display, .. } = &self.far else {
            return;
        };
        if let Some(shown) = state.displays.iter().find(|each| each.id == *display) {
            let side = |length: u64| u32::try_from(length).unwrap_or(u32::MAX);
            *self.shape_now() = Shape {
                width: side(shown.width),
                height: side(shown.height),
                scale: 1.0,
            };
        }
    }

    /// Whether the machine takes input from this side.
    pub(crate) fn controls(&self) -> bool {
        self.controls
    }

    /// Whether the size of its screen can be asked for.
    pub(crate) fn resizes(&self) -> bool {
        self.resizes
    }

    /// Whether the machine shares its clipboard with this side.
    pub(crate) fn clipboard(&self) -> bool {
        self.clipboard
    }

    pub(crate) fn close(&self) {
        match &self.far {
            Far::Node { gui, .. } => gui.close(),
            Far::Here { closed, .. } => closed.store(true, Ordering::Relaxed),
        }
    }

    fn shape_now(&self) -> MutexGuard<'_, Shape> {
        self.shape.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn film(&self) -> MutexGuard<'_, Option<Picture>> {
        self.film.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The picture that is shown now.
    fn shape(&self) -> Shape {
        let shape = *self.shape_now();
        match &*self.film() {
            Some(film) => filmed(shape, film.width, film.height),
            None => shape,
        }
    }

    /// Hands what changes on the screen to `changed`, with the picture's size, and what the person should be told to
    /// `tell`, until the desktop ends, and answers why it did.
    pub(crate) fn show(
        &self,
        videos: &Videos,
        changed: impl Fn((u32, u32), Area) + Sync,
        tell: impl Fn(Said) + Sync,
    ) -> Over {
        let films = match &self.far {
            Far::Node { gui, .. } => gui.serves(VIDEO),
            Far::Here { films, .. } => *films,
        };
        let stop = AtomicBool::new(false);
        thread::scope(|scope| {
            if films {
                scope.spawn(|| self.roll(videos, &stop, &changed, &tell));
            }
            let over = self.show_pictures(&changed, &tell);
            stop.store(true, Ordering::Relaxed);
            over
        })
    }

    /// Shows its video in place of its pictures, for as long as that works.
    fn roll(
        &self,
        videos: &Videos,
        stop: &AtomicBool,
        changed: &impl Fn((u32, u32), Area),
        tell: &impl Fn(Said),
    ) {
        let codecs = videos.codecs();
        let codecs: Vec<&str> = codecs.iter().map(String::as_str).collect();
        if codecs.is_empty() || stop.load(Ordering::Relaxed) {
            return;
        }
        // One that sends none now is shown by its pictures.
        let video = match self.video(&codecs) {
            Ok(video) => video,
            Err(Trouble::Busy(why) | Trouble::Told(why)) => {
                tracing::info!(%why, ?codecs, "the desktop is shown without a video");
                return;
            }
            Err(Trouble::Over) => return,
        };
        let watched = video::watch(&*video, videos, stop, |picture| {
            let size = (picture.width, picture.height);
            if self.film().replace(picture).is_none() {
                self.look_beside(true);
            }
            changed(size, whole(size));
        });
        drop(video);
        let shown = self.film().take().is_some();
        if !shown || stop.load(Ordering::Relaxed) {
            return;
        }
        self.look_beside(false);
        let Shape { width, height, .. } = self.shape();
        if width > 0 && height > 0 {
            changed((width, height), whole((width, height)));
        }
        if let Err(words) = watched {
            tell(Said::Wrong(format!(
                "Its video stopped, and its pictures are shown: {words}"
            )));
        }
    }

    /// Has a node send few pictures while its video is shown, or as many as before.
    fn look_beside(&self, filmed: bool) {
        if let Far::Node { gui, watch, .. } = &self.far {
            let watch = Watch {
                fps: Some(if filmed { FPS_BESIDE } else { FPS }),
                key: !filmed,
                ..Watch::clone(watch)
            };
            // A link that is gone is what the reader reports.
            let _ = gui.watch(&watch);
        }
    }

    fn video(&self, codecs: &[&str]) -> Result<Object<dyn VideoSession>, Trouble> {
        match &self.far {
            Far::Node { gui, watch, .. } => {
                Ok(NodeVideo::open(gui, watch.display.as_ref(), codecs)?.into_object())
            }
            Far::Here {
                session,
                display,
                turn,
                ..
            } => {
                let _turn = turn.lock().unwrap_or_else(PoisonError::into_inner);
                Ok(session.video(VideoWanted::of(Some(display), codecs))?)
            }
        }
    }

    fn show_pictures(&self, changed: &impl Fn((u32, u32), Area), tell: &impl Fn(Said)) -> Over {
        match &self.far {
            Far::Node { node, gui, .. } => {
                if gui.serves(SOUND) {
                    tell(Said::Screen(None, None, true));
                }
                self.show_node(node, gui, changed, tell)
            }
            Far::Here {
                session,
                closed,
                turn,
                display,
                sounds,
                ..
            } => {
                while !closed.load(Ordering::Relaxed) {
                    let news = match session.news(LOOK.as_millis() as u64) {
                        Ok(news) => news,
                        Err(error) => {
                            return Over::new(Ending::Lost, error.message().to_string());
                        }
                    };
                    if news.state {
                        let state = {
                            let _turn = turn.lock().unwrap_or_else(PoisonError::into_inner);
                            session.state()
                        };
                        if let Ok(state) = state {
                            self.measure(&state);
                            let lacks = |word: &str| state.lacks.iter().any(|each| each == word);
                            let sound = *sounds && !lacks(vocab::desktop::SOUND);
                            tell(Said::Screen(state.name, state.locks, sound));
                        }
                    }
                    if news.pointer
                        && let Some((model, picture)) = pointer_of(&**session, turn)
                    {
                        tell(Said::Pointer(model, picture));
                    }
                    if news.clipboard && self.clipboard {
                        tell(Said::ClipboardChanged);
                    }
                    if news.bell {
                        tell(Said::Bell);
                    }
                    self.report_here(&news, display, changed);
                    for notice in news.notices {
                        tell(Said::Wrong(notice.text));
                    }
                    if let Some(ended) = news.ended {
                        return ending(&ended.why, ended.text);
                    }
                }
                Over::new(Ending::Closed, "")
            }
        }
    }

    fn report_here(&self, news: &DesktopNews, display: &str, changed: &impl Fn((u32, u32), Area)) {
        if self.film().is_some() {
            return;
        }
        let Shape { width, height, .. } = self.shape();
        for part in news.changed.iter().filter(|each| each.display == display) {
            let clip = |start: u64, length: u64, whole: u32| {
                let start = u32::try_from(start).unwrap_or(whole).min(whole);
                let length = u32::try_from(length).unwrap_or(whole);
                (start, length.min(whole - start))
            };
            let (x, columns) = clip(part.area.x, part.area.width, width);
            let (y, rows) = clip(part.area.y, part.area.height, height);
            if columns > 0 && rows > 0 {
                let area = Area {
                    x,
                    y,
                    width: columns,
                    height: rows,
                };
                changed((width, height), area);
            }
        }
    }

    fn show_node(
        &self,
        node: &PeerId,
        gui: &Gui,
        changed: &impl Fn((u32, u32), Area),
        tell: &impl Fn(Said),
    ) -> Over {
        loop {
            match gui.next_event(None) {
                Ok(WatchEvent::Update(update)) => self.report(&update.header, changed),
                Ok(WatchEvent::Told(told)) => self.pass_on(told, tell),
                Ok(_) | Err(Error::Timeout) => {}
                Err(Error::Closed) => {
                    return Over::new(Ending::ByNode, "the node closed the desktop");
                }
                Err(Error::Screen(what)) => {
                    let words = format!("the node sent a picture that cannot be used: {what}");
                    return Over::new(Ending::Failed, words);
                }
                Err(error) => return Over::lost(node, &error),
            }
        }
    }

    /// Tells what a node said of its desktop beside the picture.
    fn pass_on(&self, told: ToldInfo, tell: &impl Fn(Said)) {
        // A pointer nobody knows the looks of is in the picture.
        if let Some(pointer) = told.pointer
            && pointer.shape.known
        {
            let model = PointerModel {
                width: pointer.shape.width.into(),
                height: pointer.shape.height.into(),
                hot_x: pointer.shape.hot_x.into(),
                hot_y: pointer.shape.hot_y.into(),
            };
            tell(Said::Pointer(model, pointer.rgba));
        }
        if told.clipboard && self.clipboard {
            tell(Said::ClipboardChanged);
        }
        if told.bell {
            tell(Said::Bell);
        }
        for notice in told.notices {
            tell(Said::Wrong(words_of(notice)));
        }
    }

    fn report(&self, header: &UpdateHeader, changed: &impl Fn((u32, u32), Area)) {
        let shape = Shape {
            width: header.width,
            height: header.height,
            scale: header.scale,
        };
        *self.shape_now() = shape;
        if self.film().is_some() {
            return;
        }
        for part in &header.rects {
            let area = Area {
                x: part.x,
                y: part.y,
                width: part.width,
                height: part.height,
            };
            changed((shape.width, shape.height), area);
        }
    }

    /// Copies `area` of the picture into `pixels` as BGRA, rows `stride` bytes apart; `None` before there is one, and
    /// `false` when either does not hold it.
    pub(crate) fn read(&self, area: Area, stride: usize, pixels: &mut [u8]) -> Option<bool> {
        if let Some(film) = &*self.film() {
            let frame = (film.width, film.height, &*film.bgra);
            return Some(copy_area(frame, area, pixels, stride, |pixel: &[u8; 4]| {
                *pixel
            }));
        }
        match &self.far {
            Far::Node { gui, .. } => gui.read_screen(|width, height, rgb| {
                let bgra = |&[r, g, b]: &[u8; 3]| [b, g, r, 255];
                copy_area((width, height, rgb), area, pixels, stride, bgra)
            }),
            Far::Here {
                session,
                display,
                turn,
                ..
            } => {
                let region = RectModel {
                    x: area.x.into(),
                    y: area.y.into(),
                    width: area.width.into(),
                    height: area.height.into(),
                };
                let _turn = turn.lock().unwrap_or_else(PoisonError::into_inner);
                let format = vocab::pixels::BGRA8;
                match session.read_pixels(display, Some(region), format, stride as u64, pixels) {
                    // It gives what there is of the area, which may have become less.
                    Ok(size) => Some((size.width, size.height) == (region.width, region.height)),
                    Err(error) if error.status == Status::GUATIAO_ERR_GONE => None,
                    Err(_) => Some(false),
                }
            }
        }
    }

    /// Does `acts` on the machine, which may take up to `wait` to answer.
    fn input(&self, acts: &[Act], wait: Duration) -> Result<(), Trouble> {
        let acts = acts.iter().cloned();
        match &self.far {
            Far::Node { gui, .. } => {
                let events: Vec<_> = acts.filter_map(Act::for_node).collect();
                gui.input(&events, Some(wait))?;
            }
            Far::Here { session, turn, .. } => {
                let _turn = turn.lock().unwrap_or_else(PoisonError::into_inner);
                session.input(acts.filter_map(Act::for_here).collect())?;
            }
        }
        Ok(())
    }

    /// Whether its clipboard has formats beside its text.
    fn has_formats(&self) -> bool {
        match &self.far {
            Far::Node { gui, .. } => gui.serves(CLIPBOARD_FORMATS),
            Far::Here { formats, .. } => *formats,
        }
    }

    /// Gives it `clip`, or only the text of one whose other formats it does not take.
    fn give(&self, clip: &Clip) -> Result<(), Trouble> {
        if clip.is_rich() && self.has_formats() {
            match self.put(clip) {
                Err(Trouble::Told(_)) if clip.text.is_some() => {}
                put => return put,
            }
        }
        let Some(text) = &clip.text else {
            let words = "its clipboard takes only text";
            return Err(Trouble::Told(words.to_owned()));
        };
        match &self.far {
            Far::Node { gui, .. } => gui.set_clipboard(text, Some(ANSWER))?,
            Far::Here { session, turn, .. } => {
                let _turn = turn.lock().unwrap_or_else(PoisonError::into_inner);
                session.set_clipboard_text(text)?;
            }
        }
        Ok(())
    }

    fn put(&self, clip: &Clip) -> Result<(), Trouble> {
        let items = clip.items();
        match &self.far {
            Far::Node { gui, .. } => gui.put_clipboard(&items, Some(CARRYING)).map(drop)?,
            Far::Here { session, turn, .. } => {
                let _turn = turn.lock().unwrap_or_else(PoisonError::into_inner);
                let item =
                    |(format, data): (&str, &[u8])| ClipboardItem::new(format, data.to_vec());
                session.set_clipboard(items.into_iter().map(item).collect())?;
            }
        }
        Ok(())
    }

    /// What its clipboard holds.
    fn clip(&self) -> Result<Clip, Trouble> {
        let formats = self.has_formats();
        match &self.far {
            Far::Node { gui, .. } if formats => {
                let held = gui.clipboard_content(&clip::FORMATS, Some(CARRYING))?;
                Ok(Clip::from_items(held.items, held.private))
            }
            Far::Node { gui, .. } => Ok(Clip::of_text(&gui.clipboard(Some(ANSWER))?)),
            Far::Here { session, turn, .. } => {
                let _turn = turn.lock().unwrap_or_else(PoisonError::into_inner);
                if !formats {
                    return Ok(Clip::of_text(&session.clipboard_text()?));
                }
                let wanted = clip::FORMATS.map(str::to_owned).to_vec();
                let held = session.clipboard(wanted, clip::LIMIT)?;
                let items = held
                    .items
                    .into_iter()
                    .map(|item| (item.format, item.data.0));
                Ok(Clip::from_items(items, held.private))
            }
        }
    }

    /// Asks for the whole picture again.
    fn refresh(&self) -> Result<(), Trouble> {
        match &self.far {
            Far::Node { gui, .. } if gui.serves(REFRESH) => gui.refresh(Some(ANSWER))?,
            Far::Node { gui, watch, .. } => gui.watch(&Watch {
                key: true,
                ..Watch::clone(watch)
            })?,
            Far::Here {
                session,
                refreshes: true,
                turn,
                ..
            } => {
                let _turn = turn.lock().unwrap_or_else(PoisonError::into_inner);
                session.refresh()?;
            }
            // It always shows what is there now.
            Far::Here { .. } => {}
        }
        Ok(())
    }

    /// Asks for the screen to have this size.
    fn resize(&self, width: u32, height: u32) -> Result<(), Trouble> {
        match &self.far {
            Far::Node { gui, watch, .. } => {
                gui.resize(watch.display.as_ref(), width, height, Some(ANSWER))?;
            }
            Far::Here {
                session,
                display,
                turn,
                ..
            } => {
                let _turn = turn.lock().unwrap_or_else(PoisonError::into_inner);
                session.resize(display, width.into(), height.into())?;
            }
        }
        Ok(())
    }

    /// What the machine plays, to be read apart from everything else.
    fn sound(&self) -> Result<Object<dyn SoundSession>, Trouble> {
        match &self.far {
            Far::Node { gui, .. } => Ok(NodeSound::open(gui, ANSWER)?.into_object()),
            Far::Here { session, turn, .. } => {
                let _turn = turn.lock().unwrap_or_else(PoisonError::into_inner);
                Ok(session.sound(SoundWanted::of(&[vocab::sound::PCM_S16LE]))?)
            }
        }
    }

    /// Whether the machine takes the key of `keysym`.
    fn has_key(&self, keysym: u32) -> bool {
        matches!(self.far, Far::Here { .. }) || hands::has_name(keysym)
    }

    /// The display the pointer is on, as input names it.
    fn pointed(&self) -> Option<DisplayId> {
        match &self.far {
            Far::Node { watch, .. } => watch.display.clone(),
            Far::Here { display, .. } => Some(DisplayId(display.clone())),
        }
    }

    /// Does what `given` says until it says to close, or its other end or the desktop is gone. `tell` is given what
    /// the app is told while the session goes on.
    pub(crate) fn work(
        &self,
        given: &Receiver<Command>,
        speakers: &Speakers,
        tell: impl Fn(Said) + Sync,
    ) {
        thread::scope(|scope| {
            let mut writer = Writer {
                desktop: self,
                hands: Hands::new(self.pointed()),
                told: Vec::new(),
                tell: &tell,
                listening: None,
            };
            writer.run(given, |sound| {
                let stop = Arc::new(AtomicBool::new(false));
                let (stopped, tell) = (Arc::clone(&stop), &tell);
                let play = move || sound::listen(&*sound, speakers, &stopped, tell);
                (stop, scope.spawn(play))
            });
            writer.quiet();
        });
        self.close();
    }
}

/// A queue for [`Desktop::work`].
pub(crate) fn commands() -> (SyncSender<Command>, Receiver<Command>) {
    sync_channel(WAITING_INPUTS)
}

/// Does what the app did on the machine.
struct Writer<'a, 'scope, T> {
    desktop: &'a Desktop,
    hands: Hands,
    /// What was already said to be wrong, so that a held key says it once.
    told: Vec<String>,
    tell: &'a T,
    /// Ends the playing of its sound.
    listening: Option<Listening<'scope>>,
}

/// What ends the playing of a sound, and the thread that plays it.
type Listening<'scope> = (Arc<AtomicBool>, thread::ScopedJoinHandle<'scope, ()>);

impl<'scope, T: Fn(Said)> Writer<'_, 'scope, T> {
    /// Runs until the session is closed or dropped, or the machine takes no more. `play` plays a sound beside it.
    fn run(
        &mut self,
        given: &Receiver<Command>,
        play: impl Fn(Object<dyn SoundSession>) -> Listening<'scope>,
    ) {
        while let Ok(first) = given.recv() {
            let mut acts = Vec::new();
            let mut next = Some(first);
            while let Some(command) = next {
                let closing = matches!(command, Command::Close);
                // Why it failed is what the reader reports.
                if self.take(command, &mut acts, &play).is_err() {
                    return;
                }
                if closing {
                    return self.let_go();
                }
                next = if acts.len() < BATCH {
                    given.try_recv().ok()
                } else {
                    None
                };
            }
            if self.send(&mut acts, ANSWER).is_err() {
                return;
            }
        }
        self.let_go();
    }

    /// Adds an input to `acts`, and does anything else after what they hold.
    fn take(
        &mut self,
        command: Command,
        acts: &mut Vec<Act>,
        play: &impl Fn(Object<dyn SoundSession>) -> Listening<'scope>,
    ) -> Result<(), Trouble> {
        match command {
            Command::Key { .. } | Command::Pointer { .. } if !self.desktop.controls => {}
            Command::Key {
                keysym, down: true, ..
            } if !self.desktop.has_key(keysym) => {
                self.tell(format!("the node has no key for keysym {keysym:#x}"));
            }
            Command::Key { keysym, code, down } => self.hands.key(keysym, code, down, acts),
            Command::Pointer { at, buttons } => {
                let at = on_display(self.desktop.shape(), at);
                self.hands.pointer(at, buttons, acts);
            }
            Command::LetGo => acts.extend(self.hands.let_go()),
            Command::Clipboard(clip) => {
                self.send(acts, ANSWER)?;
                let given = self.desktop.give(&clip);
                self.outcome(given)?;
            }
            Command::AskClipboard => {
                self.send(acts, ANSWER)?;
                let clip = self.desktop.clip();
                if let Some(clip) = self.outcome(clip)? {
                    (self.tell)(Said::Copied(clip));
                }
            }
            Command::Refresh => {
                let asked = self.desktop.refresh();
                self.outcome(asked)?;
            }
            Command::Resize(width, height) => {
                let asked = self.desktop.resize(width, height);
                self.outcome(asked)?;
            }
            Command::Sound(on) => {
                self.quiet();
                if on {
                    let sound = self.desktop.sound();
                    if let Some(sound) = self.outcome(sound)? {
                        self.listening = Some(play(sound));
                    }
                }
            }
            Command::Close => self.send(acts, LETTING_GO)?,
        }
        Ok(())
    }

    /// Has its sound played no more.
    fn quiet(&mut self) {
        if let Some((stop, playing)) = self.listening.take() {
            stop.store(true, Ordering::Relaxed);
            // What it tells last comes before what is told of the next.
            let _ = playing.join();
        }
    }

    /// A key left down on the machine would stay down for whoever is next at it.
    fn let_go(&mut self) {
        let mut acts = self.hands.let_go();
        let _ = self.send(&mut acts, LETTING_GO);
    }

    /// Does `acts` and empties it; an error is a link that is gone.
    fn send(&mut self, acts: &mut Vec<Act>, wait: Duration) -> Result<(), Trouble> {
        if acts.is_empty() {
            return Ok(());
        }
        let acts = std::mem::take(acts);
        let until = Instant::now() + BUSY.min(wait);
        loop {
            match self.desktop.input(&acts, wait) {
                Err(Trouble::Busy(_)) if Instant::now() < until => {
                    thread::sleep(Duration::from_millis(50));
                }
                sent => return self.outcome(sent).map(drop),
            }
        }
    }

    /// What became of a request: a refusal is said, and the session goes on.
    fn outcome<A>(&mut self, result: Result<A, Trouble>) -> Result<Option<A>, Trouble> {
        match result {
            Ok(answer) => Ok(Some(answer)),
            Err(Trouble::Busy(words) | Trouble::Told(words)) => {
                self.tell(words);
                Ok(None)
            }
            Err(Trouble::Over) => Err(Trouble::Over),
        }
    }

    fn tell(&mut self, what: String) {
        if !self.told.contains(&what) {
            (self.tell)(Said::Wrong(what.clone()));
            self.told.push(what);
        }
    }
}

/// The pointer of `session` as it is now, with its picture; `None` when it is in the display's or too large to be one.
fn pointer_of(session: &dyn DesktopSession, turn: &Mutex<()>) -> Option<(PointerModel, Vec<u8>)> {
    let _turn = turn.lock().unwrap_or_else(PoisonError::into_inner);
    let mut picture = Vec::new();
    // It may become another one between two calls.
    for _ in 0..4 {
        let model = session.pointer_picture(&mut picture).ok()??;
        if model.len() == picture.len() as u64 {
            return Some((model, picture));
        }
        let room = usize::try_from(model.len()).ok()?;
        if model.len() > POINTER {
            return None;
        }
        picture = vec![0; room];
    }
    None
}

/// The end of a session, which its provider or the node calls `why`.
pub(crate) fn ending(why: &str, text: Option<String>) -> Over {
    let ending = match why {
        vocab::ending::EXITED => Ending::Exited,
        vocab::ending::CLOSED | vocab::ending::STOPPED => Ending::ByNode,
        vocab::ending::REFUSED => Ending::Refused,
        _ => Ending::Lost,
    };
    Over::new(ending, text.unwrap_or_default())
}

/// The pixel of the display that is shown at `at` of the picture.
fn on_display(shape: Shape, at: (i32, i32)) -> (i32, i32) {
    let along = |n: i32, length: u32| {
        let last = i32::try_from(length).unwrap_or(i32::MAX).max(1) - 1;
        (f64::from(n.clamp(0, last)) / shape.scale) as i32
    };
    (along(at.0, shape.width), along(at.1, shape.height))
}

/// All of a picture of `width` by `height`.
fn whole((width, height): (u32, u32)) -> Area {
    Area {
        x: 0,
        y: 0,
        width,
        height,
    }
}

/// What a video of `width` by `height` pixels shows of a display whose pictures are as `shape` says. The display may just have
/// been turned, so only the longer sides are compared.
fn filmed(shape: Shape, width: u32, height: u32) -> Shape {
    let display = f64::from(shape.width.max(shape.height)) / shape.scale;
    let scale = f64::from(width.max(height)) / display;
    Shape {
        width,
        height,
        scale: if scale.is_normal() { scale } else { 1.0 },
    }
}

/// Writes `area` of a `width` by `height` frame into `dst` as BGRA, which `bgra` makes of its pixels, rows `stride` bytes
/// apart; `false` when either does not hold it.
fn copy_area<const PIXEL: usize>(
    frame: (u32, u32, &[u8]),
    area: Area,
    dst: &mut [u8],
    stride: usize,
    bgra: impl Fn(&[u8; PIXEL]) -> [u8; 4],
) -> bool {
    let (width, height, frame) = frame;
    let inside = |from: u32, length: u32, whole: u32| {
        from.checked_add(length).is_some_and(|end| end <= whole)
    };
    if !inside(area.x, area.width, width) || !inside(area.y, area.height, height) {
        return false;
    }
    if area.width == 0 || area.height == 0 {
        return true;
    }
    let (left, columns, rows) = (area.x as usize, area.width as usize, area.height as usize);
    let needed = (rows - 1)
        .checked_mul(stride)
        .and_then(|bytes| bytes.checked_add(columns * 4));
    if stride < columns * 4 || needed.is_none_or(|bytes| dst.len() < bytes) {
        return false;
    }
    for (from, to) in frame
        .chunks_exact(width as usize * PIXEL)
        .skip(area.y as usize)
        .take(rows)
        .zip(dst.chunks_mut(stride))
    {
        let (pixels, _) = from[left * PIXEL..(left + columns) * PIXEL].as_chunks::<PIXEL>();
        let (places, _) = to.as_chunks_mut::<4>();
        for (pixel, place) in pixels.iter().zip(places) {
            *place = bgra(pixel);
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn swapped(&[r, g, b]: &[u8; 3]) -> [u8; 4] {
        [b, g, r, 255]
    }

    fn area(x: u32, y: u32, width: u32, height: u32) -> Area {
        Area {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn what_a_provider_calls_an_end_is_told_apart() {
        for (why, what) in [
            (vocab::ending::EXITED, Ending::Exited),
            (vocab::ending::CLOSED, Ending::ByNode),
            (vocab::ending::STOPPED, Ending::ByNode),
            (vocab::ending::REFUSED, Ending::Refused),
            (vocab::ending::LOST, Ending::Lost),
            ("a later word", Ending::Lost),
        ] {
            let over = ending(why, Some("why".to_owned()));
            assert_eq!((over.ending, over.words.as_str()), (what, "why"));
        }
    }

    #[test]
    fn an_area_becomes_bgra_rows_a_stride_apart() {
        // 3 by 2 pixels; each holds its place in red.
        let rgb: Vec<u8> = (0..6).flat_map(|n| [n, 10, 20]).collect();
        let mut dst = [9_u8; 20];
        assert!(copy_area(
            (3, 2, &rgb),
            area(1, 0, 2, 2),
            &mut dst,
            12,
            swapped
        ));
        assert_eq!(dst[..8], [20, 10, 1, 255, 20, 10, 2, 255]);
        assert_eq!(dst[8..12], [9; 4], "what is between rows is left alone");
        assert_eq!(dst[12..], [20, 10, 4, 255, 20, 10, 5, 255]);
    }

    #[test]
    fn an_area_that_does_not_fit_is_refused() {
        let rgb = [0_u8; 18];
        let whole = area(0, 0, 3, 2);
        assert!(!copy_area((3, 2, &rgb), whole, &mut [0; 23], 12, swapped));
        assert!(!copy_area((3, 2, &rgb), whole, &mut [0; 24], 11, swapped));
        for outside in [area(1, 0, 3, 2), area(0, 1, 3, 2), area(u32::MAX, 0, 3, 2)] {
            assert!(!copy_area((3, 2, &rgb), outside, &mut [0; 64], 16, swapped));
        }
        assert!(copy_area(
            (3, 2, &rgb),
            area(1, 1, 0, 0),
            &mut [],
            0,
            swapped
        ));
    }

    #[test]
    fn a_place_in_a_picture_scaled_down_is_the_displays() {
        let shape = Shape {
            width: 100,
            height: 50,
            scale: 0.5,
        };
        assert_eq!(on_display(shape, (10, 7)), (20, 14));
        assert_eq!(on_display(shape, (-4, 90)), (0, 98));
    }

    #[test]
    fn a_place_in_a_video_is_the_displays_whatever_way_it_is_turned() {
        let shape = Shape {
            width: 1080,
            height: 2400,
            scale: 1.0,
        };
        assert_eq!(
            on_display(filmed(shape, 540, 1200), (270, 600)),
            (540, 1200)
        );
        assert_eq!(
            on_display(filmed(shape, 1200, 540), (600, 270)),
            (1200, 540)
        );
        // Its size is not known yet.
        assert_eq!(
            on_display(filmed(Shape::default(), 540, 1200), (7, 9)),
            (7, 9)
        );
    }
}
