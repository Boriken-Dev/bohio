//! A desktop across the kind: an open session of a desktop source, as the [`Desktop`] the GUI engine drives.

#![forbid(unsafe_code)]

use std::sync::atomic::{AtomicBool, Ordering};

use bohio_api::guatiao::Status;
use bohio_api::guatiao::library::Object;
use bohio_api::model::InputModel;
use bohio_api::{
    ClipboardContents, ClipboardFormats, ClipboardItem, DesktopSession, DesktopSource,
    SoundSession, SoundWanted, VideoSession, VideoWanted, vocab,
};
use bohio_proto::ErrorCode;
use bohio_proto::gui::{DisplayId, InputEvent, POINTER_SIDE, Rect};
use bohio_x11::Changes;
use bohio_x11::source::{display_of, gui_error, input_model, rect_model, rect_within};

use super::Source;
use crate::gui::{Capabilities, Desktop, DesktopState, Frame, GuiError, Pointer};

// A session of any source, driven as the Desktop the GUI engine knows.

/// An open session of a desktop source, as the [`Desktop`] the engine drives. Every call first asks whether the source
/// is still the one the node was configured with: a reconfigured source ends what ran on the old one.
pub struct KindDesktop {
    source: Source<dyn DesktopSource>,
    session: Object<dyn DesktopSession>,
    /// The most pixels a frame may hold; `None` until [`KindDesktop::bounded`] says, which refuses a whole-display capture.
    max_pixels: Option<u64>,
    /// Whether the session tells what changes, until it says that it does not.
    tells: AtomicBool,
}

impl KindDesktop {
    /// Opens a session on `source`.
    ///
    /// # Errors
    ///
    /// The source's refusal (`unavailable` when it cannot be reached, with its reason).
    pub fn open(source: Source<dyn DesktopSource>) -> Result<Self, GuiError> {
        let session = source.get().open().map_err(|error| gui_error(&error))?;
        Ok(Self {
            source,
            session,
            max_pixels: None,
            tells: AtomicBool::new(true),
        })
    }

    /// Bounds every frame to `max_pixels` (the host's `[gui] max_snapshot_pixels`): the provider's own word for the size of
    /// a frame sizes the buffer only when it is no larger than the region asked, and never above this.
    #[must_use]
    pub const fn bounded(mut self, max_pixels: u64) -> Self {
        self.max_pixels = Some(max_pixels);
        self
    }

    fn live(&self) -> Result<(), GuiError> {
        if self.source.is_current() {
            Ok(())
        } else {
            Err(GuiError::unavailable("the source was reconfigured"))
        }
    }
}

impl Desktop for KindDesktop {
    fn state(&self) -> Result<DesktopState, GuiError> {
        self.live()?;
        let model = self.session.state().map_err(|error| gui_error(&error))?;
        let mut state = DesktopState::new(
            model.active,
            model.locked,
            model.displays.into_iter().map(display_of).collect(),
        );
        state.user = model.user;
        Ok(state)
    }

    fn capture(&self, display: &DisplayId, region: Option<Rect>) -> Result<Frame, GuiError> {
        self.live()?;
        let region = region.map(rect_model);
        let header = self
            .session
            .frame_size(&display.0, region)
            .map_err(|error| gui_error(&error))?;
        let allowed = match (region, self.max_pixels) {
            (Some(asked), Some(most)) => asked.width.saturating_mul(asked.height).min(most),
            (Some(asked), None) => asked.width.saturating_mul(asked.height),
            (None, Some(most)) => most,
            (None, None) => {
                return Err(GuiError::new(
                    ErrorCode::Internal,
                    "no bound on the frame of a whole display",
                ));
            }
        };
        if header.width.saturating_mul(header.height) > allowed {
            return Err(GuiError::new(
                ErrorCode::Internal,
                "the provider sized a frame larger than the region asked",
            ));
        }
        let len = usize::try_from(header.len())
            .map_err(|_| GuiError::new(ErrorCode::Internal, "the frame does not fit memory"))?;
        let mut rgb = vec![0_u8; len];
        let written = self
            .session
            .capture(&display.0, region, &mut rgb)
            .map_err(|error| gui_error(&error))?;
        let (width, height) = (
            u32::try_from(written.width).unwrap_or(0),
            u32::try_from(written.height).unwrap_or(0),
        );
        rgb.truncate(usize::try_from(written.len()).unwrap_or(0));
        Frame::new(width, height, rgb)
    }

    fn input(&self, events: &[InputEvent]) -> Result<u32, GuiError> {
        self.live()?;
        let models: Vec<InputModel> = events.iter().filter_map(input_model).collect();
        self.session
            .input(models)
            .map(|taken| u32::try_from(taken).unwrap_or(u32::MAX))
            .map_err(|error| gui_error(&error))
    }

    fn cursor(&self) -> Option<(DisplayId, i32, i32)> {
        self.live().ok()?;
        let at = self.session.cursor().ok()??;
        Some((
            DisplayId(at.display?),
            i32::try_from(at.x?).ok()?,
            i32::try_from(at.y?).ok()?,
        ))
    }

    fn clipboard_text(&self) -> Result<String, GuiError> {
        self.live()?;
        self.session
            .clipboard_text()
            .map_err(|error| gui_error(&error))
    }

    fn set_clipboard_text(&self, text: &str) -> Result<(), GuiError> {
        self.live()?;
        self.session
            .set_clipboard_text(text)
            .map_err(|error| gui_error(&error))
    }

    fn clipboard_formats(&self) -> Result<ClipboardFormats, GuiError> {
        self.live()?;
        self.session
            .clipboard_formats()
            .map_err(|error| gui_error(&error))
    }

    fn clipboard(&self, formats: Vec<String>, limit: u64) -> Result<ClipboardContents, GuiError> {
        self.live()?;
        self.session
            .clipboard(formats, limit)
            .map_err(|error| gui_error(&error))
    }

    fn set_clipboard(&self, items: Vec<ClipboardItem>) -> Result<Vec<String>, GuiError> {
        self.live()?;
        self.session
            .set_clipboard(items)
            .map_err(|error| gui_error(&error))
    }

    fn sound(&self, wanted: SoundWanted) -> Result<Object<dyn SoundSession>, GuiError> {
        self.live()?;
        self.session
            .sound(wanted)
            .map_err(|error| gui_error(&error))
    }

    fn video(&self, wanted: VideoWanted) -> Result<Object<dyn VideoSession>, GuiError> {
        self.live()?;
        self.session
            .video(wanted)
            .map_err(|error| gui_error(&error))
    }

    fn changes(&self) -> Option<Changes> {
        if !self.tells.load(Ordering::Relaxed) {
            return None;
        }
        self.live().ok()?;
        let news = match self.session.news(0) {
            Ok(news) => news,
            Err(error) => {
                if error.status == Status::GUATIAO_ERR_UNSUPPORTED {
                    self.tells.store(false, Ordering::Relaxed);
                }
                return None;
            }
        };
        let mut changes = Changes::default();
        changes.areas = news
            .changed
            .into_iter()
            .map(|changed| (DisplayId(changed.display), rect_within(changed.area)))
            .collect();
        changes.state = news.state;
        changes.pointer = news.pointer;
        changes.clipboard = news.clipboard;
        changes.bell = news.bell;
        changes.notices = news.notices;
        changes.ended = news.ended.map(|ending| {
            ending
                .text
                .unwrap_or_else(|| "the desktop's session is over".to_owned())
        });
        Some(changes)
    }

    fn pointer_picture(&self) -> Result<Option<Pointer>, GuiError> {
        self.live()?;
        let side = u64::from(POINTER_SIDE);
        // Room for the usual ones; a larger one says how much it needs.
        let mut rgba = vec![0; 64 * 64 * 4];
        for _ in 0..3 {
            let answered = self.session.pointer_picture(&mut rgba);
            let Some(model) = answered.map_err(|error| gui_error(&error))? else {
                return Ok(None);
            };
            if model.width > side || model.height > side {
                return Ok(None);
            }
            let length = usize::try_from(model.width * model.height * 4).unwrap_or(usize::MAX);
            if length > rgba.len() {
                rgba.resize(length, 0);
                continue;
            }
            rgba.truncate(length);
            let number = |number: u64| u32::try_from(number).unwrap_or(0);
            return Ok(Some(Pointer {
                width: number(model.width),
                height: number(model.height),
                hot: (number(model.hot_x), number(model.hot_y)),
                rgba,
            }));
        }
        Err(GuiError::unavailable("the pointer keeps changing its size"))
    }

    fn resize(&self, display: &DisplayId, width: u32, height: u32) -> Result<bool, GuiError> {
        self.live()?;
        self.session
            .resize(&display.0, width.into(), height.into())
            .map(|answer| answer == vocab::desktop::DONE)
            .map_err(|error| gui_error(&error))
    }

    fn refresh(&self) -> Result<(), GuiError> {
        self.live()?;
        match self.session.refresh() {
            Err(error) if error.status != Status::GUATIAO_ERR_UNSUPPORTED => Err(gui_error(&error)),
            _ => Ok(()),
        }
    }

    fn capabilities(&self) -> Capabilities {
        match self.source.get().describe() {
            Ok(info) => {
                let mut can = Capabilities::new(
                    info.provider.clone(),
                    !info.lacks(vocab::desktop::INPUT),
                    !info.lacks(vocab::desktop::CLIPBOARD),
                    !info.lacks(vocab::desktop::LOCK_DETECTION),
                );
                let has = |word: &str| info.offers.iter().any(|each| each == word);
                can.clipboard_formats = has(vocab::desktop::CLIPBOARD_FORMATS);
                can.sound = has(vocab::desktop::SOUND);
                can.video = has(vocab::desktop::VIDEO);
                can.news = has(vocab::desktop::NEWS);
                can.resize = has(vocab::desktop::RESIZE);
                if (can.clipboard_formats || can.sound || can.video || can.news || can.resize)
                    && let Ok(state) = self.session.state()
                {
                    let lacks = |word: &str| state.lacks.iter().any(|each| each == word);
                    can.clipboard_formats &= !lacks(vocab::desktop::CLIPBOARD_FORMATS);
                    can.sound &= !lacks(vocab::desktop::SOUND);
                    can.video &= !lacks(vocab::desktop::VIDEO);
                    can.news &= !lacks(vocab::desktop::NEWS);
                    can.resize &= !lacks(vocab::desktop::RESIZE);
                }
                can
            }
            Err(_) => Capabilities::default(),
        }
    }
}
