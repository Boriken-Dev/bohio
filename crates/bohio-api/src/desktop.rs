// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The desktop kind: a screen a peer looks at and types at.

use guatiao::Status;
use guatiao::library::{Object, ProviderError};

use crate::ask::Asker;
use crate::clipboard::{ClipboardContents, ClipboardFormats, ClipboardItem};
use crate::model::{
    DesktopNews, DesktopOpen, FrameHeader, InputModel, PointerModel, RectModel, SourceInfo,
    StateModel,
};
use crate::pixels;
use crate::sound::{SoundSession, SoundWanted};
use crate::video::{VideoSession, VideoWanted};

/// A source of desktop sessions.
#[guatiao::kind(name = "bohio_desktop")]
pub trait DesktopSource: Send + Sync {
    /// What this source is and can do now; asked at every `info`, never cached by the host.
    ///
    /// # Errors
    ///
    /// Only a source that cannot even describe itself.
    fn describe(&self) -> Result<SourceInfo, ProviderError>;

    /// Opens a session on the desktop.
    ///
    /// # Errors
    ///
    /// `GONE` when there is no desktop to reach (the reason is the message).
    fn open(&self) -> Result<Object<dyn DesktopSession>, ProviderError>;

    /// Opens a session as [`DesktopSource::open`] does, the way `request` says, asking `asker` what the source needs to
    /// know for it. What an answer gave serves only those of the same [`Asker::who`]. A source that asks offers `asks`.
    ///
    /// # Errors
    ///
    /// As `open`, and `REFUSED` when an answer was needed and not given, or when none that was given was right.
    #[guatiao(since = 1)]
    fn open_with(
        &self,
        request: DesktopOpen,
        asker: Object<dyn Asker>,
    ) -> Result<Object<dyn DesktopSession>, ProviderError> {
        let _ = (request, asker);
        self.open()
    }
}

/// One session on a desktop. The host calls it one call at a time, after its own checks of the grant, the display,
/// the region and the rates. [`DesktopSession::news`] alone may wait on a thread of its own while other calls go on.
#[guatiao::kind(object, name = "bohio_desktop_session")]
pub trait DesktopSession: Send + Sync {
    /// The session's state: who owns it, whether it is at the screen and locked, and its displays.
    ///
    /// # Errors
    ///
    /// `GONE` when there is no desktop to describe.
    fn state(&self) -> Result<StateModel, ProviderError>;

    /// The size of the frame `capture` of this display and region will write; the host sizes its buffer from it.
    ///
    /// # Errors
    ///
    /// `NOT_FOUND` for a display the desktop does not have, `GONE`.
    fn frame_size(
        &self,
        display: &str,
        region: Option<RectModel>,
    ) -> Result<FrameHeader, ProviderError>;

    /// Writes a picture of `region` of `display` (all of it when absent) into `dst`, RGB, three bytes a pixel, rows
    /// from the top, no padding, and answers its size. `dst` is at least what `frame_size` said.
    ///
    /// # Errors
    ///
    /// `GONE` when the session is not at the screen, `INTERNAL`.
    fn capture(
        &self,
        display: &str,
        region: Option<RectModel>,
        dst: &mut [u8],
    ) -> Result<FrameHeader, ProviderError>;

    /// Applies the events in order and answers how many it took.
    ///
    /// # Errors
    ///
    /// `GONE` when input is blocked, `UNSUPPORTED` for an event the source cannot make.
    fn input(&self, events: Vec<InputModel>) -> Result<u64, ProviderError> {
        let _ = events;
        Err(ProviderError::unsupported("this desktop takes no input"))
    }

    /// The pointer's display and position (an `InputModel` of kind `move`), when the source can tell.
    ///
    /// # Errors
    ///
    /// Never, by default.
    fn cursor(&self) -> Result<Option<InputModel>, ProviderError> {
        Ok(None)
    }

    /// The clipboard's text.
    ///
    /// # Errors
    ///
    /// `UNSUPPORTED` when the source has no clipboard, `GONE` when it holds something that is not text.
    fn clipboard_text(&self) -> Result<String, ProviderError> {
        Err(ProviderError::unsupported("this desktop has no clipboard"))
    }

    /// Replaces the clipboard's text.
    ///
    /// # Errors
    ///
    /// As `clipboard_text`.
    fn set_clipboard_text(&self, text: &str) -> Result<(), ProviderError> {
        let _ = text;
        Err(ProviderError::unsupported("this desktop has no clipboard"))
    }

    /// What happened since the last call, waiting up to `wait_ms` for something; empty when nothing did.
    ///
    /// The first call names every display whole. What was told is not told again: a host that wants it anew asks for a
    /// [`DesktopSession::refresh`]. Whatever happens between two calls is joined, so that a host that is slow to ask makes
    /// nothing grow. When an area is told its pixels are there: a picture taken afterwards has them as they were then, or
    /// newer. Once the session is over every call says so at once.
    ///
    /// A source that tells offers `news`. The pictures of one that does not are taken whole and compared.
    ///
    /// # Errors
    ///
    /// `UNSUPPORTED` when the source does not tell.
    #[guatiao(since = 1)]
    fn news(&self, wait_ms: u64) -> Result<DesktopNews, ProviderError> {
        let _ = wait_ms;
        Err(ProviderError::unsupported(
            "this desktop does not tell what changes",
        ))
    }

    /// Writes a picture of `region` of `display` (all of it when absent) into `dst` in the pixel format `format`
    /// ([`crate::vocab::pixels`]), each row `stride` bytes after the one before, and answers its size. What lies between the
    /// rows is left as it is.
    ///
    /// # Errors
    ///
    /// As `capture`, and `BAD_VALUE` for a format the source does not write, rows that overlap or a `dst` too small.
    #[guatiao(since = 1)]
    fn read_pixels(
        &self,
        display: &str,
        region: Option<RectModel>,
        format: &str,
        stride: u64,
        dst: &mut [u8],
    ) -> Result<FrameHeader, ProviderError> {
        let size = self.frame_size(display, region)?;
        pixels::layout(size, format, stride, dst.len())?;
        let room = usize::try_from(size.len()).map_err(|_| {
            ProviderError::new(
                Status::GUATIAO_ERR_BAD_VALUE,
                "the picture does not fit memory",
            )
        })?;
        let mut rgb = vec![0; room];
        let size = self.capture(display, region, &mut rgb)?;
        rgb.truncate(usize::try_from(size.len()).unwrap_or(room));
        pixels::write_rgb(&rgb, size, format, stride, dst)?;
        Ok(size)
    }

    /// The pointer's picture, written into `dst` when it has room for it; the size is answered either way, so a host with
    /// too little room asks again. `None` when the source does not know it: the pointer is then in the display's picture, or
    /// nowhere.
    ///
    /// # Errors
    ///
    /// `GONE`.
    #[guatiao(since = 1)]
    fn pointer_picture(&self, dst: &mut [u8]) -> Result<Option<PointerModel>, ProviderError> {
        let _ = dst;
        Ok(None)
    }

    /// Asks for `display` to be `width` by `height` pixels. Answers `done`, or `later` when the answer of the far side is
    /// still to come: `news` tells then that the state changed ([`crate::vocab::desktop`]).
    ///
    /// # Errors
    ///
    /// `REFUSED` when the far side does not allow it, `UNSUPPORTED` when it cannot be asked.
    #[guatiao(since = 1)]
    fn resize(&self, display: &str, width: u64, height: u64) -> Result<String, ProviderError> {
        let _ = (display, width, height);
        Err(ProviderError::unsupported(
            "the size of this desktop cannot be changed",
        ))
    }

    /// Fetches everything again: `news` then names every display whole, once its picture came anew.
    ///
    /// # Errors
    ///
    /// `UNSUPPORTED` when the source always shows what is there now.
    #[guatiao(since = 1)]
    fn refresh(&self) -> Result<(), ProviderError> {
        Err(ProviderError::unsupported(
            "this desktop always shows what is there now",
        ))
    }

    /// Which formats the clipboard holds. `news` tells when it holds something else.
    ///
    /// # Errors
    ///
    /// `UNSUPPORTED` when the source has only the clipboard's text, or no clipboard.
    #[guatiao(since = 2)]
    fn clipboard_formats(&self) -> Result<ClipboardFormats, ProviderError> {
        Err(only_text())
    }

    /// What the clipboard holds in `formats`, no more than `limit` bytes together: a format that does not fit is named with
    /// its size and left out, and the others are given. One it does not hold is not mentioned.
    ///
    /// # Errors
    ///
    /// As `clipboard_formats`.
    #[guatiao(since = 2)]
    fn clipboard(
        &self,
        formats: Vec<String>,
        limit: u64,
    ) -> Result<ClipboardContents, ProviderError> {
        let _ = (formats, limit);
        Err(only_text())
    }

    /// Replaces everything the clipboard holds by `items`, the same content in several formats. Answers the formats that
    /// were taken.
    ///
    /// # Errors
    ///
    /// As `clipboard_formats`, and `UNSUPPORTED` when none of the formats can be taken: the clipboard is then as it was.
    #[guatiao(since = 2)]
    fn set_clipboard(&self, items: Vec<ClipboardItem>) -> Result<Vec<String>, ProviderError> {
        let _ = items;
        Err(only_text())
    }

    /// Listens to what the desktop plays. Where the source can, the person at the desktop sees that somebody does.
    ///
    /// # Errors
    ///
    /// `UNSUPPORTED` when the source has no sound, `REFUSED` when it does not allow it, `GONE` when there is no output
    /// device to listen to.
    #[guatiao(since = 2)]
    fn sound(&self, wanted: SoundWanted) -> Result<Object<dyn SoundSession>, ProviderError> {
        let _ = wanted;
        Err(ProviderError::unsupported("this desktop has no sound"))
    }

    /// Watches a display as the video the source already has of it.
    ///
    /// # Errors
    ///
    /// `UNSUPPORTED` when the source has no video, or none in a codec that is wanted, `NOT_FOUND` for a display it does not
    /// have, `REFUSED` when it does not allow it.
    #[guatiao(since = 3)]
    fn video(&self, wanted: VideoWanted) -> Result<Object<dyn VideoSession>, ProviderError> {
        let _ = wanted;
        Err(ProviderError::unsupported("this desktop has no video"))
    }
}

fn only_text() -> ProviderError {
    ProviderError::unsupported("this desktop has no clipboard but its text, if any")
}
