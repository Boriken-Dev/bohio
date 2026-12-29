//! A session on the phone's screen. scrcpy's server takes what is typed and tells what is copied; a picture is one the phone's
//! own `screencap` takes; video and sound have a server each, while somebody wants them.

use std::io::{BufReader, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use bohio_api::guatiao::Status;
use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::model::{
    ChangedArea, DesktopNews, DesktopOpen, DisplayModel, Ending, FrameHeader, InputModel,
    RectModel, StateModel,
};
use bohio_api::sound::{SoundSession, SoundWanted};
use bohio_api::video::{VideoSession, VideoWanted};
use bohio_api::vocab::{desktop as word, input as event_kind};
use bohio_api::{DesktopSession, unavailable, vocab};

use crate::adb::Phone;
use crate::input::{self, Modifiers, Motion, PRIMARY};
use crate::picture::{Part, Picture, Size, size};
use crate::server::{Place, Server};
use crate::sound::{self, Ear};
use crate::stream::{self, Said};
use crate::video::{self, Quality, Roll};
use crate::{lock, refuse};

/// The name of the only display there is.
const DISPLAY: &str = "0";

/// The most bytes of a picture.
const PICTURE: u64 = 256 * 1024 * 1024;

/// How long the size is taken to be what it was: a phone that is turned says so only while its video is watched.
const SIZE_HOLDS: Duration = Duration::from_secs(1);

/// How often the picture is taken to have changed on a phone without an encoder to tell.
const BLIND: Duration = Duration::from_secs(1);

/// How long the phone may take to say what it holds copied. It says nothing when that is nothing.
const COPIED_TAKES: Duration = Duration::from_secs(2);

/// How many clicks one event makes, at most.
const MANY: u64 = 100;

/// Small and few: only that something changed is looked at.
const WATCH: Quality = Quality {
    max_size: Some(480),
    max_fps: Some(15),
    bit_rate: Some(200_000),
};

/// How the screen is reached and shown.
#[derive(Debug, Clone)]
pub(crate) struct Settings {
    pub(crate) phone: Phone,
    pub(crate) place: Place,
    pub(crate) quality: Quality,
    /// The phone does not go to sleep while it is shown.
    pub(crate) stay_awake: bool,
}

/// What the parts of one session share.
pub(crate) struct Common {
    pub(crate) phone: Phone,
    pub(crate) place: Place,
    told: Mutex<Told>,
    happened: Condvar,
}

#[derive(Default)]
struct Told {
    changed: bool,
    state: bool,
    clipboard: bool,
    copied: Option<String>,
    size: Option<(Size, Instant)>,
    name: String,
    ended: Option<Ending>,
}

impl Common {
    fn tell(&self, act: impl FnOnce(&mut Told)) {
        act(&mut lock(&self.told));
        self.happened.notify_all();
    }

    /// The picture is another.
    pub(crate) fn changed(&self) {
        self.tell(|told| told.changed = true);
    }

    /// The video begins, or has another size: the phone may have been turned.
    pub(crate) fn turned(&self) {
        let _ = self.measure();
    }

    /// The end of something that nobody asked to end.
    pub(crate) fn lost(&self, why: String) -> Ending {
        Ending {
            why: vocab::ending::LOST.to_owned(),
            text: Some(format!("{}: {why}", self.phone.name())),
        }
    }

    fn set_size(&self, new: Size) {
        self.tell(|told| {
            if told.size.is_some_and(|(size, _)| size != new) {
                told.state = true;
                told.changed = true;
            }
            told.size = Some((new, Instant::now()));
        });
    }

    fn measure(&self) -> Result<Size, ProviderError> {
        let printed = self.phone.run(
            "dumpsys window displays | grep -e mDisplayId= -e cur=",
            64 * 1024,
        )?;
        let size = size(&String::from_utf8_lossy(&printed)).ok_or_else(|| {
            unavailable(&format!(
                "{} does not say how large its screen is",
                self.phone.name()
            ))
        })?;
        self.set_size(size);
        Ok(size)
    }

    fn size(&self) -> Result<Size, ProviderError> {
        let known = lock(&self.told).size;
        match known {
            Some((size, since)) if since.elapsed() < SIZE_HOLDS => Ok(size),
            _ => self.measure(),
        }
    }
}

/// Sees whether the picture changes, by a small video of it that nobody looks at.
struct Watch {
    stop: Arc<AtomicBool>,
    server: Arc<Mutex<Option<Server>>>,
}

impl Watch {
    fn start(common: &Arc<Common>) -> std::io::Result<Self> {
        let watch = Self {
            stop: Arc::default(),
            server: Arc::default(),
        };
        let (stop, slot) = (Arc::clone(&watch.stop), Arc::clone(&watch.server));
        let common = Arc::clone(common);
        std::thread::Builder::new()
            .name("phone watch".to_owned())
            .spawn(move || {
                let _ = look(&common, &stop, &slot);
                // Without that video every picture may be a new one.
                while !stop.load(Ordering::SeqCst) {
                    common.changed();
                    std::thread::park_timeout(BLIND);
                }
            })?;
        Ok(watch)
    }
}

fn look(
    common: &Common,
    stop: &AtomicBool,
    slot: &Mutex<Option<Server>>,
) -> Result<(), ProviderError> {
    let broke = |why: std::io::Error| unavailable(&why.to_string());
    let options = video::options("h264", &WATCH);
    let (server, mut streams) = Server::start(&common.phone, &common.place, &options, 2)?;
    let mut picture = BufReader::new(streams.swap_remove(0));
    *lock(slot) = Some(server);
    // It may have been stopped while there was nothing to stop.
    if stop.load(Ordering::SeqCst) {
        lock(slot).take();
        return Ok(());
    }
    // An encoder that hangs would look like a screen where nothing happens.
    let limit = Some(common.phone.limit);
    picture.get_ref().set_read_timeout(limit).map_err(broke)?;
    stream::name(&mut picture).map_err(broke)?;
    if stream::codec(&mut picture).map_err(broke)?.is_none() {
        return Ok(());
    }
    loop {
        match stream::next(&mut picture).map_err(broke)? {
            stream::Next::Size(..) => common.turned(),
            stream::Next::Setup(_) => {}
            stream::Next::Packet { .. } => {
                picture.get_ref().set_read_timeout(None).map_err(broke)?;
                common.changed();
            }
        }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        lock(&self.server).take();
    }
}

/// Those who watch and listen: they are over when the session is.
#[derive(Default)]
struct Others {
    rolls: Vec<Arc<Roll>>,
    ears: Vec<Arc<Ear>>,
    watch: Option<Watch>,
}

/// Where the pointer is and whether its left button is down.
#[derive(Default)]
struct Pointer {
    at: input::Place,
    down: bool,
}

pub(crate) struct Session {
    common: Arc<Common>,
    control: Mutex<TcpStream>,
    quality: Quality,
    view_only: bool,
    pointer: Mutex<Pointer>,
    held: Mutex<Modifiers>,
    others: Mutex<Others>,
    /// What was copied before the session began was asked for.
    asked: Mutex<bool>,
    _server: Server,
}

fn no_display(name: &str) -> ProviderError {
    ProviderError::new(
        Status::GUATIAO_ERR_NOT_FOUND,
        &format!("there is no display {name}"),
    )
}

fn is_display(name: Option<&str>) -> Result<(), ProviderError> {
    match name {
        Some(name) if name != DISPLAY => Err(no_display(name)),
        _ => Ok(()),
    }
}

fn only_watches() -> ProviderError {
    ProviderError::unsupported("this session only watches")
}

impl Session {
    pub(crate) fn open(settings: &Settings, request: &DesktopOpen) -> Result<Self, ProviderError> {
        is_display(request.display.as_deref())?;
        let common = Arc::new(Common {
            phone: settings.phone.clone(),
            place: settings.place.clone(),
            told: Mutex::new(Told {
                changed: true,
                ..Told::default()
            }),
            happened: Condvar::new(),
        });
        common.measure()?;
        let options = format!(
            "video=false audio=false control=true clipboard_autosync=true power_on={} stay_awake={}",
            !request.view_only, settings.stay_awake
        );
        let (server, mut streams) = Server::start(&common.phone, &common.place, &options, 1)?;
        let control = streams.swap_remove(0);
        let broke = |why: std::io::Error| unavailable(&format!("{}: {why}", common.phone.name()));
        let mut says = BufReader::new(control.try_clone().map_err(broke)?);
        // The phone may take as long as it does for anything else, and then as long as it likes.
        control
            .set_read_timeout(Some(common.phone.limit))
            .map_err(broke)?;
        let name = stream::name(&mut says).map_err(broke)?;
        control.set_read_timeout(None).map_err(broke)?;
        lock(&common.told).name = name;
        let (shared, printed) = (Arc::clone(&common), Arc::clone(&server.printed));
        std::thread::Builder::new()
            .name("phone says".to_owned())
            .spawn(move || {
                let why = loop {
                    match stream::said(&mut says) {
                        Ok(Said::Clipboard(text)) => shared.tell(|told| {
                            told.copied = Some(text);
                            told.clipboard = true;
                        }),
                        Ok(Said::Took(_) | Said::Other) => {}
                        Err(why) => break why.to_string(),
                    }
                };
                let ending = shared.lost(printed.complaint().unwrap_or(why));
                shared.tell(|told| told.ended = Some(ending));
            })
            .map_err(broke)?;
        Ok(Self {
            control: Mutex::new(control),
            quality: settings.quality.clone(),
            view_only: request.view_only,
            pointer: Mutex::default(),
            held: Mutex::default(),
            others: Mutex::default(),
            asked: Mutex::default(),
            _server: server,
            common,
        })
    }

    fn send(&self, message: &[u8]) -> Result<(), ProviderError> {
        if let Some(ending) = &lock(&self.common.told).ended {
            return Err(unavailable(
                ending.text.as_deref().unwrap_or("the connection is over"),
            ));
        }
        let mut control = lock(&self.control);
        control.write_all(message).map_err(|why| {
            // Half a message would be taken for the beginning of another.
            let _ = control.shutdown(std::net::Shutdown::Both);
            unavailable(&format!("{}: {why}", self.common.phone.name()))
        })
    }

    fn point(&self, pointer: &mut Pointer, event: &InputModel) -> Result<(), ProviderError> {
        // It is the one of the picture that was seen last, which is what is pointed at.
        let known = lock(&self.common.told).size;
        let size = match known {
            Some((size, _)) => size,
            None => self.common.measure()?,
        };
        let on = |at: Option<i64>, before: i32, room: u32| {
            let last = i64::from(room) - 1;
            let at = at.unwrap_or(i64::from(before)).clamp(0, last);
            i32::try_from(at).unwrap_or(0)
        };
        let side = |side: u32| u16::try_from(side).unwrap_or(u16::MAX);
        pointer.at = input::Place {
            x: on(event.x, pointer.at.x, size.width),
            y: on(event.y, pointer.at.y, size.height),
            width: side(size.width),
            height: side(size.height),
        };
        Ok(())
    }

    fn finger(&self, pointer: &mut Pointer, down: bool) -> Result<(), ProviderError> {
        if pointer.down == down {
            return Ok(());
        }
        pointer.down = down;
        let (motion, held) = if down {
            (Motion::Down, PRIMARY)
        } else {
            (Motion::Up, 0)
        };
        self.send(&input::touch(motion, pointer.at, PRIMARY, held))
    }

    fn button(&self, event: &InputModel, action: &str) -> Result<(), ProviderError> {
        let mut pointer = lock(&self.pointer);
        self.point(&mut pointer, event)?;
        // A phone has no other buttons: they do what its own do.
        let press = |pointer: &mut Pointer, down: bool| match event.button.as_deref() {
            None | Some("left") => self.finger(pointer, down),
            Some("right" | "back") => self.send(&input::back(down)),
            Some("middle") => self.send(&input::key(down, input::HOME, Modifiers::default())),
            Some("forward") => self.send(&input::key(down, input::RECENT, Modifiers::default())),
            Some(_) => Err(ProviderError::unsupported("a phone has no such button")),
        };
        match action {
            "press" => press(&mut pointer, true),
            "release" => press(&mut pointer, false),
            _ => {
                for _ in 0..event.count.unwrap_or(1).min(MANY) {
                    press(&mut pointer, true)?;
                    press(&mut pointer, false)?;
                }
                Ok(())
            }
        }
    }

    fn key(&self, event: &InputModel, action: &str) -> Result<(), ProviderError> {
        let mut letters = [0; 4];
        // A symbol of X11 up to U+00FF is its character.
        let symbol = event
            .keysym
            .filter(|symbol| (0x20..=0x7e).contains(symbol) || (0xa0..=0xff).contains(symbol))
            .and_then(|symbol| char::from_u32(u32::try_from(symbol).ok()?));
        let name = match (event.key.as_deref(), symbol) {
            (Some(name), _) => name,
            (None, Some(symbol)) => symbol.encode_utf8(&mut letters),
            (None, None) => return Err(refuse("no such key")),
        };
        let mut held = lock(&self.held);
        let mut all = name.chars();
        if let (Some(letter), None) = (all.next(), all.next())
            && !letter.is_control()
            && !held.command(letter)
        {
            // What the key types is known here, and the phone's keyboard may be of another country.
            return if action == "release" {
                Ok(())
            } else {
                self.type_text(name)
            };
        }
        let code = input::code(name)
            .ok_or_else(|| ProviderError::unsupported("a phone's keyboard has no such key"))?;
        for down in [true, false] {
            if action == if down { "release" } else { "press" } {
                continue;
            }
            held.hold(name, down);
            self.send(&input::key(down, code, *held))?;
        }
        Ok(())
    }

    fn type_text(&self, text: &str) -> Result<(), ProviderError> {
        let text = text.replace("\r\n", "\n");
        if !input::is_typed(&text) {
            // Letters no keyboard has are pasted.
            self.send(&input::clipboard(0, &text, true)?)?;
            self.common.tell(|told| told.copied = Some(text));
            return Ok(());
        }
        let mut messages = Vec::new();
        for piece in text.split_inclusive(['\n', '\t']) {
            let words = piece.trim_end_matches(['\n', '\t']);
            messages.extend(input::typed(words));
            let end = match piece.as_bytes().last() {
                Some(b'\n') => "enter",
                Some(b'\t') => "tab",
                _ => continue,
            };
            for down in [true, false] {
                if let Some(code) = input::code(end) {
                    messages.extend(input::key(down, code, Modifiers::default()));
                }
            }
        }
        self.send(&messages)
    }

    fn apply(&self, event: &InputModel) -> Result<(), ProviderError> {
        is_display(event.display.as_deref())?;
        let action = event.action.as_deref().unwrap_or("click");
        if !["press", "release", "click"].contains(&action) {
            return Err(refuse("an action is press, release or click"));
        }
        match event.kind.as_str() {
            event_kind::MOVE => {
                let mut pointer = lock(&self.pointer);
                self.point(&mut pointer, event)?;
                let (motion, held) = if pointer.down {
                    (Motion::Move, PRIMARY)
                } else {
                    (Motion::Hover, 0)
                };
                self.send(&input::touch(motion, pointer.at, 0, held))
            }
            event_kind::BUTTON => self.button(event, action),
            event_kind::SCROLL => {
                let mut pointer = lock(&self.pointer);
                self.point(&mut pointer, event)?;
                self.send(&input::scroll(pointer.at, event.dx, event.dy))
            }
            event_kind::KEY => self.key(event, action),
            event_kind::TEXT => self.type_text(event.text.as_deref().unwrap_or_default()),
            _ => Err(ProviderError::unsupported("no such input")),
        }
    }

    /// What was copied on the phone before the session began. A server that tells what is copied does not say it, so one that
    /// is asked does.
    fn copied_before(&self) -> Result<Option<String>, ProviderError> {
        const GET: [u8; 2] = [8, 0];
        let common = &self.common;
        let options =
            "video=false audio=false control=true clipboard_autosync=false power_on=false";
        let (_server, mut streams) = Server::start(&common.phone, &common.place, options, 1)?;
        let mut control = streams.swap_remove(0);
        let mut ask = || {
            control.set_read_timeout(Some(common.phone.limit))?;
            stream::name(&mut control)?;
            control.write_all(&GET)?;
            control.set_read_timeout(Some(COPIED_TAKES))?;
            stream::said(&mut control)
        };
        Ok(match ask() {
            Ok(Said::Clipboard(text)) => Some(text),
            _ => None,
        })
    }

    /// Has somebody see whether the picture changes.
    fn look(&self) {
        let mut others = lock(&self.others);
        others.rolls.retain(|roll| !roll.is_over());
        if others.rolls.is_empty() {
            if others.watch.is_none() {
                others.watch = Watch::start(&self.common).ok();
            }
        } else {
            // A video that is watched tells it too.
            others.watch = None;
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let over = Ending {
            why: vocab::ending::CLOSED.to_owned(),
            text: None,
        };
        let others = std::mem::take(&mut *lock(&self.others));
        for roll in &others.rolls {
            roll.end(over.clone());
        }
        for ear in &others.ears {
            ear.end(over.clone());
        }
    }
}

impl DesktopSession for Session {
    fn state(&self) -> Result<StateModel, ProviderError> {
        let size = self.common.size()?;
        let name = lock(&self.common.told).name.clone();
        let mut state = StateModel {
            active: true,
            displays: vec![DisplayModel {
                id: DISPLAY.to_owned(),
                primary: true,
                width: size.width.into(),
                height: size.height.into(),
                scale: size.scale,
                ..DisplayModel::default()
            }],
            name: Some(name).filter(|name| !name.is_empty()),
            ..StateModel::default()
        };
        if self.view_only {
            state.lacks.push(word::INPUT.to_owned());
        }
        Ok(state)
    }

    fn frame_size(
        &self,
        display: &str,
        region: Option<RectModel>,
    ) -> Result<FrameHeader, ProviderError> {
        is_display(Some(display))?;
        let size = self.common.size()?;
        Ok(Part::of(region, size.width as usize, size.height as usize)?.header())
    }

    fn capture(
        &self,
        display: &str,
        region: Option<RectModel>,
        dst: &mut [u8],
    ) -> Result<FrameHeader, ProviderError> {
        is_display(Some(display))?;
        // What it complains about would be in the picture.
        let data = self.common.phone.run("screencap 2>/dev/null", PICTURE)?;
        let picture = Picture::read(data)?;
        let known = lock(&self.common.told).size;
        let turned = known.is_none_or(|(size, _)| {
            (size.width as usize, size.height as usize) != (picture.width, picture.height)
        });
        if turned {
            let _ = self.common.measure();
        }
        let part = Part::of(region, picture.width, picture.height)?;
        let room = part.width * part.height * 3;
        let dst = dst
            .get_mut(..room)
            .ok_or_else(|| ProviderError::busy("the phone was turned just now"))?;
        picture.write(part, dst);
        Ok(part.header())
    }

    fn input(&self, events: Vec<InputModel>) -> Result<u64, ProviderError> {
        if self.view_only {
            return Err(only_watches());
        }
        for event in &events {
            self.apply(event)?;
        }
        Ok(events.len() as u64)
    }

    fn clipboard_text(&self) -> Result<String, ProviderError> {
        let known = lock(&self.common.told).copied.clone();
        if let Some(text) = known {
            return Ok(text);
        }
        let mut asked = lock(&self.asked);
        if !*asked {
            let before = self.copied_before()?;
            *asked = true;
            let mut told = lock(&self.common.told);
            if told.copied.is_none() {
                told.copied = before;
            }
        }
        let told = lock(&self.common.told);
        Ok(told.copied.clone().unwrap_or_default())
    }

    fn set_clipboard_text(&self, text: &str) -> Result<(), ProviderError> {
        if self.view_only {
            return Err(only_watches());
        }
        self.send(&input::clipboard(0, text, false)?)?;
        self.common.tell(|told| told.copied = Some(text.to_owned()));
        Ok(())
    }

    fn news(&self, wait_ms: u64) -> Result<DesktopNews, ProviderError> {
        self.look();
        let quiet = |told: &mut Told| {
            !(told.changed || told.state || told.clipboard || told.ended.is_some())
        };
        let (mut told, _) = self
            .common
            .happened
            .wait_timeout_while(
                lock(&self.common.told),
                Duration::from_millis(wait_ms),
                quiet,
            )
            .unwrap_or_else(PoisonError::into_inner);
        let mut news = DesktopNews::default();
        news.state = std::mem::take(&mut told.state);
        news.clipboard = std::mem::take(&mut told.clipboard);
        news.ended.clone_from(&told.ended);
        if std::mem::take(&mut told.changed)
            && let Some((size, _)) = told.size
        {
            news.changed.push(ChangedArea {
                display: DISPLAY.to_owned(),
                area: RectModel {
                    x: 0,
                    y: 0,
                    width: size.width.into(),
                    height: size.height.into(),
                },
            });
        }
        Ok(news)
    }

    fn refresh(&self) -> Result<(), ProviderError> {
        self.common.changed();
        Ok(())
    }

    fn sound(&self, wanted: SoundWanted) -> Result<Object<dyn SoundSession>, ProviderError> {
        let (session, ear) = sound::listen(&self.common, &wanted)?;
        let mut others = lock(&self.others);
        others.ears.retain(|ear| !ear.is_over());
        others.ears.push(ear);
        Ok(session)
    }

    fn video(&self, wanted: VideoWanted) -> Result<Object<dyn VideoSession>, ProviderError> {
        is_display(wanted.display.as_deref())?;
        let (session, roll) = video::watch(&self.common, &self.quality, &wanted)?;
        lock(&self.others).rolls.push(roll);
        self.look();
        Ok(session)
    }
}
