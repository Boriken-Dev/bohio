//! What a client asks a server for.

use crate::clipboard::Formats;
use crate::decode::Encoding;
use crate::extension::Extension;
use crate::number::pseudo;
use crate::pixel::PixelFormat;
use crate::sound::SoundFormat;

/// What a client wants of a session.
///
/// By default that is everything that needs nothing further from the program: every encoding, pixels in the picture's own
/// format, changes of size, the pointer's shape, text on the clipboard. Sound, video and relative pointers are asked for
/// only when the program says that it can use them.
#[derive(Debug)]
pub struct Options {
    pub(crate) pixel_format: Option<PixelFormat>,
    pub(crate) encodings: Vec<Encoding>,
    pub(crate) quality: Option<u8>,
    pub(crate) compression: Option<u8>,
    pub(crate) resize: bool,
    pub(crate) cursor: bool,
    pub(crate) relative_pointer: bool,
    pub(crate) keyboard: bool,
    pub(crate) clipboard: Formats,
    pub(crate) clipboard_limit: usize,
    pub(crate) sound: Option<SoundFormat>,
    pub(crate) video: bool,
    pub(crate) power: bool,
    pub(crate) name: bool,
    pub(crate) flow: bool,
    pub(crate) continuous: bool,
    pub(crate) automatic: bool,
    pub(crate) max_pixels: usize,
    pub(crate) extensions: Vec<Box<dyn Extension>>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            pixel_format: Some(PixelFormat::BGRX),
            encodings: Encoding::ALL.to_vec(),
            quality: None,
            compression: None,
            resize: true,
            cursor: true,
            relative_pointer: false,
            keyboard: true,
            clipboard: Formats::TEXT,
            clipboard_limit: 16 * 1024 * 1024,
            sound: None,
            video: false,
            power: true,
            name: true,
            flow: true,
            continuous: false,
            automatic: true,
            max_pixels: 1 << 26,
            extensions: Vec::new(),
        }
    }
}

impl Options {
    /// The defaults.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Only these encodings, the server's own pixel format, and none of the later additions to the protocol: for a server
    /// that stumbles over what it does not know.
    #[must_use]
    pub fn basic(encodings: impl IntoIterator<Item = Encoding>) -> Self {
        Self {
            pixel_format: None,
            encodings: encodings.into_iter().collect(),
            resize: false,
            cursor: false,
            keyboard: false,
            clipboard: Formats::NONE,
            power: false,
            name: false,
            flow: false,
            ..Self::default()
        }
    }

    /// The pixels to ask for. `None` takes them as the server has them.
    #[must_use]
    pub fn pixel_format(mut self, format: impl Into<Option<PixelFormat>>) -> Self {
        self.pixel_format = format.into();
        self
    }

    /// The encodings to ask for, the preferred one first.
    #[must_use]
    pub fn encodings(mut self, encodings: impl IntoIterator<Item = Encoding>) -> Self {
        self.encodings = encodings.into_iter().collect();
        self
    }

    /// Lets the server send JPEG of this quality, from 0 to 9. Without it every pixel is exact.
    #[must_use]
    pub fn quality(mut self, quality: impl Into<Option<u8>>) -> Self {
        self.quality = quality.into().map(|quality| quality.min(9));
        self
    }

    /// How hard the server should compress, from 0 to 9.
    #[must_use]
    pub fn compression(mut self, compression: impl Into<Option<u8>>) -> Self {
        self.compression = compression.into().map(|compression| compression.min(9));
        self
    }

    /// Whether the picture may change its size.
    #[must_use]
    pub fn resize(mut self, resize: bool) -> Self {
        self.resize = resize;
        self
    }

    /// Whether the client draws the pointer. Otherwise the server draws it into the picture.
    #[must_use]
    pub fn cursor(mut self, cursor: bool) -> Self {
        self.cursor = cursor;
        self
    }

    /// Whether the client can send movements instead of places when [`crate::Event::RelativePointer`] asks for them.
    #[must_use]
    pub fn relative_pointer(mut self, relative: bool) -> Self {
        self.relative_pointer = relative;
        self
    }

    /// Whether to use scancodes, extra buttons and the keyboard's lamps where the server has them.
    #[must_use]
    pub fn keyboard(mut self, keyboard: bool) -> Self {
        self.keyboard = keyboard;
        self
    }

    /// The formats taken from the remote clipboard as soon as it has them. With none, it is left alone.
    #[must_use]
    pub fn clipboard(mut self, formats: Formats) -> Self {
        self.clipboard = formats;
        self
    }

    /// The most bytes taken from the remote clipboard at once.
    #[must_use]
    pub fn clipboard_limit(mut self, bytes: usize) -> Self {
        self.clipboard_limit = bytes;
        self
    }

    /// The sound to have sent, from the beginning.
    #[must_use]
    pub fn sound(mut self, format: impl Into<Option<SoundFormat>>) -> Self {
        self.sound = format.into();
        self
    }

    /// Whether the client can decode H.264, which then comes as [`crate::Event::Video`].
    #[must_use]
    pub fn video(mut self, video: bool) -> Self {
        self.video = video;
        self
    }

    /// Whether to find out if the machine can be shut down and reset.
    #[must_use]
    pub fn power(mut self, power: bool) -> Self {
        self.power = power;
        self
    }

    /// Whether the server should send updates on its own, where it can. That helps where answers take long to arrive.
    #[must_use]
    pub fn continuous(mut self, continuous: bool) -> Self {
        self.continuous = continuous;
        self
    }

    /// Whether the next update is asked for as soon as one is complete. Otherwise the program does that after each
    /// [`crate::Event::Updated`], with [`crate::Session::request_update`], at its own pace. The first one, with the whole
    /// picture, is always asked for.
    #[must_use]
    pub fn automatic(mut self, automatic: bool) -> Self {
        self.automatic = automatic;
        self
    }

    /// The largest picture taken, in pixels. By default 67 million, twice what 8K has.
    #[must_use]
    pub fn max_pixels(mut self, pixels: usize) -> Self {
        self.max_pixels = pixels;
        self
    }

    /// Adds a part of the protocol that is not built in.
    #[must_use]
    pub fn extension(mut self, extension: impl Extension + 'static) -> Self {
        self.extensions.push(Box::new(extension));
        self
    }

    /// Everything to be announced, in the order of preference.
    pub(crate) fn numbers(&self) -> Vec<i32> {
        let mut numbers = Vec::new();
        if self.video {
            numbers.push(pseudo::OPEN_H264);
        }
        numbers.extend(self.encodings.iter().map(|encoding| encoding.number()));
        let level = |best: i32, level: u8| best - 9 + i32::from(level);
        numbers.extend(self.quality.map(|value| level(pseudo::QUALITY_BEST, value)));
        numbers.extend(
            self.compression
                .map(|value| level(pseudo::COMPRESSION_BEST, value)),
        );
        let mut add = |wanted: bool, more: &[i32]| {
            if wanted {
                numbers.extend(more);
            }
        };
        add(self.resize, &[pseudo::EXTENDED_DESKTOP_SIZE]);
        add(self.resize, &[pseudo::DESKTOP_SIZE]);
        add(self.cursor, &[pseudo::CURSOR_WITH_ALPHA]);
        add(self.cursor, &[pseudo::CURSOR, pseudo::CURSOR_TWO_COLOURS]);
        add(self.relative_pointer, &[pseudo::POINTER_MOTION]);
        add(self.keyboard, &[pseudo::KEYCODES, pseudo::EXTRA_BUTTONS]);
        add(self.keyboard, &[pseudo::LAMPS, pseudo::VMWARE_LAMPS]);
        add(
            !self.clipboard.is_empty(),
            &[pseudo::EXTENDED_CLIPBOARD, pseudo::CLIPBOARD_AVAILABLE],
        );
        add(self.sound.is_some(), &[pseudo::SOUND]);
        add(self.power, &[pseudo::POWER]);
        add(self.name, &[pseudo::DESKTOP_NAME]);
        add(self.flow, &[pseudo::LAST_RECT, pseudo::FENCE]);
        add(self.continuous, &[pseudo::CONTINUOUS_UPDATES]);
        let tight = self.flow && self.encodings.contains(&Encoding::Tight);
        add(tight, &[pseudo::TIGHT_WITHOUT_ZLIB]);
        for extension in &self.extensions {
            add(true, &extension.encodings());
        }
        numbers
    }
}
