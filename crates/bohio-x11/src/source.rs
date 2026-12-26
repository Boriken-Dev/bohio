//! A desktop across the kind: an application's or the platform's [`Desktop`] offered as a [`DesktopSource`], and the
//! conversions between the kind's models and the desktop's own types.
//!
//! The two directions are the same conversions read the other way, so a desktop that goes in as a source and comes out
//! as a session is the desktop it was.

#![forbid(unsafe_code)]

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use bohio_api::guatiao::Status;
use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::model::{
    ChangedArea, DesktopNews, DisplayModel, Ending, FrameHeader, InputModel, PointerModel,
    RectModel, SourceInfo, StateModel,
};
use bohio_api::{
    ClipboardContents, ClipboardFormats, ClipboardItem, DesktopSession, DesktopSource,
    SoundSession, SoundWanted, VideoSession, VideoWanted, vocab,
};
use bohio_proto::ErrorCode;
use bohio_proto::gui::{Button, ButtonAction, Display, DisplayId, InputEvent, KeyAction, Rect};

use crate::desktop::{Desktop, GuiError};

/// The error a provider's refusal is, for a peer.
pub fn gui_error(error: &ProviderError) -> GuiError {
    GuiError::new(code_of(error.status), error.message().to_string())
}

/// The wire code a provider status is reported as.
pub fn code_of(status: Status) -> ErrorCode {
    match status {
        Status::GUATIAO_ERR_UNSUPPORTED => ErrorCode::Unsupported,
        Status::GUATIAO_ERR_NOT_FOUND => ErrorCode::NotFound,
        Status::GUATIAO_ERR_BAD_VALUE | Status::GUATIAO_ERR_WRONG_KIND => ErrorCode::BadRequest,
        Status::GUATIAO_ERR_BUSY => ErrorCode::Busy,
        Status::GUATIAO_ERR_REFUSED => ErrorCode::Denied,
        Status::GUATIAO_ERR_GONE | Status::GUATIAO_ERR_NULL => ErrorCode::Unavailable,
        _ => ErrorCode::Io,
    }
}

/// The status a wire code is handed to a provider as, the nearest one guatiao has.
fn status_of(code: ErrorCode) -> Status {
    match code {
        ErrorCode::Unsupported => Status::GUATIAO_ERR_UNSUPPORTED,
        ErrorCode::NotFound => Status::GUATIAO_ERR_NOT_FOUND,
        ErrorCode::BadRequest => Status::GUATIAO_ERR_BAD_VALUE,
        ErrorCode::Busy => Status::GUATIAO_ERR_BUSY,
        ErrorCode::Denied => Status::GUATIAO_ERR_REFUSED,
        ErrorCode::Unavailable => Status::GUATIAO_ERR_GONE,
        _ => Status::GUATIAO_ERR_INTERNAL,
    }
}

fn provider_error(error: &GuiError) -> ProviderError {
    ProviderError::new(status_of(error.code), &error.message)
}

/// The kind's model of a region.
pub fn rect_model(rect: Rect) -> RectModel {
    RectModel {
        x: u64::from(rect.x),
        y: u64::from(rect.y),
        width: u64::from(rect.width),
        height: u64::from(rect.height),
    }
}

/// The rectangle a model says, cut off where a number of pixels ends.
#[must_use]
pub fn rect_within(model: RectModel) -> Rect {
    let narrow = |value: u64| u32::try_from(value).unwrap_or(u32::MAX);
    Rect::new(
        narrow(model.x),
        narrow(model.y),
        narrow(model.width),
        narrow(model.height),
    )
}

fn rect_of(model: RectModel) -> Result<Rect, GuiError> {
    let narrow = |value: u64| {
        u32::try_from(value).map_err(|_| GuiError::bad_request("the region is out of range"))
    };
    Ok(Rect {
        x: narrow(model.x)?,
        y: narrow(model.y)?,
        width: narrow(model.width)?,
        height: narrow(model.height)?,
    })
}

fn display_model(display: &Display) -> DisplayModel {
    DisplayModel {
        id: display.id.0.clone(),
        name: display.name.clone(),
        primary: display.primary,
        x: i64::from(display.x),
        y: i64::from(display.y),
        width: u64::from(display.width),
        height: u64::from(display.height),
        scale: display.scale,
        rotation: display.rotation.map(u64::from),
    }
}

/// A display of the kind's model.
pub fn display_of(model: DisplayModel) -> Display {
    Display {
        id: DisplayId(model.id),
        name: model.name,
        primary: model.primary,
        x: i32::try_from(model.x).unwrap_or(0),
        y: i32::try_from(model.y).unwrap_or(0),
        width: u32::try_from(model.width).unwrap_or(0),
        height: u32::try_from(model.height).unwrap_or(0),
        scale: model.scale,
        rotation: model
            .rotation
            .and_then(|degrees| u32::try_from(degrees).ok()),
    }
}

fn button_name(button: Button) -> &'static str {
    match button {
        Button::Left => "left",
        Button::Right => "right",
        Button::Middle => "middle",
        Button::Back => "back",
        Button::Forward => "forward",
        _ => "unknown",
    }
}

fn button_of(name: &str) -> Option<Button> {
    Some(match name {
        "left" => Button::Left,
        "right" => Button::Right,
        "middle" => Button::Middle,
        "back" => Button::Back,
        "forward" => Button::Forward,
        _ => return None,
    })
}

fn button_action_name(action: ButtonAction) -> &'static str {
    match action {
        ButtonAction::Press => "press",
        ButtonAction::Release => "release",
        ButtonAction::Click => "click",
        _ => "unknown",
    }
}

fn key_action_name(action: KeyAction) -> &'static str {
    match action {
        KeyAction::Press => "press",
        KeyAction::Release => "release",
        KeyAction::Click => "click",
        _ => "unknown",
    }
}

/// The kind's model of an input event; `None` for one a desktop never takes (a pause).
pub fn input_model(event: &InputEvent) -> Option<InputModel> {
    let display = |id: &Option<DisplayId>| id.as_ref().map(|id| id.0.clone());
    Some(match event {
        InputEvent::Move { display: id, x, y } => InputModel {
            kind: vocab::input::MOVE.to_owned(),
            display: display(id),
            x: Some(i64::from(*x)),
            y: Some(i64::from(*y)),
            ..InputModel::default()
        },
        InputEvent::Button {
            button,
            action,
            count,
            display: id,
            x,
            y,
        } => InputModel {
            kind: vocab::input::BUTTON.to_owned(),
            display: display(id),
            x: x.map(i64::from),
            y: y.map(i64::from),
            button: Some(button_name(*button).to_owned()),
            action: Some(button_action_name(*action).to_owned()),
            count: count.map(u64::from),
            ..InputModel::default()
        },
        InputEvent::Scroll {
            display: id,
            x,
            y,
            dx,
            dy,
        } => InputModel {
            kind: vocab::input::SCROLL.to_owned(),
            display: display(id),
            x: x.map(i64::from),
            y: y.map(i64::from),
            dx: i64::from(*dx),
            dy: i64::from(*dy),
            ..InputModel::default()
        },
        InputEvent::Key { key, action } => InputModel {
            kind: vocab::input::KEY.to_owned(),
            key: Some(key.clone()),
            action: Some(key_action_name(*action).to_owned()),
            ..InputModel::default()
        },
        InputEvent::Text { text } => InputModel {
            kind: vocab::input::TEXT.to_owned(),
            text: Some(text.clone()),
            ..InputModel::default()
        },
        // A pause is the engine's: it never reaches a desktop.
        _ => return None,
    })
}

fn input_event(model: InputModel) -> Result<InputEvent, GuiError> {
    let narrow = |value: Option<i64>| {
        value
            .map(|value| {
                i32::try_from(value)
                    .map_err(|_| GuiError::bad_request("a coordinate is out of range"))
            })
            .transpose()
    };
    let display = model.display.clone().map(DisplayId);
    Ok(match model.kind.as_str() {
        vocab::input::MOVE => InputEvent::Move {
            display,
            x: narrow(model.x)?.unwrap_or(0),
            y: narrow(model.y)?.unwrap_or(0),
        },
        vocab::input::BUTTON => InputEvent::Button {
            button: model
                .button
                .as_deref()
                .and_then(button_of)
                .ok_or_else(|| GuiError::bad_request("not a button"))?,
            action: match model.action.as_deref() {
                Some("press") => ButtonAction::Press,
                Some("release") => ButtonAction::Release,
                _ => ButtonAction::Click,
            },
            count: model.count.and_then(|count| u32::try_from(count).ok()),
            display,
            x: narrow(model.x)?,
            y: narrow(model.y)?,
        },
        vocab::input::SCROLL => InputEvent::Scroll {
            display,
            x: narrow(model.x)?,
            y: narrow(model.y)?,
            dx: i32::try_from(model.dx).unwrap_or(0),
            dy: i32::try_from(model.dy).unwrap_or(0),
        },
        vocab::input::KEY => InputEvent::Key {
            key: model
                .key
                .ok_or_else(|| GuiError::bad_request("a key event names no key"))?,
            action: match model.action.as_deref() {
                Some("press") => KeyAction::Press,
                Some("release") => KeyAction::Release,
                _ => KeyAction::Click,
            },
        },
        vocab::input::TEXT => InputEvent::Text {
            text: model.text.unwrap_or_default(),
        },
        _ => {
            return Err(GuiError::unsupported(
                "this event is not one a desktop takes",
            ));
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------
// A Desktop offered as a source.

/// A [`Desktop`] an application or the platform gives, offered as a [`DesktopSource`].
pub struct DesktopOf {
    desktop: Arc<dyn Desktop>,
}

impl DesktopOf {
    /// `desktop` as a source.
    pub fn new(desktop: Arc<dyn Desktop>) -> Self {
        Self { desktop }
    }
}

impl DesktopSource for DesktopOf {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        let capabilities = self.desktop.capabilities();
        let state = self.desktop.state();
        let mut offers = vec![vocab::desktop::CAPTURE];
        let mut lacks = Vec::new();
        for (word, has) in [
            (vocab::desktop::INPUT, capabilities.input),
            (vocab::desktop::CLIPBOARD, capabilities.clipboard),
            (vocab::desktop::LOCK_DETECTION, capabilities.lock_detection),
            (
                vocab::desktop::CLIPBOARD_FORMATS,
                capabilities.clipboard_formats,
            ),
            (vocab::desktop::SOUND, capabilities.sound),
            (vocab::desktop::VIDEO, capabilities.video),
            (vocab::desktop::NEWS, capabilities.news),
            (vocab::desktop::POINTER_PICTURE, capabilities.news),
            (vocab::desktop::REFRESH, capabilities.news),
            (vocab::desktop::RESIZE, capabilities.resize),
        ] {
            if has {
                offers.push(word);
            } else {
                lacks.push(word);
            }
        }
        if state.as_ref().is_ok_and(|state| state.displays.len() > 1) {
            offers.push(vocab::desktop::MULTI_DISPLAY);
        } else {
            lacks.push(vocab::desktop::MULTI_DISPLAY);
        }
        let info = SourceInfo::new(&capabilities.backend, &offers, &lacks);
        Ok(match state {
            Ok(_) => info,
            Err(error) => info.unavailable(&error.message),
        })
    }

    fn open(&self) -> Result<Object<dyn DesktopSession>, ProviderError> {
        self.desktop
            .state()
            .map_err(|error| provider_error(&error))?;
        Ok(SessionOf {
            desktop: Arc::clone(&self.desktop),
            shown: AtomicBool::new(false),
        }
        .into_object())
    }
}

struct SessionOf {
    desktop: Arc<dyn Desktop>,
    /// Its news named every display whole.
    shown: AtomicBool,
}

/// How long news are waited for before the desktop is asked again.
const LOOK: Duration = Duration::from_millis(10);

impl SessionOf {
    /// The region asked, as the desktop takes it.
    fn region_of(region: Option<RectModel>) -> Result<Option<Rect>, ProviderError> {
        region
            .map(|model| rect_of(model).map_err(|error| provider_error(&error)))
            .transpose()
    }

    /// The width and height of the frame a capture of `display` and `region` makes. The desktop is asked only for a whole
    /// display, whose size its state says; a region carries its own.
    fn size(&self, display: &str, region: Option<Rect>) -> Result<(u64, u64), ProviderError> {
        if let Some(rect) = region {
            return Ok((u64::from(rect.width), u64::from(rect.height)));
        }
        let id = DisplayId(display.to_owned());
        let state = self
            .desktop
            .state()
            .map_err(|error| provider_error(&error))?;
        let shown = state
            .display(Some(&id))
            .map_err(|error| provider_error(&error))?;
        Ok((u64::from(shown.width), u64::from(shown.height)))
    }

    /// What happened since the last call; every display whole when they were not named yet.
    fn news_now(&self) -> Result<DesktopNews, ProviderError> {
        let Some(changes) = self.desktop.changes() else {
            return Err(ProviderError::unsupported(
                "this desktop does not tell what changes",
            ));
        };
        let mut news = DesktopNews::default();
        news.changed = changes
            .areas
            .into_iter()
            .map(|(display, area)| ChangedArea {
                display: display.0,
                area: rect_model(area),
            })
            .collect();
        news.state = changes.state;
        news.pointer = changes.pointer;
        news.clipboard = changes.clipboard;
        news.bell = changes.bell;
        news.notices = changes.notices;
        news.ended = changes.ended.map(|text| Ending {
            why: vocab::ending::LOST.to_owned(),
            text: Some(text),
        });
        if !self.shown.swap(true, Ordering::Relaxed) {
            let state = self.desktop.state().map_err(|error| {
                self.shown.store(false, Ordering::Relaxed);
                provider_error(&error)
            })?;
            let whole = |display: &Display| ChangedArea {
                display: display.id.0.clone(),
                area: rect_model(Rect::new(0, 0, display.width, display.height)),
            };
            news.changed = state.displays.iter().map(whole).collect();
        }
        Ok(news)
    }
}

impl DesktopSession for SessionOf {
    fn state(&self) -> Result<StateModel, ProviderError> {
        let state = self
            .desktop
            .state()
            .map_err(|error| provider_error(&error))?;
        Ok(StateModel {
            user: state.user,
            active: state.active,
            locked: state.locked,
            displays: state.displays.iter().map(display_model).collect(),
            ..StateModel::default()
        })
    }

    fn frame_size(
        &self,
        display: &str,
        region: Option<RectModel>,
    ) -> Result<FrameHeader, ProviderError> {
        let (width, height) = self.size(display, Self::region_of(region)?)?;
        Ok(FrameHeader { width, height })
    }

    fn capture(
        &self,
        display: &str,
        region: Option<RectModel>,
        dst: &mut [u8],
    ) -> Result<FrameHeader, ProviderError> {
        let id = DisplayId(display.to_owned());
        let region = Self::region_of(region)?;
        let frame = self
            .desktop
            .capture(&id, region)
            .map_err(|error| provider_error(&error))?;
        let header = FrameHeader {
            width: u64::from(frame.width()),
            height: u64::from(frame.height()),
        };
        let target = dst.get_mut(..frame.rgb().len()).ok_or_else(|| {
            ProviderError::new(
                Status::GUATIAO_ERR_INTERNAL,
                "the frame is larger than its size said",
            )
        })?;
        target.copy_from_slice(frame.rgb());
        Ok(header)
    }

    fn input(&self, events: Vec<InputModel>) -> Result<u64, ProviderError> {
        let events: Vec<InputEvent> = events
            .into_iter()
            .map(input_event)
            .collect::<Result<_, _>>()
            .map_err(|error| provider_error(&error))?;
        self.desktop
            .input(&events)
            .map(u64::from)
            .map_err(|error| provider_error(&error))
    }

    fn news(&self, wait_ms: u64) -> Result<DesktopNews, ProviderError> {
        let wait = Duration::from_millis(wait_ms);
        let start = Instant::now();
        loop {
            let news = self.news_now()?;
            let left = wait.saturating_sub(start.elapsed());
            if !news.is_empty() || left.is_zero() {
                return Ok(news);
            }
            std::thread::sleep(LOOK.min(left));
        }
    }

    fn pointer_picture(&self, dst: &mut [u8]) -> Result<Option<PointerModel>, ProviderError> {
        let Some(pointer) = self
            .desktop
            .pointer_picture()
            .map_err(|error| provider_error(&error))?
        else {
            return Ok(None);
        };
        if let Some(room) = dst.get_mut(..pointer.rgba.len()) {
            room.copy_from_slice(&pointer.rgba);
        }
        Ok(Some(PointerModel {
            width: pointer.width.into(),
            height: pointer.height.into(),
            hot_x: pointer.hot.0.into(),
            hot_y: pointer.hot.1.into(),
        }))
    }

    fn resize(&self, display: &str, width: u64, height: u64) -> Result<String, ProviderError> {
        let side = |length: u64| {
            u32::try_from(length).map_err(|_| ProviderError::bad_value("the size is out of range"))
        };
        let id = DisplayId(display.to_owned());
        let done = self
            .desktop
            .resize(&id, side(width)?, side(height)?)
            .map_err(|error| provider_error(&error))?;
        let word = if done {
            vocab::desktop::DONE
        } else {
            vocab::desktop::LATER
        };
        Ok(word.to_owned())
    }

    fn refresh(&self) -> Result<(), ProviderError> {
        if !self.desktop.capabilities().news {
            return Err(ProviderError::unsupported(
                "this desktop always shows what is there now",
            ));
        }
        self.desktop
            .refresh()
            .map_err(|error| provider_error(&error))?;
        self.shown.store(false, Ordering::Relaxed);
        Ok(())
    }

    fn cursor(&self) -> Result<Option<InputModel>, ProviderError> {
        Ok(self.desktop.cursor().map(|(display, x, y)| InputModel {
            kind: vocab::input::MOVE.to_owned(),
            display: Some(display.0),
            x: Some(i64::from(x)),
            y: Some(i64::from(y)),
            ..InputModel::default()
        }))
    }

    fn clipboard_text(&self) -> Result<String, ProviderError> {
        self.desktop
            .clipboard_text()
            .map_err(|error| provider_error(&error))
    }

    fn set_clipboard_text(&self, text: &str) -> Result<(), ProviderError> {
        self.desktop
            .set_clipboard_text(text)
            .map_err(|error| provider_error(&error))
    }

    fn clipboard_formats(&self) -> Result<ClipboardFormats, ProviderError> {
        self.desktop
            .clipboard_formats()
            .map_err(|error| provider_error(&error))
    }

    fn clipboard(
        &self,
        formats: Vec<String>,
        limit: u64,
    ) -> Result<ClipboardContents, ProviderError> {
        self.desktop
            .clipboard(formats, limit)
            .map_err(|error| provider_error(&error))
    }

    fn set_clipboard(&self, items: Vec<ClipboardItem>) -> Result<Vec<String>, ProviderError> {
        self.desktop
            .set_clipboard(items)
            .map_err(|error| provider_error(&error))
    }

    fn sound(&self, wanted: SoundWanted) -> Result<Object<dyn SoundSession>, ProviderError> {
        self.desktop
            .sound(wanted)
            .map_err(|error| provider_error(&error))
    }

    fn video(&self, wanted: VideoWanted) -> Result<Object<dyn VideoSession>, ProviderError> {
        self.desktop
            .video(wanted)
            .map_err(|error| provider_error(&error))
    }
}
