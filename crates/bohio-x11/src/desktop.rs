//! The desktop a host serves: what a backend (or an application) implements, and what it hands the engine back.

use bohio_api::guatiao::library::Object;
use bohio_api::{
    ClipboardContents, ClipboardFormats, ClipboardItem, Notice, SoundSession, SoundWanted,
    VideoSession, VideoWanted,
};
use bohio_proto::gui::{Display, DisplayId, InputEvent, Rect, State};
use bohio_proto::{ErrorBody, ErrorCode};

/// Why a desktop could not do what the engine asked. The message is shown to the peer, so it holds no typed text,
/// clipboard content or path.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
#[non_exhaustive]
pub struct GuiError {
    /// What kind of failure.
    pub code: ErrorCode,
    /// A sentence for a person.
    pub message: String,
}

impl GuiError {
    /// A failure of `code`.
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    /// The desktop exists but cannot be used now: locked, not at the screen, an operating system permission missing.
    pub fn unavailable(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Unavailable, message)
    }

    /// The desktop cannot do this at all.
    pub fn unsupported(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Unsupported, message)
    }

    /// The thing asked for is not there.
    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::NotFound, message)
    }

    /// The operating system refused.
    pub fn io(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Io, message)
    }

    /// The request names something impossible.
    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::BadRequest, message)
    }
}

impl From<GuiError> for ErrorBody {
    fn from(error: GuiError) -> Self {
        Self::new(error.code, error.message)
    }
}

/// What the desktop is doing now.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct DesktopState {
    /// The account that owns the session, when the backend knows; only a peer holding `gui.view` or `gui.input` is told.
    pub user: Option<String>,
    /// Whether the session is the one at the screen.
    pub active: bool,
    /// Whether the screen is locked; `None` when the backend cannot tell.
    pub locked: Option<bool>,
    /// The displays and their layout; the first with `primary` is the default.
    pub displays: Vec<Display>,
}

impl DesktopState {
    /// A state of `displays`, with no account named.
    #[must_use]
    pub fn new(active: bool, locked: Option<bool>, displays: Vec<Display>) -> Self {
        Self {
            user: None,
            active,
            locked,
            displays,
        }
    }

    /// Names the account that owns the session.
    #[must_use]
    pub fn with_user(mut self, user: impl Into<String>) -> Self {
        self.user = Some(user.into());
        self
    }

    /// The state the wire carries (no account).
    pub fn wire(&self) -> State {
        State {
            active: self.active,
            locked: self.locked,
            displays: self.displays.clone(),
        }
    }

    /// The display a request names, or the primary one (the first when none is marked) when it names none.
    ///
    /// # Errors
    ///
    /// `not_found` for a name no display has, or a desktop with no display.
    pub fn display(&self, id: Option<&DisplayId>) -> Result<&Display, GuiError> {
        let found = match id {
            Some(id) => self.displays.iter().find(|display| &display.id == id),
            None => self
                .displays
                .iter()
                .find(|display| display.primary)
                .or_else(|| self.displays.first()),
        };
        found.ok_or_else(|| GuiError::not_found("no such display"))
    }
}

/// A picture of a display or of a region of one: RGB, three bytes a pixel, rows from the top, no padding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    width: u32,
    height: u32,
    rgb: Vec<u8>,
}

impl Frame {
    /// A frame of `width` by `height` pixels.
    ///
    /// # Errors
    ///
    /// `internal` when `rgb` is not exactly `width * height * 3` bytes, or the frame has no pixel.
    pub fn new(width: u32, height: u32, rgb: Vec<u8>) -> Result<Self, GuiError> {
        let expected = u64::from(width) * u64::from(height) * 3;
        if width == 0 || height == 0 || rgb.len() as u64 != expected {
            return Err(GuiError::new(
                ErrorCode::Internal,
                "the desktop returned a picture that does not match its size",
            ));
        }
        Ok(Self { width, height, rgb })
    }

    /// Width in pixels.
    pub const fn width(&self) -> u32 {
        self.width
    }

    /// Height in pixels.
    pub const fn height(&self) -> u32 {
        self.height
    }

    /// The pixels, `width * height * 3` bytes.
    pub fn rgb(&self) -> &[u8] {
        &self.rgb
    }

    /// The pixels, taken.
    pub fn into_rgb(self) -> Vec<u8> {
        self.rgb
    }
}

/// What happened to a desktop since it was last asked.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Changes {
    /// Where the picture changed, by display. It may reach past the display's edge.
    pub areas: Vec<(DisplayId, Rect)>,
    /// The state is another.
    pub state: bool,
    /// The pointer looks another way: [`Desktop::pointer_picture`].
    pub pointer: bool,
    /// The clipboard holds something else.
    pub clipboard: bool,
    /// The bell rang.
    pub bell: bool,
    /// What a person should be told.
    pub notices: Vec<Notice>,
    /// The desktop is over, and why, for a person.
    pub ended: Option<String>,
}

/// The pointer's own picture.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Pointer {
    /// Width in pixels; 0 for a pointer that is hidden.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// The pixel that points, from the left and the top edge.
    pub hot: (u32, u32),
    /// `width * height * 4` bytes: red, green, blue and opacity, rows from the top.
    pub rgba: Vec<u8>,
}

/// What a desktop can do, as `info` reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Capabilities {
    /// The backend's name.
    pub backend: String,
    /// Keyboard and mouse input are possible.
    pub input: bool,
    /// The clipboard's text is reachable.
    pub clipboard: bool,
    /// The backend can tell a locked screen.
    pub lock_detection: bool,
    /// The clipboard can be had in the formats it holds.
    pub clipboard_formats: bool,
    /// What the desktop plays can be heard.
    pub sound: bool,
    /// Its picture can be had as video.
    pub video: bool,
    /// It tells what happens ([`Desktop::changes`]).
    pub news: bool,
    /// A display can be given another size.
    pub resize: bool,
}

impl Capabilities {
    /// What a backend called `backend` can do.
    #[must_use]
    pub fn new(
        backend: impl Into<String>,
        input: bool,
        clipboard: bool,
        lock_detection: bool,
    ) -> Self {
        Self {
            backend: backend.into(),
            input,
            clipboard,
            lock_detection,
            clipboard_formats: false,
            sound: false,
            video: false,
            news: false,
            resize: false,
        }
    }
}

impl Default for Capabilities {
    fn default() -> Self {
        Self {
            backend: "custom".to_owned(),
            input: true,
            clipboard: true,
            lock_detection: false,
            clipboard_formats: false,
            sound: false,
            video: false,
            news: false,
            resize: false,
        }
    }
}

const ONLY_TEXT: &str = "this desktop has no clipboard but its text, if any";

/// A desktop session a node serves: an application's own, or a platform backend.
///
/// The engine calls it one call at a time (platform input is not concurrent), from the thread of the stream that asked,
/// and checks every request before it gets here: the grant, the display, the region and the rates. An implementation
/// reports what it cannot do as a [`GuiError`] and never panics on a request.
pub trait Desktop: Send + Sync {
    /// The session's state: who owns it, whether it is at the screen and locked, and its displays.
    ///
    /// # Errors
    ///
    /// `unavailable` or `unsupported` with the reason when there is no desktop to describe.
    fn state(&self) -> Result<DesktopState, GuiError>;

    /// A picture of `region` of `display` (all of it when `None`); the region lies inside the display.
    ///
    /// # Errors
    ///
    /// `unavailable` (a permission of the operating system is missing, the session is not at the screen) or `io`.
    fn capture(&self, display: &DisplayId, region: Option<Rect>) -> Result<Frame, GuiError>;

    /// Applies `events` in order and returns how many it took. A `wait` never reaches it: the engine pauses between the
    /// runs of the other events itself. Coordinates are pixels of the event's display (the primary one by default).
    ///
    /// # Errors
    ///
    /// `unavailable` when input is blocked (another desktop has it, a higher-integrity window has focus), `unsupported`
    /// for an event the backend cannot make.
    fn input(&self, events: &[InputEvent]) -> Result<u32, GuiError>;

    /// The pointer: its display and its position on it.
    fn cursor(&self) -> Option<(DisplayId, i32, i32)>;

    /// The clipboard's text.
    ///
    /// # Errors
    ///
    /// `unsupported` when the backend has no clipboard, `unavailable` when it holds something that is not text.
    fn clipboard_text(&self) -> Result<String, GuiError>;

    /// Replaces the clipboard's text.
    ///
    /// # Errors
    ///
    /// As [`Desktop::clipboard_text`].
    fn set_clipboard_text(&self, text: &str) -> Result<(), GuiError>;

    /// Which formats the clipboard holds. Only where [`Capabilities::clipboard_formats`] says so, as the two that follow.
    ///
    /// # Errors
    ///
    /// `unsupported`, as by default, from a desktop that has only the clipboard's text.
    fn clipboard_formats(&self) -> Result<ClipboardFormats, GuiError> {
        Err(GuiError::unsupported(ONLY_TEXT))
    }

    /// What the clipboard holds in `formats`, no more than `limit` bytes together.
    ///
    /// # Errors
    ///
    /// As [`Desktop::clipboard_formats`].
    fn clipboard(&self, formats: Vec<String>, limit: u64) -> Result<ClipboardContents, GuiError> {
        let _ = (formats, limit);
        Err(GuiError::unsupported(ONLY_TEXT))
    }

    /// Replaces everything the clipboard holds by `items`, and answers the formats it took.
    ///
    /// # Errors
    ///
    /// As [`Desktop::clipboard_formats`].
    fn set_clipboard(&self, items: Vec<ClipboardItem>) -> Result<Vec<String>, GuiError> {
        let _ = items;
        Err(GuiError::unsupported(ONLY_TEXT))
    }

    /// Listens to what the desktop plays, where [`Capabilities::sound`] says that it can be heard.
    ///
    /// # Errors
    ///
    /// `unsupported`, as by default, from a desktop without sound.
    fn sound(&self, wanted: SoundWanted) -> Result<Object<dyn SoundSession>, GuiError> {
        let _ = wanted;
        Err(GuiError::unsupported("this desktop has no sound"))
    }

    /// Watches a display as the video the desktop already has of it, where [`Capabilities::video`] says that it has one.
    ///
    /// # Errors
    ///
    /// `unsupported`, as by default, from a desktop without video, or with none in a codec that is wanted.
    fn video(&self, wanted: VideoWanted) -> Result<Object<dyn VideoSession>, GuiError> {
        let _ = wanted;
        Err(GuiError::unsupported("this desktop has no video"))
    }

    /// What happened since the last call, without waiting for anything; the first call names every display whole. The engine
    /// then takes only the pictures of what changed. `None`, as by default, from a desktop that does not tell, or that serves
    /// several sessions at once: the engine takes its whole picture each time and compares.
    fn changes(&self) -> Option<Changes> {
        None
    }

    /// How the pointer looks, from a desktop that does not draw it into its pictures. `None`, as by default, from any other.
    ///
    /// # Errors
    ///
    /// `unavailable` when it cannot be told now.
    fn pointer_picture(&self) -> Result<Option<Pointer>, GuiError> {
        Ok(None)
    }

    /// Asks for `display` to be `width` by `height` pixels, where [`Capabilities::resize`] says that it can be, and answers
    /// whether it is so already. When it is not, [`Desktop::changes`] or the state tells once it is.
    ///
    /// # Errors
    ///
    /// `unsupported`, as by default, from a desktop whose size cannot be asked for; `denied` when it was refused.
    fn resize(&self, display: &DisplayId, width: u32, height: u32) -> Result<bool, GuiError> {
        let _ = (display, width, height);
        Err(GuiError::unsupported(
            "the size of this desktop cannot be changed",
        ))
    }

    /// Fetches everything again. A desktop whose pictures always show what is there now, as by default, has nothing to do.
    ///
    /// # Errors
    ///
    /// `unavailable` when it cannot be asked for.
    fn refresh(&self) -> Result<(), GuiError> {
        Ok(())
    }

    /// What the backend can do; a custom desktop that does everything needs not say.
    fn capabilities(&self) -> Capabilities {
        Capabilities::default()
    }
}
