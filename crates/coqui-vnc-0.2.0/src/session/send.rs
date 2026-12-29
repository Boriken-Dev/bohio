//! What a client asks for and does.

use super::Session;
use crate::Error;
use crate::clipboard::{ClipboardItem, Formats};
use crate::event::{Feature, Screen};
use crate::input::{Buttons, Key, Power};
use crate::number::{from_client, qemu};
use crate::picture::Rect;
use crate::sound::{self, SoundFormat};

impl Session {
    /// Asks for the next update: of what has changed, or, when not `incremental`, of the whole picture. It is there with
    /// the next [`crate::Event::Updated`].
    pub fn request_update(&mut self, incremental: bool) {
        self.requested = true;
        self.output
            .extend([from_client::UPDATE_REQUEST, u8::from(incremental)]);
        self.whole_picture();
    }

    pub(super) fn set_continuous(&mut self, on: bool) {
        self.continuous = on;
        self.output
            .extend([from_client::CONTINUOUS_UPDATES, u8::from(on)]);
        self.whole_picture();
    }

    fn whole_picture(&mut self) {
        self.numbers([0, 0, self.picture.width(), self.picture.height()]);
    }

    fn numbers<const N: usize>(&mut self, numbers: [u16; N]) {
        for number in numbers {
            self.output.extend(number.to_be_bytes());
        }
    }

    fn needs(&self, feature: Feature) -> Result<(), Error> {
        if self.supports(feature) {
            Ok(())
        } else {
            Err(Error::Unsupported(feature))
        }
    }

    /// Presses a key, or releases it. A server with [`Feature::Keycodes`] gets its scancode too, where there is one.
    pub fn key(&mut self, key: Key, down: bool) {
        match key.scancode {
            Some(scancode) if self.supports(Feature::Keycodes) => {
                self.output
                    .extend([from_client::QEMU, qemu::KEY, 0, u8::from(down)]);
                self.output.extend(key.keysym.to_be_bytes());
                self.output.extend(scancode.to_be_bytes());
            }
            _ => {
                self.output.extend([from_client::KEY, u8::from(down), 0, 0]);
                self.output.extend(key.keysym.to_be_bytes());
            }
        }
    }

    /// Puts the pointer to a place in the picture, with these buttons held down.
    pub fn pointer(&mut self, x: u16, y: u16, buttons: Buttons) {
        // The highest bit says that a second byte of buttons follows.
        const MORE: u8 = 0x80;
        let [more, first] = (buttons.0 << 1 & 0xff00 | buttons.0 & 0x7f).to_be_bytes();
        if more != 0 && self.supports(Feature::ExtraButtons) {
            self.output.extend([from_client::POINTER, first | MORE]);
            self.numbers([x, y]);
            self.output.push(more);
        } else {
            self.output.extend([from_client::POINTER, first]);
            self.numbers([x, y]);
        }
    }

    /// Moves the pointer, for a server that asked for that with [`crate::Event::RelativePointer`].
    pub fn move_pointer(&mut self, right: i16, down: i16, buttons: Buttons) {
        let shifted = |by: i16| (i32::from(by) + 0x7fff) as u16;
        self.pointer(shifted(right), shifted(down), buttons);
    }

    /// Tells the server what the local clipboard holds now.
    ///
    /// A server with [`Feature::ExtendedClipboard`] hears only which formats there are and asks for what it needs. Any
    /// other is sent the text, with `?` for each letter outside Latin-1.
    pub fn offer_clipboard(&mut self, items: Vec<ClipboardItem>) {
        self.clipboard.offer(items, &mut self.output);
    }

    /// Asks for what the remote clipboard holds in these formats, beyond those that [`crate::Options::clipboard`] has sent
    /// by themselves.
    ///
    /// # Errors
    ///
    /// [`Error::Unsupported`] without [`Feature::ExtendedClipboard`].
    pub fn request_clipboard(&mut self, formats: Formats) -> Result<(), Error> {
        self.needs(Feature::ExtendedClipboard)?;
        self.clipboard.request(formats, &mut self.output);
        Ok(())
    }

    /// Has the sound sent in this format.
    ///
    /// # Errors
    ///
    /// [`Error::Unsupported`] without [`Feature::Sound`], which is known only where [`crate::Options::sound`] asked.
    pub fn start_sound(&mut self, format: SoundFormat) -> Result<(), Error> {
        self.needs(Feature::Sound)?;
        sound::start(format, &mut self.output);
        Ok(())
    }

    /// Has no more sound sent. Some may still arrive.
    ///
    /// # Errors
    ///
    /// [`Error::Unsupported`] without [`Feature::Sound`].
    pub fn stop_sound(&mut self) -> Result<(), Error> {
        self.needs(Feature::Sound)?;
        sound::stop(&mut self.output);
        Ok(())
    }

    /// Asks for a picture of this size on a single screen. [`crate::Event::ResizeAnswered`] has the answer.
    ///
    /// # Errors
    ///
    /// [`Error::Unsupported`] without [`Feature::Resize`].
    pub fn resize(&mut self, width: u16, height: u16) -> Result<(), Error> {
        let (id, flags) = self
            .screens()
            .first()
            .map_or((0, 0), |screen| (screen.id, screen.flags));
        let screen = Screen {
            id,
            place: Rect::new(0, 0, width, height),
            flags,
        };
        self.set_screens(width, height, &[screen])
    }

    /// Asks for a picture of this size, made of these screens. A screen that stays keeps its number.
    ///
    /// # Errors
    ///
    /// [`Error::Unsupported`] without [`Feature::Resize`], and [`Error::TooLarge`] for more than 255 screens.
    pub fn set_screens(
        &mut self,
        width: u16,
        height: u16,
        screens: &[Screen],
    ) -> Result<(), Error> {
        self.needs(Feature::Resize)?;
        let count = u8::try_from(screens.len()).map_err(|_| Error::TooLarge {
            what: "the number of screens",
            size: screens.len() as u64,
        })?;
        self.output.extend([from_client::SET_DESKTOP_SIZE, 0]);
        self.numbers([width, height]);
        self.output.extend([count, 0]);
        for Screen { id, place, flags } in screens {
            self.output.extend(id.to_be_bytes());
            self.numbers([place.x, place.y, place.width, place.height]);
            self.output.extend(flags.to_be_bytes());
        }
        Ok(())
    }

    /// Asks the machine to shut down, reboot or reset. Only a refusal is answered, with [`crate::Event::PowerRefused`].
    ///
    /// # Errors
    ///
    /// [`Error::Unsupported`] without [`Feature::Power`].
    pub fn power(&mut self, power: Power) -> Result<(), Error> {
        self.needs(Feature::Power)?;
        self.output
            .extend([from_client::POWER, 0, 1, power.number()]);
        Ok(())
    }

    /// Sends a message that is not built in, such as one of an extension's. It must be whole.
    pub fn send(&mut self, message: &[u8]) {
        self.output.extend_from_slice(message);
    }
}
