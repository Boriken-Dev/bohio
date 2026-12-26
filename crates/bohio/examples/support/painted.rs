//! A desktop that exists only in memory: two displays of painted pixels, input that paints and records, a clipboard.
//! The tests and the `gui_host` example include it with `#[path]`; nothing here touches a screen.
#![allow(dead_code, reason = "each includer uses some of it")]

use std::sync::Mutex;

use bohio::gui::{Capabilities, Changes, Desktop, DesktopState, Frame, GuiError, Pointer};
use bohio_api::{ClipboardContents, ClipboardFormat, ClipboardFormats, ClipboardItem};
use bohio_proto::gui::{Button, ButtonAction, Display, DisplayId, InputEvent, KeyAction, Rect};

/// The side of the square a click paints.
pub const MARK: u32 = 5;
/// The colour of the square a click paints.
pub const CLICK: [u8; 3] = [255, 0, 0];

struct Screen {
    id: DisplayId,
    width: u32,
    height: u32,
    rgb: Vec<u8>,
}

struct Inner {
    screens: Vec<Screen>,
    pointer: (usize, i32, i32),
    active: bool,
    locked: Option<bool>,
    log: Vec<String>,
    clipboard: String,
    /// What it holds beside the text, once it takes formats.
    formats: Option<Vec<ClipboardItem>>,
    /// What happened since it was last asked, once it tells.
    news: Option<Changes>,
    calls: u32,
    cursor_calls: u32,
}

/// The painted desktop. Display `0` is 320 by 200 and primary; display `1` is 160 by 100.
pub struct Painted {
    inner: Mutex<Inner>,
}

/// The colour a pixel of a display starts with: a pattern a snapshot must reproduce exactly.
pub fn pattern(display: u32, x: u32, y: u32) -> [u8; 3] {
    [
        (x * 7 + display * 50) as u8,
        (y * 11) as u8,
        ((x ^ y) * 3) as u8,
    ]
}

impl Painted {
    pub fn new() -> Self {
        let screens = [(0_u32, 320_u32, 200_u32), (1, 160, 100)]
            .into_iter()
            .map(|(index, width, height)| {
                let mut rgb = Vec::with_capacity((width * height * 3) as usize);
                for y in 0..height {
                    for x in 0..width {
                        rgb.extend_from_slice(&pattern(index, x, y));
                    }
                }
                Screen {
                    id: DisplayId(index.to_string()),
                    width,
                    height,
                    rgb,
                }
            })
            .collect();
        Self {
            inner: Mutex::new(Inner {
                screens,
                pointer: (0, 0, 0),
                active: true,
                locked: Some(false),
                log: Vec::new(),
                clipboard: String::new(),
                formats: None,
                news: None,
                calls: 0,
                cursor_calls: 0,
            }),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// From now on it tells what happens.
    pub fn tell(&self, news: Changes) {
        self.lock().news = Some(news);
    }

    pub fn set_locked(&self, locked: Option<bool>) {
        self.lock().locked = locked;
    }

    pub fn set_active(&self, active: bool) {
        self.lock().active = active;
    }

    /// Fills a rectangle of a display.
    pub fn paint(&self, display: usize, rect: Rect, color: [u8; 3]) {
        paint(&mut self.lock().screens[display], rect, color);
    }

    /// Fills a rectangle of a display with `color(x, y)` for each of its pixels.
    pub fn paint_with(&self, display: usize, rect: Rect, color: impl Fn(u32, u32) -> [u8; 3]) {
        let mut inner = self.lock();
        let screen = &mut inner.screens[display];
        for y in rect.y..(rect.y + rect.height).min(screen.height) {
            for x in rect.x..(rect.x + rect.width).min(screen.width) {
                let at = ((y * screen.width + x) * 3) as usize;
                screen.rgb[at..at + 3].copy_from_slice(&color(x, y));
            }
        }
    }

    /// Gives a display a new size, filled with the starting pattern.
    pub fn resize(&self, display: usize, width: u32, height: u32) {
        let mut inner = self.lock();
        let screen = &mut inner.screens[display];
        screen.width = width;
        screen.height = height;
        screen.rgb.clear();
        for y in 0..height {
            for x in 0..width {
                screen.rgb.extend_from_slice(&pattern(display as u32, x, y));
            }
        }
    }

    /// Every input event the desktop took, as text: `press:leftx1@0:5,6`, `key:enter:click`, `text:abc`.
    pub fn log(&self) -> Vec<String> {
        self.lock().log.clone()
    }

    pub fn clipboard(&self) -> String {
        self.lock().clipboard.clone()
    }

    /// Lets the clipboard hold `items` and take any format, from the next session on.
    pub fn hold_formats(&self, items: Vec<ClipboardItem>) {
        self.lock().formats = Some(items);
    }

    fn formats(&self) -> Result<Vec<ClipboardItem>, GuiError> {
        let held = self.lock().formats.clone();
        held.ok_or_else(|| GuiError::unsupported("this clipboard holds only text"))
    }

    /// How many calls reached the desktop (state, capture, input, clipboard).
    pub fn calls(&self) -> u32 {
        self.lock().calls
    }

    /// How many times the pointer's place was asked for.
    pub fn cursor_calls(&self) -> u32 {
        self.lock().cursor_calls
    }

    /// The width, height and pixels of a display.
    pub fn pixels(&self, display: usize) -> (u32, u32, Vec<u8>) {
        let inner = self.lock();
        let screen = &inner.screens[display];
        (screen.width, screen.height, screen.rgb.clone())
    }
}

fn paint(screen: &mut Screen, rect: Rect, color: [u8; 3]) {
    for y in rect.y..(rect.y + rect.height).min(screen.height) {
        for x in rect.x..(rect.x + rect.width).min(screen.width) {
            let at = ((y * screen.width + x) * 3) as usize;
            screen.rgb[at..at + 3].copy_from_slice(&color);
        }
    }
}

impl Desktop for Painted {
    fn state(&self) -> Result<DesktopState, GuiError> {
        let mut inner = self.lock();
        inner.calls += 1;
        let displays = inner
            .screens
            .iter()
            .enumerate()
            .map(|(index, screen)| Display {
                id: screen.id.clone(),
                name: Some(format!("painted {index}")),
                primary: index == 0,
                x: if index == 0 { 0 } else { 320 },
                y: 0,
                width: screen.width,
                height: screen.height,
                scale: 1.0,
                rotation: Some(0),
            })
            .collect();
        Ok(DesktopState::new(inner.active, inner.locked, displays).with_user("painter"))
    }

    fn capture(&self, display: &DisplayId, region: Option<Rect>) -> Result<Frame, GuiError> {
        let mut inner = self.lock();
        inner.calls += 1;
        let screen = inner
            .screens
            .iter()
            .find(|screen| &screen.id == display)
            .ok_or_else(|| GuiError::not_found("no such display"))?;
        let rect = region.unwrap_or(Rect::new(0, 0, screen.width, screen.height));
        let mut rgb = Vec::with_capacity((rect.width * rect.height * 3) as usize);
        for y in rect.y..rect.y + rect.height {
            let from = ((y * screen.width + rect.x) * 3) as usize;
            rgb.extend_from_slice(&screen.rgb[from..from + (rect.width * 3) as usize]);
        }
        Frame::new(rect.width, rect.height, rgb)
    }

    fn input(&self, events: &[InputEvent]) -> Result<u32, GuiError> {
        let mut inner = self.lock();
        inner.calls += 1;
        for event in events {
            let index_of = |inner: &Inner, display: &Option<DisplayId>| {
                display.as_ref().map_or(0, |id| {
                    inner.screens.iter().position(|s| &s.id == id).unwrap_or(0)
                })
            };
            match event {
                InputEvent::Move { display, x, y } => {
                    let index = index_of(&inner, display);
                    inner.pointer = (index, *x, *y);
                    inner.log.push(format!("move:{index}@{x},{y}"));
                }
                InputEvent::Button {
                    button,
                    action,
                    count,
                    display,
                    x,
                    y,
                } => {
                    let index = index_of(&inner, display);
                    if let (Some(x), Some(y)) = (x, y) {
                        inner.pointer = (index, *x, *y);
                    }
                    let (at, px, py) = inner.pointer;
                    if *button == Button::Left && *action != ButtonAction::Release {
                        let rect = Rect::new(px.max(0) as u32, py.max(0) as u32, MARK, MARK);
                        paint(&mut inner.screens[at], rect, CLICK);
                    }
                    let name = format!("{button:?}").to_lowercase();
                    let action = format!("{action:?}").to_lowercase();
                    inner.log.push(format!(
                        "{action}:{name}x{}@{at}:{px},{py}",
                        count.unwrap_or(1)
                    ));
                }
                InputEvent::Scroll { dx, dy, .. } => inner.log.push(format!("scroll:{dx},{dy}")),
                InputEvent::Key { key, action } => {
                    let action = match action {
                        KeyAction::Press => "press",
                        KeyAction::Release => "release",
                        KeyAction::Click => "click",
                        _ => "unknown",
                    };
                    inner.log.push(format!("key:{key}:{action}"));
                }
                InputEvent::Text { text } => inner.log.push(format!("text:{text}")),
                InputEvent::Wait { .. } => {}
                _ => return Err(GuiError::bad_request("not an input this desktop takes")),
            }
        }
        Ok(u32::try_from(events.len()).unwrap_or(u32::MAX))
    }

    fn cursor(&self) -> Option<(DisplayId, i32, i32)> {
        let mut inner = self.lock();
        inner.cursor_calls += 1;
        let (index, x, y) = inner.pointer;
        Some((inner.screens[index].id.clone(), x, y))
    }

    fn clipboard_text(&self) -> Result<String, GuiError> {
        let mut inner = self.lock();
        inner.calls += 1;
        Ok(inner.clipboard.clone())
    }

    fn set_clipboard_text(&self, text: &str) -> Result<(), GuiError> {
        let mut inner = self.lock();
        inner.calls += 1;
        inner.clipboard = text.to_owned();
        Ok(())
    }

    fn clipboard_formats(&self) -> Result<ClipboardFormats, GuiError> {
        let held = self.formats()?;
        let sized = |item: &ClipboardItem| {
            ClipboardFormat::new(&item.format, Some(item.data.0.len() as u64))
        };
        Ok(ClipboardFormats::new(1, held.iter().map(sized).collect()))
    }

    fn clipboard(&self, formats: Vec<String>, limit: u64) -> Result<ClipboardContents, GuiError> {
        let held = self.formats()?;
        Ok(ClipboardContents::within(1, &held, &formats, limit))
    }

    fn set_clipboard(&self, items: Vec<ClipboardItem>) -> Result<Vec<String>, GuiError> {
        self.formats()?;
        let taken = items.iter().map(|item| item.format.clone()).collect();
        self.lock().formats = Some(items);
        Ok(taken)
    }

    fn changes(&self) -> Option<Changes> {
        self.lock().news.as_mut().map(std::mem::take)
    }

    fn pointer_picture(&self) -> Result<Option<Pointer>, GuiError> {
        Ok(self.lock().news.is_some().then(|| Pointer {
            width: 2,
            height: 1,
            hot: (1, 0),
            rgba: vec![255, 0, 0, 255, 0, 0, 0, 0],
        }))
    }

    fn capabilities(&self) -> Capabilities {
        let mut can = Capabilities::new("painted", true, true, true);
        can.news = self.lock().news.is_some();
        can.clipboard_formats = self.lock().formats.is_some();
        can
    }
}
