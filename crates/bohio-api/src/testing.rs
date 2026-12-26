// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! In-memory sources for tests (feature `testing`): nothing here touches a device, a screen or a network.
//!
//! Each provider is built from a configuration naming a **link**: a shared in-memory endpoint a test reaches with
//! [`terminal_link`], [`desktop_link`], [`power_link`] and [`media_link`], so the test plays the far end (the
//! device a console is wired to, the screen, the BMC). [`library`] registers all four with
//! `Registry::register_local`.

mod carried;

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use guatiao::library::{Object, ProviderError};
use guatiao::{FromValue, Map, Provider, Schema, Status, ToValue};

use self::carried::{Copied, Encoder, Listener, Speaker, Viewer};
use crate::ask::{Asked, Asker, Question};
use crate::clipboard::{ClipboardContents, ClipboardFormats, ClipboardItem};
use crate::desktop::{DesktopSession, DesktopSource};
use crate::media::{BlockReader, MediaSource};
use crate::model::{
    ChangedArea, Delivery, DesktopNews, DesktopOpen, DisplayModel, Ending, FrameHeader, InputModel,
    LineModel, MediaSlot, Notice, PointerModel, PowerState, RectModel, SourceInfo, StateModel,
    TerminalExit, TerminalOpen,
};
use crate::power::PowerSource;
use crate::sound::{SoundSession, SoundWanted};
use crate::terminal::{Terminal, TerminalSource};
use crate::video::{VideoFormat, VideoPacket, VideoSession, VideoWanted};
use crate::vocab;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn registry<T>() -> &'static Mutex<BTreeMap<String, Arc<T>>>
where
    T: LinkKind,
{
    T::registry()
}

trait LinkKind: Sized + 'static {
    fn registry() -> &'static Mutex<BTreeMap<String, Arc<Self>>>;
    fn fresh() -> Self;
}

fn link<T: LinkKind>(name: &str) -> Arc<T> {
    Arc::clone(
        lock(registry::<T>())
            .entry(name.to_owned())
            .or_insert_with(|| Arc::new(T::fresh())),
    )
}

// ---------------------------------------------------------------------------------------------------------------
// Terminal

/// The far end of a fake terminal: what the device would write and read.
#[derive(Debug)]
pub struct TerminalLink {
    output: Mutex<VecDeque<u8>>,
    arrived: Condvar,
    typed: Mutex<Vec<u8>>,
    available: AtomicBool,
    ended: AtomicBool,
    ending: Mutex<Option<Ending>>,
    opened: Mutex<u32>,
    killed: Mutex<u32>,
    notices: Mutex<Vec<Notice>>,
    breaks: Mutex<Vec<u64>>,
    line: Mutex<LineModel>,
}

impl LinkKind for TerminalLink {
    fn registry() -> &'static Mutex<BTreeMap<String, Arc<Self>>> {
        static LINKS: Mutex<BTreeMap<String, Arc<TerminalLink>>> = Mutex::new(BTreeMap::new());
        &LINKS
    }

    fn fresh() -> Self {
        Self {
            output: Mutex::new(VecDeque::new()),
            arrived: Condvar::new(),
            typed: Mutex::new(Vec::new()),
            available: AtomicBool::new(true),
            ended: AtomicBool::new(false),
            ending: Mutex::new(None),
            opened: Mutex::new(0),
            killed: Mutex::new(0),
            notices: Mutex::new(Vec::new()),
            breaks: Mutex::new(Vec::new()),
            line: Mutex::new(LineModel {
                baud_rate: Some(115_200),
                parity: Some("none".to_owned()),
                ..LineModel::default()
            }),
        }
    }
}

impl TerminalLink {
    /// The source has something to tell the person whose terminal is open.
    pub fn say(&self, notice: Notice) {
        lock(&self.notices).push(notice);
    }

    /// The terminal is over for `ending`.
    pub fn end_with(&self, ending: Ending) {
        *lock(&self.ending) = Some(ending);
        self.ended.store(true, Ordering::Release);
        self.arrived.notify_all();
    }

    /// The device writes `bytes`: the terminal's reader gets them.
    pub fn device_writes(&self, bytes: &[u8]) {
        lock(&self.output).extend(bytes.iter().copied());
        self.arrived.notify_all();
    }

    /// What was typed at the terminal so far, taken.
    pub fn typed(&self) -> Vec<u8> {
        std::mem::take(&mut *lock(&self.typed))
    }

    /// Waits up to `limit` for `typed` to hold `want`, answering what it held.
    pub fn typed_within(&self, want: &[u8], limit: Duration) -> Vec<u8> {
        let end = Instant::now() + limit;
        loop {
            let seen = lock(&self.typed).clone();
            if seen.windows(want.len().max(1)).any(|w| w == want) || Instant::now() >= end {
                return seen;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The device is gone (`false`) or back (`true`): `describe` says so at the next `info`.
    pub fn set_available(&self, available: bool) {
        self.available.store(available, Ordering::Release);
    }

    /// The device closes its end: every open terminal reads the end.
    pub fn device_closes(&self) {
        self.ended.store(true, Ordering::Release);
        self.arrived.notify_all();
    }

    /// The device is open again for the next terminal.
    pub fn device_reopens(&self) {
        self.ended.store(false, Ordering::Release);
    }

    /// How long each Break was that reached the device, in milliseconds.
    pub fn breaks(&self) -> Vec<u64> {
        lock(&self.breaks).clone()
    }

    /// How many terminals were opened on it.
    pub fn opened(&self) -> u32 {
        *lock(&self.opened)
    }

    /// How many were killed (the host ended them).
    pub fn killed(&self) -> u32 {
        *lock(&self.killed)
    }
}

/// The in-memory link `name`, made on first use and shared by every source configured with it.
pub fn terminal_link(name: &str) -> Arc<TerminalLink> {
    link(name)
}

/// The settings of the fake terminal provider.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::guatiao)]
pub struct FakeTerminalConfig {
    /// The in-memory link this source is wired to.
    pub link: String,
    /// A console on a line: it starts no program, cannot resize and cannot be signalled. `false` is a terminal that does all
    /// that, and has no line.
    #[map(default = true)]
    pub console: bool,
}

/// A terminal source over a [`TerminalLink`].
#[derive(Debug, Clone, Default, Provider)]
#[provider(
    TerminalSource,
    id = "fake_terminal",
    name = "fake terminal",
    crate = ::guatiao,
    config = FakeTerminalConfig
)]
pub struct FakeTerminal {
    link: Option<Arc<TerminalLink>>,
    console: bool,
}

impl TryFrom<FakeTerminalConfig> for FakeTerminal {
    type Error = ProviderError;

    fn try_from(config: FakeTerminalConfig) -> Result<Self, Self::Error> {
        Ok(Self {
            link: Some(terminal_link(&config.link)),
            console: config.console,
        })
    }
}

impl FakeTerminal {
    fn link(&self) -> Result<&Arc<TerminalLink>, ProviderError> {
        self.link
            .as_ref()
            .ok_or_else(|| ProviderError::new(Status::GUATIAO_ERR_NULL, "no link"))
    }
}

impl TerminalSource for FakeTerminal {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        let link = self.link()?;
        let info = if self.console {
            SourceInfo::new(
                "fake_terminal",
                &[
                    vocab::terminal::READ,
                    vocab::terminal::WRITE,
                    vocab::terminal::BREAK,
                    vocab::terminal::LINE,
                ],
                &[
                    vocab::terminal::RESIZE,
                    vocab::terminal::SIGNALS,
                    vocab::terminal::EXIT_STATUS,
                    vocab::terminal::PROGRAMS,
                ],
            )
        } else {
            SourceInfo::new(
                "fake_terminal",
                &[
                    vocab::terminal::READ,
                    vocab::terminal::WRITE,
                    vocab::terminal::RESIZE,
                    vocab::terminal::SIGNALS,
                    vocab::terminal::PROGRAMS,
                ],
                &[vocab::terminal::BREAK, vocab::terminal::LINE],
            )
        };
        Ok(if link.available.load(Ordering::Acquire) {
            info
        } else {
            info.unavailable("the fake device is unplugged")
        })
    }

    fn open(&self, request: TerminalOpen) -> Result<Object<dyn Terminal>, ProviderError> {
        let link = self.link()?;
        if !link.available.load(Ordering::Acquire) {
            return Err(crate::unavailable("the fake device is unplugged"));
        }
        if self.console && request.program.is_some() {
            return Err(ProviderError::new(
                Status::GUATIAO_ERR_BAD_VALUE,
                "this console starts no program",
            ));
        }
        *lock(&link.opened) += 1;
        Ok(FakeSession {
            link: Arc::clone(link),
            console: self.console,
            done: AtomicBool::new(false),
            size: Mutex::new((request.cols, request.rows)),
        }
        .into_object())
    }
}

struct FakeSession {
    link: Arc<TerminalLink>,
    console: bool,
    done: AtomicBool,
    size: Mutex<(u16, u16)>,
}

impl Terminal for FakeSession {
    fn read(&self, dst: &mut [u8], wait_ms: u64) -> Result<i64, ProviderError> {
        let end = Instant::now() + Duration::from_millis(wait_ms);
        let mut output = lock(&self.link.output);
        loop {
            if !output.is_empty() {
                let count = dst.len().min(output.len());
                for slot in dst.iter_mut().take(count) {
                    *slot = output.pop_front().unwrap_or(0);
                }
                return Ok(i64::try_from(count).unwrap_or(i64::MAX));
            }
            if self.done.load(Ordering::Acquire) || self.link.ended.load(Ordering::Acquire) {
                return Ok(-1);
            }
            let now = Instant::now();
            if now >= end {
                return Ok(0);
            }
            output = self
                .link
                .arrived
                .wait_timeout(output, end - now)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    fn write(&self, data: &[u8]) -> Result<u64, ProviderError> {
        if self.done.load(Ordering::Acquire) || self.link.ended.load(Ordering::Acquire) {
            return Err(crate::unavailable("the fake device closed"));
        }
        lock(&self.link.typed).extend_from_slice(data);
        Ok(data.len() as u64)
    }

    fn kill(&self) -> Result<TerminalExit, ProviderError> {
        if !self.done.swap(true, Ordering::AcqRel) {
            *lock(&self.link.killed) += 1;
        }
        self.link.arrived.notify_all();
        Ok(TerminalExit::default())
    }

    fn ending(&self) -> Result<Option<Ending>, ProviderError> {
        Ok(lock(&self.link.ending).clone())
    }

    fn exit(&self) -> Result<Option<TerminalExit>, ProviderError> {
        Ok(
            (!self.console && self.done.load(Ordering::Acquire)).then_some(TerminalExit {
                code: Some(0),
                signal: None,
            }),
        )
    }

    fn resize(&self, cols: u16, rows: u16) -> Result<(), ProviderError> {
        if self.console {
            return Err(ProviderError::unsupported("a console has no size"));
        }
        *lock(&self.size) = (cols, rows);
        Ok(())
    }

    fn signal(&self, name: &str) -> Result<Delivery, ProviderError> {
        if self.console {
            return Err(ProviderError::unsupported(
                "a console has no program to signal",
            ));
        }
        Ok(Delivery {
            delivered: matches!(name, "interrupt" | "terminate" | "hangup" | "quit" | "kill"),
            ended: false,
            message: None,
        })
    }

    fn notices(&self) -> Result<Vec<Notice>, ProviderError> {
        Ok(std::mem::take(&mut *lock(&self.link.notices)))
    }

    fn send_break(&self, millis: u64) -> Result<(), ProviderError> {
        if !self.console {
            return Err(ProviderError::unsupported("a program has no Break"));
        }
        lock(&self.link.breaks).push(millis);
        Ok(())
    }

    fn line(&self) -> Result<LineModel, ProviderError> {
        if !self.console {
            return Err(ProviderError::unsupported("a program has no line"));
        }
        Ok(lock(&self.link.line).clone())
    }

    fn set_line(&self, line: LineModel) -> Result<LineModel, ProviderError> {
        self.line()?;
        if let Some(parity) = &line.parity
            && !["none", "odd", "even"].contains(&parity.as_str())
        {
            return Err(ProviderError::bad_value("parity is none, odd or even"));
        }
        let mut now = lock(&self.link.line);
        if line.baud_rate.is_some() {
            now.baud_rate = line.baud_rate;
        }
        if line.parity.is_some() {
            now.parity = line.parity;
        }
        Ok(now.clone())
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Desktop

/// The one display of a fake desktop.
const DISPLAY: &str = "fake-1";

/// The pixels of a fake desktop, and what happened to it.
#[derive(Debug)]
struct Shown {
    width: u64,
    height: u64,
    rgb: Vec<[u8; 3]>,
    name: Option<String>,
    pointer: Option<(PointerModel, Vec<u8>)>,
    ended: Option<Ending>,
    /// What each session has not been told yet, by its number.
    untold: BTreeMap<u64, DesktopNews>,
    sessions: u64,
}

impl Shown {
    fn whole(&self) -> RectModel {
        RectModel {
            x: 0,
            y: 0,
            width: self.width,
            height: self.height,
        }
    }

    fn fill(&mut self, rgb: [u8; 3]) {
        let count = usize::try_from(self.width * self.height).unwrap_or(0);
        self.rgb = vec![rgb; count];
        let area = self.whole();
        self.tell(|news| news.changed = vec![changed(area)]);
    }

    fn tell(&mut self, happened: impl Fn(&mut DesktopNews)) {
        for news in self.untold.values_mut() {
            happened(news);
        }
    }
}

fn text_item(text: &str) -> ClipboardItem {
    ClipboardItem::new(vocab::clipboard::TEXT, text.as_bytes().to_vec())
}

fn changed(area: RectModel) -> ChangedArea {
    ChangedArea {
        display: DISPLAY.to_owned(),
        area,
    }
}

/// The smallest area that holds both.
fn joined(one: RectModel, two: RectModel) -> RectModel {
    let (x, y) = (one.x.min(two.x), one.y.min(two.y));
    RectModel {
        x,
        y,
        width: (one.x + one.width).max(two.x + two.width) - x,
        height: (one.y + one.height).max(two.y + two.height) - y,
    }
}

/// The screen of a fake desktop, which a test paints and reads the input of.
#[derive(Debug)]
pub struct DesktopLink {
    shown: Mutex<Shown>,
    happened: Condvar,
    input: Mutex<Vec<InputModel>>,
    clipboard: Mutex<Copied>,
    speakers: Mutex<Vec<Arc<Speaker>>>,
    encoders: Mutex<Vec<Arc<Encoder>>>,
    opened: Mutex<Vec<DesktopOpen>>,
    available: AtomicBool,
    tells: AtomicBool,
    pixels_read: AtomicU64,
}

impl LinkKind for DesktopLink {
    fn registry() -> &'static Mutex<BTreeMap<String, Arc<Self>>> {
        static LINKS: Mutex<BTreeMap<String, Arc<DesktopLink>>> = Mutex::new(BTreeMap::new());
        &LINKS
    }

    fn fresh() -> Self {
        Self {
            shown: Mutex::new(Shown {
                width: 8,
                height: 4,
                rgb: vec![[10, 20, 30]; 32],
                name: None,
                pointer: None,
                ended: None,
                untold: BTreeMap::new(),
                sessions: 0,
            }),
            happened: Condvar::new(),
            input: Mutex::new(Vec::new()),
            clipboard: Mutex::new(Copied::default()),
            speakers: Mutex::new(Vec::new()),
            encoders: Mutex::new(Vec::new()),
            opened: Mutex::new(Vec::new()),
            available: AtomicBool::new(true),
            tells: AtomicBool::new(true),
            pixels_read: AtomicU64::new(0),
        }
    }
}

impl DesktopLink {
    fn change(&self, change: impl FnOnce(&mut Shown)) {
        change(&mut lock(&self.shown));
        self.happened.notify_all();
    }

    /// Fills the screen with one colour.
    pub fn paint(&self, rgb: [u8; 3]) {
        self.change(|shown| shown.fill(rgb));
    }

    /// Fills `area` of the screen, as much of it as there is, with one colour.
    pub fn paint_area(&self, area: RectModel, rgb: [u8; 3]) {
        self.change(|shown| {
            for y in area.y..(area.y + area.height).min(shown.height) {
                for x in area.x..(area.x + area.width).min(shown.width) {
                    let at = usize::try_from(y * shown.width + x).unwrap_or(usize::MAX);
                    if let Some(pixel) = shown.rgb.get_mut(at) {
                        *pixel = rgb;
                    }
                }
            }
            shown.tell(|news| {
                let known = news.changed.first().map(|known| known.area);
                let area = known.map_or(area, |known| joined(known, area));
                news.changed = vec![changed(area)];
            });
        });
    }

    /// Resizes the screen, which keeps the colour of its first pixel.
    pub fn resize(&self, width: u64, height: u64) {
        self.change(|shown| {
            let rgb = shown.rgb.first().copied().unwrap_or_default();
            (shown.width, shown.height) = (width, height);
            shown.tell(|news| news.state = true);
            shown.fill(rgb);
        });
    }

    /// Names the desktop.
    pub fn set_name(&self, name: &str) {
        self.change(|shown| {
            shown.name = Some(name.to_owned());
            shown.tell(|news| news.state = true);
        });
    }

    /// Gives the pointer a picture: `rgba` is as many bytes as `picture` says.
    pub fn set_pointer(&self, picture: PointerModel, rgba: Vec<u8>) {
        self.change(|shown| {
            shown.pointer = Some((picture, rgba));
            shown.tell(|news| news.pointer = true);
        });
    }

    /// Puts text on the clipboard, as somebody at the desktop does.
    pub fn copy(&self, text: &str) {
        self.copy_items(vec![text_item(text)], false);
    }

    /// Puts the same content on the clipboard in several formats; `private` is what a password manager says of its own.
    pub fn copy_items(&self, items: Vec<ClipboardItem>, private: bool) {
        lock(&self.clipboard).put(items, private);
        self.change(|shown| shown.tell(|news| news.clipboard = true));
    }

    /// Plays `frames` to everybody who listens, a sample of the left and one of the right in each, 48000 a second.
    pub fn play(&self, frames: &[[i16; 2]]) {
        for speaker in lock(&self.speakers).iter() {
            speaker.play(frames);
        }
    }

    /// How many listen, or did until they went without a word.
    pub fn listeners(&self) -> usize {
        let mut speakers = lock(&self.speakers);
        speakers.retain(|speaker| Arc::strong_count(speaker) > 1);
        speakers.len()
    }

    /// Sends a coded picture to everybody who watches the video, which is H.264 by name only.
    pub fn film(&self, packet: &VideoPacket) {
        for encoder in lock(&self.encoders).iter() {
            encoder.show(packet.clone());
        }
    }

    /// The video is of another format from here on.
    pub fn film_as(&self, format: &VideoFormat) {
        for encoder in lock(&self.encoders).iter() {
            encoder.turn(format.clone());
        }
    }

    /// How many watch the video, and how often they asked for a key.
    pub fn viewers(&self) -> (usize, u32) {
        let mut encoders = lock(&self.encoders);
        encoders.retain(|encoder| Arc::strong_count(encoder) > 1);
        let keys = encoders.iter().map(|encoder| encoder.keys_wanted()).sum();
        (encoders.len(), keys)
    }

    /// Rings the bell.
    pub fn ring(&self) {
        self.change(|shown| shown.tell(|news| news.bell = true));
    }

    /// Tells the sessions something for a person.
    pub fn say(&self, notice: Notice) {
        self.change(|shown| shown.tell(|news| news.notices.push(notice.clone())));
    }

    /// Ends every session.
    pub fn end(&self, ending: Ending) {
        for speaker in lock(&self.speakers).iter() {
            speaker.end(ending.clone());
        }
        for encoder in lock(&self.encoders).iter() {
            encoder.end(ending.clone());
        }
        self.change(|shown| shown.ended = Some(ending));
    }

    /// The input events taken so far.
    pub fn input(&self) -> Vec<InputModel> {
        lock(&self.input).clone()
    }

    /// How the sessions opened by `open_with` were asked for.
    pub fn opened(&self) -> Vec<DesktopOpen> {
        lock(&self.opened).clone()
    }

    /// How many pixels were read from it.
    pub fn pixels_read(&self) -> u64 {
        self.pixels_read.load(Ordering::Acquire)
    }

    /// The desktop is reachable (`true`) or not.
    pub fn set_available(&self, available: bool) {
        self.available.store(available, Ordering::Release);
    }

    /// Whether it tells what changes (`true`, as it is at first) or is one that has to be looked at.
    pub fn set_tells(&self, tells: bool) {
        self.tells.store(tells, Ordering::Release);
    }
}

/// The in-memory desktop `name`.
pub fn desktop_link(name: &str) -> Arc<DesktopLink> {
    link(name)
}

/// The settings of the fake desktop provider.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::guatiao)]
pub struct FakeDesktopConfig {
    /// The in-memory desktop this source shows.
    pub link: String,
}

/// A desktop source over a [`DesktopLink`].
#[derive(Debug, Clone, Default, Provider)]
#[provider(
    DesktopSource,
    id = "fake_desktop",
    name = "fake desktop",
    crate = ::guatiao,
    config = FakeDesktopConfig
)]
pub struct FakeDesktop {
    link: Option<Arc<DesktopLink>>,
}

impl TryFrom<FakeDesktopConfig> for FakeDesktop {
    type Error = ProviderError;

    fn try_from(config: FakeDesktopConfig) -> Result<Self, Self::Error> {
        Ok(Self {
            link: Some(desktop_link(&config.link)),
        })
    }
}

impl DesktopSource for FakeDesktop {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        let link = self.linked()?;
        let mut offers = vec![
            vocab::desktop::CAPTURE,
            vocab::desktop::INPUT,
            vocab::desktop::CLIPBOARD,
            vocab::desktop::CLIPBOARD_FORMATS,
            vocab::desktop::SOUND,
            vocab::desktop::VIDEO,
            vocab::desktop::POINTER_PICTURE,
            vocab::desktop::RESIZE,
        ];
        let mut lacks = vec![
            vocab::desktop::LOCK_DETECTION,
            vocab::desktop::MULTI_DISPLAY,
        ];
        let news = [vocab::desktop::NEWS, vocab::desktop::REFRESH];
        if link.tells.load(Ordering::Acquire) {
            offers.extend(news);
        } else {
            lacks.extend(news);
        }
        let info = SourceInfo::new("fake_desktop", &offers, &lacks);
        Ok(if link.available.load(Ordering::Acquire) {
            info
        } else {
            info.unavailable("the fake screen is off")
        })
    }

    fn open(&self) -> Result<Object<dyn DesktopSession>, ProviderError> {
        let link = self.linked()?;
        if !link.available.load(Ordering::Acquire) {
            return Err(crate::unavailable("the fake screen is off"));
        }
        let mut shown = lock(&link.shown);
        shown.sessions += 1;
        let number = shown.sessions;
        let first = DesktopNews {
            changed: vec![changed(shown.whole())],
            ..DesktopNews::default()
        };
        shown.untold.insert(number, first);
        Ok(FakeScreen {
            link: Arc::clone(link),
            number,
        }
        .into_object())
    }

    fn open_with(
        &self,
        request: DesktopOpen,
        _asker: Object<dyn Asker>,
    ) -> Result<Object<dyn DesktopSession>, ProviderError> {
        lock(&self.linked()?.opened).push(request);
        self.open()
    }
}

impl FakeDesktop {
    fn linked(&self) -> Result<&Arc<DesktopLink>, ProviderError> {
        self.link
            .as_ref()
            .ok_or_else(|| ProviderError::new(Status::GUATIAO_ERR_NULL, "no link"))
    }
}

struct FakeScreen {
    link: Arc<DesktopLink>,
    number: u64,
}

impl Drop for FakeScreen {
    fn drop(&mut self) {
        lock(&self.link.shown).untold.remove(&self.number);
    }
}

impl FakeScreen {
    fn check(display: &str) -> Result<(), ProviderError> {
        if display == DISPLAY {
            Ok(())
        } else {
            Err(ProviderError::new(
                Status::GUATIAO_ERR_NOT_FOUND,
                "no such display",
            ))
        }
    }

    fn tells(&self) -> Result<(), ProviderError> {
        if self.link.tells.load(Ordering::Acquire) {
            Ok(())
        } else {
            Err(ProviderError::unsupported("this screen tells nothing"))
        }
    }
}

impl DesktopSession for FakeScreen {
    fn state(&self) -> Result<StateModel, ProviderError> {
        let shown = lock(&self.link.shown);
        Ok(StateModel {
            user: Some("fake".to_owned()),
            active: true,
            displays: vec![DisplayModel {
                id: DISPLAY.to_owned(),
                name: Some("Fake".to_owned()),
                primary: true,
                x: 0,
                y: 0,
                width: shown.width,
                height: shown.height,
                scale: 1.0,
                rotation: None,
            }],
            name: shown.name.clone(),
            ..StateModel::default()
        })
    }

    fn frame_size(
        &self,
        display: &str,
        region: Option<RectModel>,
    ) -> Result<FrameHeader, ProviderError> {
        Self::check(display)?;
        let RectModel { width, height, .. } =
            region.unwrap_or_else(|| lock(&self.link.shown).whole());
        Ok(FrameHeader { width, height })
    }

    fn capture(
        &self,
        display: &str,
        region: Option<RectModel>,
        dst: &mut [u8],
    ) -> Result<FrameHeader, ProviderError> {
        Self::check(display)?;
        let shown = lock(&self.link.shown);
        let area = region.unwrap_or_else(|| shown.whole());
        let header = FrameHeader {
            width: area.width,
            height: area.height,
        };
        let bad = |why: &str| ProviderError::new(Status::GUATIAO_ERR_BAD_VALUE, why);
        if area.x + area.width > shown.width || area.y + area.height > shown.height {
            return Err(bad("the region is not inside the display"));
        }
        let target = usize::try_from(header.len())
            .ok()
            .and_then(|wanted| dst.get_mut(..wanted))
            .ok_or_else(|| bad("the buffer is too small"))?;
        let mut pixels = target.as_chunks_mut::<3>().0.iter_mut();
        for y in area.y..area.y + area.height {
            for x in area.x..area.x + area.width {
                let at = usize::try_from(y * shown.width + x).unwrap_or(usize::MAX);
                if let (Some(to), Some(from)) = (pixels.next(), shown.rgb.get(at)) {
                    *to = *from;
                }
            }
        }
        let count = header.width * header.height;
        self.link.pixels_read.fetch_add(count, Ordering::AcqRel);
        Ok(header)
    }

    fn input(&self, events: Vec<InputModel>) -> Result<u64, ProviderError> {
        let count = events.len() as u64;
        lock(&self.link.input).extend(events);
        Ok(count)
    }

    fn clipboard_text(&self) -> Result<String, ProviderError> {
        Ok(lock(&self.link.clipboard).text())
    }

    fn set_clipboard_text(&self, text: &str) -> Result<(), ProviderError> {
        lock(&self.link.clipboard).put(vec![text_item(text)], false);
        Ok(())
    }

    fn clipboard_formats(&self) -> Result<ClipboardFormats, ProviderError> {
        Ok(lock(&self.link.clipboard).formats())
    }

    fn clipboard(
        &self,
        formats: Vec<String>,
        limit: u64,
    ) -> Result<ClipboardContents, ProviderError> {
        let copied = lock(&self.link.clipboard);
        let mut answer = ClipboardContents::within(copied.revision, &copied.items, &formats, limit);
        answer.private = copied.private;
        Ok(answer)
    }

    fn set_clipboard(&self, items: Vec<ClipboardItem>) -> Result<Vec<String>, ProviderError> {
        use vocab::clipboard::{HTML, PNG, RTF, TEXT};
        let mut items = items;
        items.retain(|item| [TEXT, HTML, RTF, PNG].contains(&&*item.format));
        if items.is_empty() {
            return Err(ProviderError::unsupported("none of these formats is known"));
        }
        let taken = items.iter().map(|item| item.format.clone()).collect();
        lock(&self.link.clipboard).put(items, false);
        Ok(taken)
    }

    fn sound(&self, _wanted: SoundWanted) -> Result<Object<dyn SoundSession>, ProviderError> {
        let speaker = Arc::new(Speaker::default());
        lock(&self.link.speakers).push(Arc::clone(&speaker));
        Ok(Listener(speaker).into_object())
    }

    fn video(&self, wanted: VideoWanted) -> Result<Object<dyn VideoSession>, ProviderError> {
        if wanted.display.is_some_and(|display| display != DISPLAY) {
            return Err(ProviderError::new(
                Status::GUATIAO_ERR_NOT_FOUND,
                "the fake desktop has no such display",
            ));
        }
        if !wanted
            .codecs
            .iter()
            .any(|codec| codec == vocab::video::H264)
        {
            return Err(ProviderError::unsupported("the fake encoder writes h264"));
        }
        let (width, height) = {
            let shown = lock(&self.link.shown);
            (shown.width, shown.height)
        };
        let mut format = VideoFormat::new(vocab::video::H264, width, height);
        format.framing = Some(vocab::video::ANNEX_B.to_owned());
        let encoder = Arc::new(Encoder::new(format));
        lock(&self.link.encoders).push(Arc::clone(&encoder));
        Ok(Viewer(encoder).into_object())
    }

    fn news(&self, wait_ms: u64) -> Result<DesktopNews, ProviderError> {
        self.tells()?;
        let end = Instant::now() + Duration::from_millis(wait_ms);
        let mut shown = lock(&self.link.shown);
        loop {
            let mut news = shown
                .untold
                .get_mut(&self.number)
                .map(std::mem::take)
                .unwrap_or_default();
            news.ended.clone_from(&shown.ended);
            let left = end.saturating_duration_since(Instant::now());
            if !news.is_empty() || left.is_zero() {
                return Ok(news);
            }
            shown = self
                .link
                .happened
                .wait_timeout(shown, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    fn pointer_picture(&self, dst: &mut [u8]) -> Result<Option<PointerModel>, ProviderError> {
        let shown = lock(&self.link.shown);
        Ok(shown.pointer.as_ref().map(|(picture, rgba)| {
            if let Some(target) = dst.get_mut(..rgba.len()) {
                target.copy_from_slice(rgba);
            }
            *picture
        }))
    }

    fn resize(&self, display: &str, width: u64, height: u64) -> Result<String, ProviderError> {
        Self::check(display)?;
        if width == 0 || height == 0 {
            return Err(ProviderError::new(
                Status::GUATIAO_ERR_REFUSED,
                "a screen has at least one pixel",
            ));
        }
        self.link.resize(width, height);
        Ok(vocab::desktop::DONE.to_owned())
    }

    fn refresh(&self) -> Result<(), ProviderError> {
        self.tells()?;
        self.link.change(|shown| {
            let area = shown.whole();
            if let Some(news) = shown.untold.get_mut(&self.number) {
                news.changed = vec![changed(area)];
            }
        });
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Power

/// The system a fake power source controls, which a test reads and can make slow.
#[derive(Debug)]
pub struct PowerLink {
    state: Mutex<String>,
    log: Mutex<Vec<String>>,
    delay: Mutex<Duration>,
    available: AtomicBool,
}

impl LinkKind for PowerLink {
    fn registry() -> &'static Mutex<BTreeMap<String, Arc<Self>>> {
        static LINKS: Mutex<BTreeMap<String, Arc<PowerLink>>> = Mutex::new(BTreeMap::new());
        &LINKS
    }

    fn fresh() -> Self {
        Self {
            state: Mutex::new(vocab::power_state::OFF.to_owned()),
            log: Mutex::new(Vec::new()),
            delay: Mutex::new(Duration::ZERO),
            available: AtomicBool::new(true),
        }
    }
}

impl PowerLink {
    /// The actions taken so far, in order.
    pub fn actions(&self) -> Vec<String> {
        lock(&self.log).clone()
    }

    /// Every action takes this long before it answers.
    pub fn set_delay(&self, delay: Duration) {
        *lock(&self.delay) = delay;
    }

    /// The system is reachable (`true`) or not.
    pub fn set_available(&self, available: bool) {
        self.available.store(available, Ordering::Release);
    }

    /// The system's power state now.
    pub fn state(&self) -> String {
        lock(&self.state).clone()
    }
}

/// The in-memory system `name`.
pub fn power_link(name: &str) -> Arc<PowerLink> {
    link(name)
}

/// The settings of the fake power provider.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::guatiao)]
pub struct FakePowerConfig {
    /// The in-memory system this source controls.
    pub link: String,
    /// The actions the source takes (every one when empty).
    #[map(default)]
    pub actions: Vec<String>,
}

/// A power source over a [`PowerLink`].
#[derive(Debug, Clone, Default, Provider)]
#[provider(
    PowerSource,
    id = "fake_power",
    name = "fake power",
    crate = ::guatiao,
    config = FakePowerConfig
)]
pub struct FakePower {
    link: Option<Arc<PowerLink>>,
    actions: Vec<String>,
}

impl TryFrom<FakePowerConfig> for FakePower {
    type Error = ProviderError;

    fn try_from(config: FakePowerConfig) -> Result<Self, Self::Error> {
        let actions = if config.actions.is_empty() {
            vocab::power::ACTIONS
                .iter()
                .map(|word| (*word).to_owned())
                .collect()
        } else {
            config.actions
        };
        Ok(Self {
            link: Some(power_link(&config.link)),
            actions,
        })
    }
}

impl FakePower {
    fn link(&self) -> Result<&Arc<PowerLink>, ProviderError> {
        self.link
            .as_ref()
            .ok_or_else(|| ProviderError::new(Status::GUATIAO_ERR_NULL, "no link"))
    }
}

impl PowerSource for FakePower {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        let link = self.link()?;
        let lacks: Vec<&str> = vocab::power::ACTIONS
            .iter()
            .copied()
            .filter(|action| !self.actions.iter().any(|have| have == action))
            .collect();
        let mut offers: Vec<&str> = vec![vocab::power::STATUS];
        offers.extend(self.actions.iter().map(String::as_str));
        let info = SourceInfo::new("fake_power", &offers, &lacks);
        Ok(if link.available.load(Ordering::Acquire) {
            info
        } else {
            info.unavailable("the fake system cannot be reached")
        })
    }

    fn state(&self) -> Result<PowerState, ProviderError> {
        let link = self.link()?;
        if !link.available.load(Ordering::Acquire) {
            return Err(crate::unavailable("the fake system cannot be reached"));
        }
        Ok(PowerState {
            state: lock(&link.state).clone(),
            done: true,
        })
    }

    fn act(&self, action: &str) -> Result<PowerState, ProviderError> {
        let link = self.link()?;
        if !vocab::power::ACTIONS.contains(&action) {
            return Err(ProviderError::new(
                Status::GUATIAO_ERR_BAD_VALUE,
                "not a power action",
            ));
        }
        if !self.actions.iter().any(|have| have == action) {
            return Err(ProviderError::unsupported(
                "this source does not take that action",
            ));
        }
        if !link.available.load(Ordering::Acquire) {
            return Err(crate::unavailable("the fake system cannot be reached"));
        }
        let delay = *lock(&link.delay);
        if !delay.is_zero() {
            std::thread::sleep(delay);
        }
        lock(&link.log).push(action.to_owned());
        let mut state = lock(&link.state);
        match action {
            "on" | "cycle" | "reset" => vocab::power_state::ON.clone_into(&mut state),
            "off" | "soft_off" => vocab::power_state::OFF.clone_into(&mut state),
            _ => {}
        }
        Ok(PowerState {
            state: state.clone(),
            done: true,
        })
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Media

/// The virtual-media slots of a fake system, and what the fake read of an inserted file.
#[derive(Debug)]
pub struct MediaLink {
    slots: Mutex<BTreeMap<String, MediaSlot>>,
    read: Mutex<BTreeMap<String, Vec<u8>>>,
}

impl LinkKind for MediaLink {
    fn registry() -> &'static Mutex<BTreeMap<String, Arc<Self>>> {
        static LINKS: Mutex<BTreeMap<String, Arc<MediaLink>>> = Mutex::new(BTreeMap::new());
        &LINKS
    }

    fn fresh() -> Self {
        let slots = ["cd", "floppy"]
            .into_iter()
            .map(|slot| {
                (
                    slot.to_owned(),
                    MediaSlot {
                        slot: slot.to_owned(),
                        ..MediaSlot::default()
                    },
                )
            })
            .collect();
        Self {
            slots: Mutex::new(slots),
            read: Mutex::new(BTreeMap::new()),
        }
    }
}

impl MediaLink {
    /// Everything the fake read of the image inserted through `insert_reader` in `slot`.
    pub fn read_of(&self, slot: &str) -> Option<Vec<u8>> {
        lock(&self.read).get(slot).cloned()
    }
}

/// The in-memory media of system `name`.
pub fn media_link(name: &str) -> Arc<MediaLink> {
    link(name)
}

/// The settings of the fake media provider.
#[derive(ToValue, FromValue, Schema, Debug, Clone, PartialEq, Eq)]
#[map(crate = ::guatiao)]
pub struct FakeMediaConfig {
    /// The in-memory system whose media this source serves.
    pub link: String,
}

/// A media source over a [`MediaLink`]; `insert_reader` reads the whole image at once, as a BMC that copies it would.
#[derive(Debug, Clone, Default, Provider)]
#[provider(
    MediaSource,
    id = "fake_media",
    name = "fake media",
    crate = ::guatiao,
    config = FakeMediaConfig
)]
pub struct FakeMedia {
    link: Option<Arc<MediaLink>>,
}

impl TryFrom<FakeMediaConfig> for FakeMedia {
    type Error = ProviderError;

    fn try_from(config: FakeMediaConfig) -> Result<Self, Self::Error> {
        Ok(Self {
            link: Some(media_link(&config.link)),
        })
    }
}

impl FakeMedia {
    fn link(&self) -> Result<&Arc<MediaLink>, ProviderError> {
        self.link
            .as_ref()
            .ok_or_else(|| ProviderError::new(Status::GUATIAO_ERR_NULL, "no link"))
    }

    fn slot(
        &self,
        name: &str,
        change: impl FnOnce(&mut MediaSlot),
    ) -> Result<MediaSlot, ProviderError> {
        let link = self.link()?;
        let mut slots = lock(&link.slots);
        let slot = slots
            .get_mut(name)
            .ok_or_else(|| ProviderError::new(Status::GUATIAO_ERR_NOT_FOUND, "no such slot"))?;
        change(slot);
        Ok(slot.clone())
    }
}

impl MediaSource for FakeMedia {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        self.link()?;
        Ok(SourceInfo::new(
            "fake_media",
            &[
                vocab::media::STATUS,
                vocab::media::INSERT_URL,
                vocab::media::INSERT_READER,
                vocab::media::EJECT,
            ],
            &[],
        ))
    }

    fn status(&self) -> Result<Vec<MediaSlot>, ProviderError> {
        Ok(lock(&self.link()?.slots).values().cloned().collect())
    }

    fn insert_url(&self, slot: &str, url: &str) -> Result<MediaSlot, ProviderError> {
        let shown = url.split(['?', '#']).next().unwrap_or("").to_owned();
        self.slot(slot, |slot| {
            slot.inserted = true;
            slot.image = Some(shown);
        })
    }

    fn insert_reader(
        &self,
        slot: &str,
        name: &str,
        reader: Object<dyn BlockReader>,
    ) -> Result<MediaSlot, ProviderError> {
        let size = BlockReader::size(&*reader)?;
        let mut image = vec![0_u8; usize::try_from(size).unwrap_or(0)];
        let mut at = 0_usize;
        while at < image.len() {
            let want = (image.len() - at).min(64 * 1024);
            let got = reader.read_at(at as u64, &mut image[at..at + want])?;
            if got == 0 {
                break;
            }
            at += usize::try_from(got).unwrap_or(0);
        }
        image.truncate(at);
        let link = self.link()?;
        let described = self.slot(slot, |slot| {
            slot.inserted = true;
            slot.image = Some(name.to_owned());
            slot.size = Some(size);
        })?;
        lock(&link.read).insert(slot.to_owned(), image);
        Ok(described)
    }

    fn eject(&self, slot: &str) -> Result<MediaSlot, ProviderError> {
        self.slot(slot, |slot| {
            slot.inserted = false;
            slot.image = None;
            slot.size = None;
        })
    }
}

guatiao::local_providers!(
    id = "bohio-api-testing",
    version = env!("CARGO_PKG_VERSION"),
    providers = [FakeTerminal, FakeDesktop, FakePower, FakeMedia]
);

/// What a [`FakeAsker`] makes of one question.
#[derive(Debug, Clone)]
pub enum FakeAnswer {
    /// Fills in these fields.
    Fills(Vec<(&'static str, String)>),
    /// Accepts the identity the question asks about.
    Trusts,
    /// Ends it with this outcome.
    Ends(&'static str),
    /// Never answers: the question stands until it is withdrawn.
    Stands,
}

/// What a [`FakeAsker`] was asked.
#[derive(Debug, Default)]
pub struct Questions {
    asked: Mutex<Vec<Question>>,
    withdrawn: AtomicU32,
}

impl Questions {
    /// Every question, in order.
    pub fn asked(&self) -> Vec<Question> {
        lock(&self.asked).clone()
    }

    /// The kinds of every question, in order.
    pub fn kinds(&self) -> Vec<String> {
        lock(&self.asked)
            .iter()
            .map(|question| question.kind.clone())
            .collect()
    }

    /// How many were let go of while they stood.
    pub fn withdrawn(&self) -> u32 {
        self.withdrawn.load(Ordering::Acquire)
    }
}

/// Somebody who answers as a test says.
pub struct FakeAsker {
    who: String,
    answers: Box<dyn Fn(&Question) -> FakeAnswer + Send + Sync>,
    questions: Arc<Questions>,
}

impl FakeAsker {
    /// `who`, answering by `answers`; the second half is what it was asked.
    pub fn answering(
        who: &str,
        answers: impl Fn(&Question) -> FakeAnswer + Send + Sync + 'static,
    ) -> (Object<dyn Asker>, Arc<Questions>) {
        let questions = Arc::new(Questions::default());
        let asker = Self {
            who: who.to_owned(),
            answers: Box::new(answers),
            questions: Arc::clone(&questions),
        };
        (asker.into_object(), questions)
    }
}

impl Asker for FakeAsker {
    fn who(&self) -> Result<String, ProviderError> {
        Ok(self.who.clone())
    }

    fn answered_by(&self) -> Result<String, ProviderError> {
        Ok(vocab::ask::PROGRAM.to_owned())
    }

    fn ask(&self, question: Question) -> Result<Object<dyn Asked>, ProviderError> {
        let answer = (self.answers)(&question);
        lock(&self.questions.asked).push(question.clone());
        Ok(FakeAsked {
            question,
            answer,
            questions: Arc::clone(&self.questions),
        }
        .into_object())
    }
}

struct FakeAsked {
    question: Question,
    answer: FakeAnswer,
    questions: Arc<Questions>,
}

impl Asked for FakeAsked {
    fn outcome(&self, wait_ms: u64) -> Result<Option<String>, ProviderError> {
        Ok(Some(match &self.answer {
            FakeAnswer::Fills(_) | FakeAnswer::Trusts => vocab::ask::ANSWERED.to_owned(),
            FakeAnswer::Ends(outcome) => (*outcome).to_owned(),
            FakeAnswer::Stands => {
                std::thread::sleep(Duration::from_millis(wait_ms));
                return Ok(None);
            }
        }))
    }

    fn values(&self) -> Result<Map, ProviderError> {
        let mut values = Map::new();
        match &self.answer {
            FakeAnswer::Fills(fields) => {
                for (name, text) in fields {
                    values.set(name, text.as_str());
                }
            }
            FakeAnswer::Trusts => {
                if let Some(identity) = &self.question.identity {
                    values.set(Question::TRUSTED, identity.fingerprint.as_str());
                }
            }
            FakeAnswer::Ends(_) | FakeAnswer::Stands => {}
        }
        Ok(values)
    }
}

impl Drop for FakeAsked {
    fn drop(&mut self) {
        if matches!(self.answer, FakeAnswer::Stands) {
            self.questions.withdrawn.fetch_add(1, Ordering::AcqRel);
        }
    }
}
