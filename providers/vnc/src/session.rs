//! One connection: a thread of its own reads the picture and sends what is typed, and the session is a view of what it
//! holds.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use bohio_api::guatiao::Status;
use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::model::{
    DesktopNews, DesktopOpen, DisplayModel, Ending, FrameHeader, InputModel, PointerModel,
    RectModel, StateModel,
};
use bohio_api::vocab::{desktop as word, ending, input, pixels as format, severity};
use bohio_api::{DesktopSession, SoundSession, SoundWanted, pixels, unavailable};
use coqui_vnc::{Buttons, ClipboardItem, Feature, Key, Session as Desktop};

use crate::asking::Asking;
use crate::far::{Far, Hand, QUIET, Shared, run};
use crate::screen::{DISPLAY, Screen};
use crate::{refuse, sound};

/// How many logins one opening tries.
pub(crate) const LOGINS: usize = 3;

/// How many bytes wait to be sent, at most, before nothing more is taken.
const UNSENT: usize = 16 * 1024;

/// How many clicks or notches one event makes, at most.
const MANY: u64 = 100;

/// How long a server may take to send its first picture to a host that reads it at once.
const FIRST_PICTURE: Duration = Duration::from_secs(10);

/// How long letting go of a console waits for its goodbye. Without that the controller keeps the console taken, for ever as it
/// is set up at the factory, and the program may end right after.
const GOODBYE: Duration = Duration::from_secs(5);

/// The bytes of a pixel of the picture: blue, green, red, opacity.
pub(crate) const PIXEL: usize = 4;

const NOT_ENCRYPTED: &str =
    "This connection is not encrypted: what is shown and typed can be read on the way.";

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn no_display(name: &str) -> ProviderError {
    ProviderError::new(
        Status::GUATIAO_ERR_NOT_FOUND,
        &format!("there is no display {name}"),
    )
}

fn header(width: usize, height: usize) -> FrameHeader {
    FrameHeader {
        width: width as u64,
        height: height as u64,
    }
}

/// What a connection turned out to be.
struct Opened {
    encrypted: bool,
    /// How much longer than usual the first picture may take.
    patience: Duration,
    hand: Hand,
}

/// A way to connect.
pub(crate) trait Way: Send + 'static {
    async fn connect(&self) -> Result<Far, ProviderError>;

    /// How much longer than usual the first picture may take.
    fn patience(&self) -> Duration {
        Duration::ZERO
    }
}

/// `host` and `port` as a person reads them.
pub(crate) fn machine_at(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

/// Runs `future` until `limit`, counted from `start` without the time questions stand. `None` when it took longer.
pub(crate) async fn within<F: Future>(
    asking: &Asking,
    limit: Duration,
    start: Instant,
    future: F,
) -> Option<F::Output> {
    let mut future = std::pin::pin!(future);
    loop {
        let spent = start.elapsed().saturating_sub(asking.stood());
        let left = (limit + asking.patience()).saturating_sub(spent);
        if left.is_zero() {
            return None;
        }
        if let Ok(output) = tokio::time::timeout(left, &mut future).await {
            return Some(output);
        }
    }
}

/// The buttons a pointer has, by their names here. A wheel is four of them, which no program names.
const BUTTONS: [(&str, Buttons); 9] = [
    ("left", Buttons::LEFT),
    ("middle", Buttons::MIDDLE),
    ("right", Buttons::RIGHT),
    ("back", Buttons::BACK),
    ("forward", Buttons::FORWARD),
    ("wheel up", Buttons::WHEEL_UP),
    ("wheel down", Buttons::WHEEL_DOWN),
    ("wheel left", Buttons::WHEEL_LEFT),
    ("wheel right", Buttons::WHEEL_RIGHT),
];
const UP: usize = 5;
const DOWN: usize = 6;
const LEFT: usize = 7;
const RIGHT: usize = 8;

/// Which of [`BUTTONS`] are held down.
#[derive(Clone, Copy, Default)]
struct Held([bool; BUTTONS.len()]);

impl Held {
    fn with(mut self, button: usize, down: bool) -> Self {
        self.0[button] = down;
        self
    }

    fn buttons(self) -> Buttons {
        BUTTONS
            .iter()
            .zip(self.0)
            .filter(|(_, held)| *held)
            .fold(Buttons::NONE, |all, ((_, button), _)| all | *button)
    }
}

pub(crate) struct Session {
    shared: Arc<Shared>,
    hand: Hand,
    view_only: bool,
    /// Where the pointer is and which of its buttons are down.
    pointer: Mutex<(u16, u16, Held)>,
}

impl Session {
    /// Connects to `machine` in the given way, and waits up to `limit` for its first picture.
    pub(crate) fn open(
        way: impl Way,
        machine: &str,
        limit: Duration,
        request: &DesktopOpen,
    ) -> Result<Self, ProviderError> {
        if let Some(display) = request.display.as_deref().filter(|name| *name != DISPLAY) {
            return Err(no_display(display));
        }
        let shared = Arc::new(Shared::default());
        let (opened, answer) = std::sync::mpsc::sync_channel(1);
        let theirs = Arc::clone(&shared);
        std::thread::Builder::new()
            .name("vnc".to_owned())
            .spawn(move || serve(&way, &theirs, &opened))
            .map_err(|why| unavailable(&why.to_string()))?;
        let far = answer
            .recv()
            .map_err(|_| unavailable(&format!("{machine}: the connection broke")))??;
        let session = Self {
            shared,
            hand: far.hand,
            view_only: request.view_only,
            pointer: Mutex::default(),
        };
        session.first_picture(limit + far.patience, machine, far.encrypted)?;
        if let (Some(width), Some(height)) = (request.width, request.height) {
            // A wish: the session's state says what came of it.
            let _ = session.resize(DISPLAY, width, height);
        }
        Ok(session)
    }

    fn first_picture(
        &self,
        limit: Duration,
        machine: &str,
        encrypted: bool,
    ) -> Result<(), ProviderError> {
        let (mut screen, _) = self
            .shared
            .changed
            .wait_timeout_while(lock(&self.shared.screen), limit, |screen| {
                !screen.ready && screen.ended.is_none()
            })
            .unwrap_or_else(PoisonError::into_inner);
        if !screen.ready {
            let why = match &screen.ended {
                Some(Ending {
                    why,
                    text: Some(text),
                }) if why == ending::REFUSED => {
                    return Err(ProviderError::refused(&format!("{machine}: {text}")));
                }
                Some(Ending {
                    text: Some(text), ..
                }) => text.as_str(),
                Some(_) => "the connection broke",
                None if screen.size() == (0, 0) => "it has no desktop for this account",
                None => "it sent no picture in time",
            };
            return Err(unavailable(&format!("{machine}: {why}")));
        }
        if !encrypted {
            screen.notice(severity::WARNING, "not_encrypted", NOT_ENCRYPTED);
        }
        Ok(())
    }

    /// Does something at the desktop, unless it is gone or takes nothing.
    fn send<T>(&self, act: impl FnOnce(&mut Desktop) -> T) -> Result<T, ProviderError> {
        if lock(&self.shared.screen).ended.is_some() {
            return Err(unavailable("the connection is over"));
        }
        self.hand
            .act(|desktop| (desktop.unsent() < UNSENT).then(|| act(desktop)))
            .ok_or_else(|| ProviderError::busy("the machine takes nothing at the moment"))
    }

    fn point(
        &self,
        event: &InputModel,
        buttons: impl FnOnce(Held) -> Held,
    ) -> Result<(), ProviderError> {
        let (width, height) = lock(&self.shared.screen).size();
        let mut pointer = lock(&self.pointer);
        let on = |at: Option<i64>, before: u16, room: usize| match at {
            Some(at) => {
                let last = i64::try_from(room.saturating_sub(1)).unwrap_or(0);
                u16::try_from(at.clamp(0, last)).unwrap_or(u16::MAX)
            }
            None => before,
        };
        *pointer = (
            on(event.x, pointer.0, width),
            on(event.y, pointer.1, height),
            buttons(pointer.2),
        );
        let (x, y, held) = *pointer;
        self.send(|desktop| desktop.pointer(x, y, held.buttons()))
    }

    /// Presses and lets go of `button`, `times` times.
    fn click(&self, event: &InputModel, button: usize, times: u64) -> Result<(), ProviderError> {
        for _ in 0..times.min(MANY) {
            self.point(event, |held| held.with(button, true))?;
            self.point(event, |held| held.with(button, false))?;
        }
        Ok(())
    }

    fn key(&self, keysym: u32, down: bool) -> Result<(), ProviderError> {
        self.send(|desktop| desktop.key(Key::new(keysym), down))
    }

    fn apply(&self, event: &InputModel) -> Result<(), ProviderError> {
        if let Some(display) = event.display.as_deref().filter(|name| *name != DISPLAY) {
            return Err(no_display(display));
        }
        let action = event.action.as_deref().unwrap_or("click");
        if !["press", "release", "click"].contains(&action) {
            return Err(refuse("an action is press, release or click"));
        }
        match event.kind.as_str() {
            input::MOVE => self.point(event, |held| held),
            input::BUTTON => {
                let name = event.button.as_deref().unwrap_or("left");
                let button = BUTTONS
                    .iter()
                    .position(|(each, _)| *each == name)
                    .ok_or_else(|| ProviderError::unsupported("VNC has no such button"))?;
                match action {
                    "press" => self.point(event, |held| held.with(button, true)),
                    "release" => self.point(event, |held| held.with(button, false)),
                    _ => self.click(event, button, event.count.unwrap_or(1)),
                }
            }
            input::SCROLL => {
                // Down and up, right and left are buttons of their own.
                for (notches, forth, back) in [(event.dy, DOWN, UP), (event.dx, RIGHT, LEFT)] {
                    let button = if notches > 0 { forth } else { back };
                    self.click(event, button, notches.unsigned_abs())?;
                }
                Ok(())
            }
            input::KEY => {
                let keysym = match (event.keysym, event.key.as_deref()) {
                    (Some(keysym), _) => u32::try_from(keysym).ok(),
                    (None, Some(name)) => bohio_x11::keysym_of(name),
                    (None, None) => None,
                }
                .ok_or_else(|| refuse("no such key"))?;
                if action != "release" {
                    self.key(keysym, true)?;
                }
                if action != "press" {
                    self.key(keysym, false)?;
                }
                Ok(())
            }
            input::TEXT => self.type_text(event.text.as_deref().unwrap_or_default()),
            _ => Err(ProviderError::unsupported("no such input")),
        }
    }

    fn type_text(&self, text: &str) -> Result<(), ProviderError> {
        let keysym = |letter: char| match letter {
            '\n' => bohio_x11::keysym_of("enter"),
            '\t' => bohio_x11::keysym_of("tab"),
            // The name of a letter means its key, which types the small one.
            'A'..='Z' => Some(u32::from(letter)),
            _ => bohio_x11::keysym_of(letter.encode_utf8(&mut [0; 4])),
        };
        let keys: Option<Vec<u32>> = text.replace("\r\n", "\n").chars().map(keysym).collect();
        // All of it or nothing.
        for key in keys.ok_or_else(|| refuse("a character of the text has no key"))? {
            self.key(key, true)?;
            self.key(key, false)?;
        }
        Ok(())
    }
}

impl Session {
    /// Waits until the server has sent a picture: before that it would be read as black.
    fn pictured(&self) -> Result<(), ProviderError> {
        let screen = lock(&self.shared.screen);
        let (screen, _) = self
            .shared
            .changed
            .wait_timeout_while(screen, FIRST_PICTURE, |screen| {
                !screen.ready && screen.ended.is_none()
            })
            .unwrap_or_else(PoisonError::into_inner);
        if screen.ready {
            Ok(())
        } else {
            Err(ProviderError::gone("the server has sent no picture"))
        }
    }
}

/// Where `region` of `display` is: its left, top, width and height.
fn part(
    (width, height): (usize, usize),
    display: &str,
    region: Option<RectModel>,
) -> Result<(usize, usize, usize, usize), ProviderError> {
    if display != DISPLAY {
        return Err(no_display(display));
    }
    let Some(region) = region else {
        return Ok((0, 0, width, height));
    };
    let clip = |start: u64, length: u64, room: usize| {
        let start = usize::try_from(start).unwrap_or(room).min(room);
        let length = usize::try_from(length).unwrap_or(room);
        (start, length.min(room - start))
    };
    let (left, columns) = clip(region.x, region.width, width);
    let (top, rows) = clip(region.y, region.height, height);
    if columns == 0 || rows == 0 {
        return Err(refuse("the region is not on the display"));
    }
    Ok((left, top, columns, rows))
}

impl DesktopSession for Session {
    fn state(&self) -> Result<StateModel, ProviderError> {
        let mut lacks = Vec::new();
        if self.view_only {
            lacks.push(word::INPUT.to_owned());
        }
        if !sound::has(&self.hand) {
            lacks.push(word::SOUND.to_owned());
        }
        let screen = lock(&self.shared.screen);
        let (width, height) = screen.size();
        Ok(StateModel {
            active: true,
            displays: vec![DisplayModel {
                id: DISPLAY.to_owned(),
                primary: true,
                width: width as u64,
                height: height as u64,
                scale: 1.0,
                ..DisplayModel::default()
            }],
            name: screen.name.clone(),
            locks: screen.locks,
            lacks,
            ..StateModel::default()
        })
    }

    fn frame_size(
        &self,
        display: &str,
        region: Option<RectModel>,
    ) -> Result<FrameHeader, ProviderError> {
        let (_, _, width, height) = part(lock(&self.shared.screen).size(), display, region)?;
        Ok(header(width, height))
    }

    fn capture(
        &self,
        display: &str,
        region: Option<RectModel>,
        dst: &mut [u8],
    ) -> Result<FrameHeader, ProviderError> {
        let row = self.frame_size(display, region)?.width * 3;
        self.read_pixels(display, region, format::RGB8, row, dst)
    }

    fn read_pixels(
        &self,
        display: &str,
        region: Option<RectModel>,
        format: &str,
        stride: u64,
        dst: &mut [u8],
    ) -> Result<FrameHeader, ProviderError> {
        self.pictured()?;
        self.hand.act(|desktop| {
            let picture = desktop.picture();
            let all = (picture.width().into(), picture.height().into());
            let (left, top, width, height) = part(all, display, region)?;
            let size = header(width, height);
            let (pixel, row, stride) = pixels::layout(size, format, stride, dst.len())?;
            let from = |y: usize| {
                let start = (y * all.0 + left) * PIXEL;
                &picture.pixels()[start..start + width * PIXEL]
            };
            for (y, to) in (top..top + height).zip(dst.chunks_mut(stride)) {
                let to = &mut to[..row];
                if format == format::BGRA8 {
                    to.copy_from_slice(from(y));
                    continue;
                }
                let from = from(y).as_chunks::<PIXEL>().0;
                for (from, to) in from.iter().zip(to.chunks_exact_mut(pixel)) {
                    to[..3].copy_from_slice(&[from[2], from[1], from[0]]);
                    if let Some(opacity) = to.get_mut(3) {
                        *opacity = 255;
                    }
                }
            }
            Ok(size)
        })
    }

    fn input(&self, events: Vec<InputModel>) -> Result<u64, ProviderError> {
        if self.view_only {
            return Err(ProviderError::unsupported("this session only watches"));
        }
        for event in &events {
            self.apply(event)?;
        }
        Ok(events.len() as u64)
    }

    fn clipboard_text(&self) -> Result<String, ProviderError> {
        Ok(lock(&self.shared.screen)
            .clipboard
            .clone()
            .unwrap_or_default())
    }

    fn set_clipboard_text(&self, text: &str) -> Result<(), ProviderError> {
        if self.view_only {
            return Err(ProviderError::unsupported("this session only watches"));
        }
        if self.hand.is_console() {
            return Err(ProviderError::unsupported("a console has no clipboard"));
        }
        // A plain VNC server takes Latin-1.
        let plain = text.chars().all(|letter| u32::from(letter) <= 0xff);
        let given = self.send(|desktop| {
            let takes = plain || desktop.supports(Feature::ExtendedClipboard);
            if takes {
                desktop.offer_clipboard(vec![ClipboardItem::Text(text.to_owned())]);
            }
            takes
        })?;
        if !given {
            return Err(ProviderError::unsupported(
                "the clipboard of this server takes only the letters of western Europe",
            ));
        }
        lock(&self.shared.screen).clipboard = Some(text.to_owned());
        Ok(())
    }

    fn news(&self, wait_ms: u64) -> Result<DesktopNews, ProviderError> {
        let end = Instant::now().checked_add(Duration::from_millis(wait_ms));
        let mut screen = lock(&self.shared.screen);
        loop {
            let news = screen.take_news();
            let left = end.map_or(QUIET, |end| end.saturating_duration_since(Instant::now()));
            if !news.is_empty() || left.is_zero() {
                return Ok(news);
            }
            (screen, _) = self
                .shared
                .changed
                .wait_timeout(screen, left)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    fn pointer_picture(&self, dst: &mut [u8]) -> Result<Option<PointerModel>, ProviderError> {
        let screen = lock(&self.shared.screen);
        let Some((model, picture)) = &screen.pointer else {
            return Ok(None);
        };
        if let Some(room) = dst.get_mut(..picture.len()) {
            room.copy_from_slice(picture);
        }
        Ok(Some(*model))
    }

    fn resize(&self, display: &str, width: u64, height: u64) -> Result<String, ProviderError> {
        if display != DISPLAY {
            return Err(no_display(display));
        }
        if self.hand.is_console() {
            return Err(ProviderError::unsupported(
                "the size of a console is what the server shows",
            ));
        }
        let side = |length: u64| u16::try_from(length).ok().filter(|length| *length > 0);
        let (Some(width), Some(height)) = (side(width), side(height)) else {
            return Err(refuse("a side of a VNC desktop has 1 to 65535 pixels"));
        };
        if lock(&self.shared.screen).size() == (usize::from(width), usize::from(height)) {
            return Ok(word::DONE.to_owned());
        }
        self.send(|desktop| desktop.resize(width, height))?
            .map_err(|_| {
                ProviderError::unsupported("the machine does not let the size be changed")
            })?;
        Ok(word::LATER.to_owned())
    }

    fn sound(&self, _wanted: SoundWanted) -> Result<Object<dyn SoundSession>, ProviderError> {
        sound::listen(&self.shared, &self.hand)
    }

    fn refresh(&self) -> Result<(), ProviderError> {
        lock(&self.shared.screen).tell_all();
        self.hand.act(|desktop| desktop.request_update(false));
        Ok(())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.shared.left.notify_one();
        if self.hand.is_console() {
            let screen = lock(&self.shared.screen);
            let open = |screen: &mut Screen| screen.ended.is_none();
            drop(
                self.shared
                    .changed
                    .wait_timeout_while(screen, GOODBYE, open),
            );
        }
    }
}

/// The thread of one connection. `opened` hears what it is, or why there is none.
fn serve(
    way: &impl Way,
    shared: &Shared,
    opened: &std::sync::mpsc::SyncSender<Result<Opened, ProviderError>>,
) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    let runtime = match runtime {
        Ok(runtime) => runtime,
        Err(why) => {
            let _ = opened.send(Err(unavailable(&why.to_string())));
            return;
        }
    };
    runtime.block_on(async {
        match way.connect().await {
            Ok(far) => {
                let hand = far.hand();
                let (name, width, height) = hand.act(|desktop| {
                    let picture = desktop.picture();
                    (desktop.name().to_owned(), picture.width(), picture.height())
                });
                shared.with(|screen| {
                    screen.name = Some(name).filter(|name| !name.is_empty());
                    screen.resize(width, height);
                });
                let state = Opened {
                    encrypted: far.is_encrypted(),
                    patience: way.patience(),
                    hand,
                };
                if opened.send(Ok(state)).is_ok() {
                    run(far, shared).await;
                }
            }
            Err(why) => drop(opened.send(Err(why))),
        }
    });
}
