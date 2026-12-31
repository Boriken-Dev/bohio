//! One connection: a thread of its own serves it, and the session is a view of what it holds.

use std::sync::mpsc::{SyncSender, sync_channel};
use std::sync::{Arc, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use bohio_api::guatiao::Status;
use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::model::{
    DesktopNews, DesktopOpen, DisplayModel, Ending, FrameHeader, InputModel, PointerModel,
    RectModel, StateModel,
};
use bohio_api::vocab::{desktop as word, ending, pixels as format, severity};
use bohio_api::{Asker, DesktopSession, SoundSession, SoundWanted, pixels, unavailable};
use tokio::sync::mpsc;

use crate::asking::Asking;
use crate::clipboard::{Inbox, LONGEST};
use crate::connect::Plan;
use crate::far::{Command, Far, Shared, lock};
use crate::screen::{Clip, DISPLAY};
use crate::{SIDES, Settings, refuse};

/// How many things wait for the thread, at most, before nothing more is taken.
const WAITING: usize = 256;

/// How long a picture that is not here yet is waited for, as after the size changed.
const FIRST_PICTURE: Duration = Duration::from_secs(10);

/// How long the far side's clipboard is waited for.
const ANSWER: Duration = Duration::from_secs(5);

/// How long one wait for news lasts when the wish has no end that can be counted.
const QUIET: Duration = Duration::from_secs(60);

/// The bytes of a pixel of the picture: blue, green, red and one more.
const PIXEL: usize = 4;

/// The longest text that is put on the clipboard, in bytes: it is at most four times as long on the way.
const TEXT: usize = LONGEST / 4;

/// Something to tell the person, as a code and words.
type Note = Option<(&'static str, &'static str)>;

fn no_display(name: &str) -> ProviderError {
    ProviderError::new(
        Status::GUATIAO_ERR_NOT_FOUND,
        &format!("there is no display {name}"),
    )
}

fn only_watches() -> ProviderError {
    ProviderError::unsupported("this session only watches")
}

fn header(width: usize, height: usize) -> FrameHeader {
    FrameHeader {
        width: width as u64,
        height: height as u64,
    }
}

/// The side of a desktop nearest to `wanted`.
fn side(wanted: u64) -> u16 {
    let (least, most) = (*SIDES.start(), *SIDES.end());
    u16::try_from(wanted).unwrap_or(most).clamp(least, most)
}

/// `host` and `port` as a person reads them.
fn machine_at(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

pub(crate) struct Session {
    shared: Arc<Shared>,
    commands: mpsc::Sender<Command>,
    view_only: bool,
    /// Sound was agreed on as the connection was made.
    sound: bool,
    thread: Option<JoinHandle<()>>,
}

impl Session {
    pub(crate) fn open(
        settings: &Settings,
        request: &DesktopOpen,
        asker: Object<dyn Asker>,
    ) -> Result<Self, ProviderError> {
        if let Some(display) = request.display.as_deref().filter(|name| *name != DISPLAY) {
            return Err(no_display(display));
        }
        let machine = machine_at(&settings.host, settings.port);
        // The width of a desktop is even (MS-RDPEDISP 2.2.2.2.1).
        let size = (
            request.width.map_or(settings.width, side) & !1,
            request.height.map_or(settings.height, side),
        );
        let shared = Arc::new(Shared::new());
        let asking = Asking::new(asker, &machine, settings.fingerprint.as_deref());
        let plan = Plan {
            settings: settings.clone(),
            machine: machine.clone(),
            asking: Arc::new(asking),
            size,
            inbox: Inbox::default(),
            ears: shared.ears.clone(),
            h264: shared.h264.clone(),
        };
        let (commands, theirs) = mpsc::channel(WAITING);
        let (opened, answer) = sync_channel(1);
        let shown = Arc::clone(&shared);
        let thread = std::thread::Builder::new()
            .name("rdp".to_owned())
            .spawn(move || serve(&plan, &shown, theirs, &opened))
            .map_err(|why| unavailable(&why.to_string()))?;
        let note = answer
            .recv()
            .map_err(|_| unavailable(&format!("{machine}: the connection broke")))??;
        let session = Self {
            shared,
            commands,
            view_only: request.view_only,
            sound: settings.sound,
            thread: Some(thread),
        };
        session.first_picture(settings.limit, &machine)?;
        if let Some((code, words)) = note {
            session
                .shared
                .with(|screen| screen.notice(severity::WARNING, code, words));
        }
        Ok(session)
    }

    /// Waits until the server has sent a picture: before that it would be read as black.
    fn pictured(&self, limit: Duration) -> Option<String> {
        let (screen, _) = self
            .shared
            .changed
            .wait_timeout_while(lock(&self.shared.screen), limit, |screen| {
                !screen.ready && screen.ended.is_none()
            })
            .unwrap_or_else(PoisonError::into_inner);
        if screen.ready {
            return None;
        }
        let why = screen.ended.as_ref().and_then(|ended| ended.text.clone());
        Some(why.unwrap_or_else(|| "the server has sent no picture".to_owned()))
    }

    fn first_picture(&self, limit: Duration, machine: &str) -> Result<(), ProviderError> {
        match self.pictured(limit) {
            None => Ok(()),
            Some(why) => Err(unavailable(&format!("{machine}: {why}"))),
        }
    }

    fn command(&self, command: Command) -> Result<(), ProviderError> {
        self.commands.try_send(command).map_err(|why| match why {
            mpsc::error::TrySendError::Full(_) => {
                ProviderError::busy("the machine takes nothing at the moment")
            }
            mpsc::error::TrySendError::Closed(_) => unavailable("the connection is over"),
        })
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
        if !self.sound || self.shared.ears.agreed() == Some(false) {
            lacks.push(word::SOUND.to_owned());
        }
        let screen = lock(&self.shared.screen);
        if !screen.resizable {
            lacks.push(word::RESIZE.to_owned());
        }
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
        if let Some(why) = self.pictured(FIRST_PICTURE) {
            return Err(ProviderError::gone(&why));
        }
        let picture = lock(&self.shared.picture);
        let all = (picture.width().into(), picture.height().into());
        let (left, top, width, height) = part(all, display, region)?;
        let size = header(width, height);
        let (pixel, row, stride) = pixels::layout(size, format, stride, dst.len())?;
        for (y, to) in (top..top + height).zip(dst.chunks_mut(stride)) {
            let start = (y * all.0 + left) * PIXEL;
            let from = picture.data()[start..start + width * PIXEL]
                .as_chunks::<PIXEL>()
                .0;
            for (from, to) in from.iter().zip(to[..row].chunks_exact_mut(pixel)) {
                let [blue, green, red, _] = *from;
                let ordered = if format == format::BGRA8 {
                    [blue, green, red]
                } else {
                    [red, green, blue]
                };
                to[..3].copy_from_slice(&ordered);
                if let Some(opacity) = to.get_mut(3) {
                    *opacity = 255;
                }
            }
        }
        Ok(size)
    }

    fn input(&self, events: Vec<InputModel>) -> Result<u64, ProviderError> {
        if self.view_only {
            return Err(only_watches());
        }
        let size = lock(&self.shared.screen).size();
        let mut hands = lock(&self.shared.hands);
        // All of it or nothing: what is held changes only with what is sent.
        let mut next = hands.clone();
        let mut out = Vec::new();
        for event in &events {
            next.apply(event, size, &mut out)?;
        }
        if !out.is_empty() {
            self.command(Command::Input(out))?;
        }
        *hands = next;
        Ok(events.len() as u64)
    }

    fn clipboard_text(&self) -> Result<String, ProviderError> {
        let end = Instant::now() + ANSWER;
        let mut screen = lock(&self.shared.screen);
        loop {
            match &screen.clipboard {
                Clip::Held(text) => return Ok(text.clone()),
                Clip::Empty => return Ok(String::new()),
                Clip::There => {
                    self.command(Command::Paste)?;
                    screen.clipboard = Clip::Awaited;
                }
                Clip::Awaited => {}
            }
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() || screen.ended.is_some() {
                screen.clipboard = Clip::There;
                return Err(unavailable("the machine has not sent its clipboard"));
            }
            (screen, _) = self
                .shared
                .changed
                .wait_timeout(screen, left)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    fn set_clipboard_text(&self, text: &str) -> Result<(), ProviderError> {
        if self.view_only {
            return Err(only_watches());
        }
        if text.len() > TEXT {
            return Err(refuse("the text is too long for the clipboard"));
        }
        {
            let mut screen = lock(&self.shared.screen);
            self.command(Command::Offer)?;
            screen.clipboard = Clip::Held(text.to_owned());
        }
        self.shared.changed.notify_all();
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
        let (width, height) = (side(width) & !1, side(height));
        let (now, resizable) = {
            let screen = lock(&self.shared.screen);
            (screen.size(), screen.resizable)
        };
        if now == (usize::from(width), usize::from(height)) {
            return Ok(word::DONE.to_owned());
        }
        if !resizable {
            return Err(ProviderError::refused(
                "the machine has not opened the channel a new size is asked over",
            ));
        }
        self.command(Command::Resize(width, height))?;
        Ok(word::LATER.to_owned())
    }

    fn sound(&self, _wanted: SoundWanted) -> Result<Object<dyn SoundSession>, ProviderError> {
        if !self.sound {
            return Err(ProviderError::unsupported(
                "the connection was made without sound, which the setting `sound` asks for",
            ));
        }
        if self.shared.ears.agreed() == Some(false) {
            return Err(ProviderError::unsupported(
                "the machine has no sound in a form that is taken here",
            ));
        }
        Ok(self.shared.ears.listen())
    }

    fn refresh(&self) -> Result<(), ProviderError> {
        self.shared.with(|screen| screen.tell_all());
        self.command(Command::Refresh)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.shared.left.notify_one();
        if let Some(thread) = self.thread.take() {
            // A thread that panicked has said so through its guard.
            let _ = thread.join();
        }
    }
}

/// Says that the session is over when the thread ends, however it ends.
struct Over<'a>(&'a Shared, Ending);

impl Drop for Over<'_> {
    fn drop(&mut self) {
        self.0.ears.end(&self.1);
        self.0.with(|screen| screen.ended = Some(self.1.clone()));
    }
}

/// The thread of one connection. `opened` hears that there is one, or why there is none.
fn serve(
    plan: &Plan,
    shared: &Shared,
    mut commands: mpsc::Receiver<Command>,
    opened: &SyncSender<Result<Note, ProviderError>>,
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
        let connected = match plan.connect().await {
            Ok(connected) => connected,
            Err(why) => {
                let _ = opened.send(Err(why));
                return;
            }
        };
        let note = connected.notice;
        let mut far = Far::new(connected, plan.inbox.clone(), shared);
        let mut over = Over(
            shared,
            Ending {
                why: ending::LOST.to_owned(),
                text: Some("the connection broke".to_owned()),
            },
        );
        if opened.send(Ok(note)).is_err() {
            return;
        }
        over.1 = tokio::select! {
            biased;
            () = shared.left.notified() => Ending {
                why: ending::CLOSED.to_owned(),
                text: None,
            },
            ended = far.attend(shared, &mut commands) => ended,
        };
        drop(over);
        far.leave(shared, &mut commands).await;
    });
}
