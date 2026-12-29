//! The rectangles of an update, of which only some are pixels.

use super::{Session, name};
use crate::Error;
use crate::clipboard::Clipboard;
use crate::decode::{self, Encoding, Progress, payload};
use crate::event::{Event, Feature, Lamps, Screen, Video};
use crate::number::pseudo;
use crate::picture::{Picture, Rect};
use crate::pixel::Forms;
use crate::sound;
use crate::wire::{Reader, Stop};

/// An update that is being read.
#[derive(Debug)]
pub(super) struct Update {
    left: u16,
    drawn: Vec<Rect>,
    /// Whether there was video, which is not drawn here.
    video: bool,
    part: Option<Part>,
}

impl Update {
    pub(super) fn new(count: u16) -> Self {
        Self {
            left: count,
            drawn: Vec::new(),
            video: false,
            part: None,
        }
    }
}

/// A rectangle whose header has been read, and which is drawn in steps.
#[derive(Debug)]
struct Part {
    rect: Rect,
    progress: Progress,
    /// Where the rectangle is a pointer with alpha, not a part of the picture.
    cursor: Option<Picture>,
}

impl Session {
    /// Reads one step of an update. Answers whether the update is complete.
    pub(super) fn update(
        &mut self,
        update: &mut Update,
        input: &mut Reader<'_>,
    ) -> Result<bool, Stop> {
        if let Some(part) = &mut update.part {
            if self.draw(part, input)? {
                match update.part.take() {
                    Some(Part {
                        rect,
                        cursor: Some(picture),
                        ..
                    }) => {
                        let cursor = decode::with_alpha(rect, picture);
                        self.events.push_back(Event::Cursor(cursor));
                    }
                    Some(Part { rect, .. }) => update.drawn.push(rect),
                    None => {}
                }
                update.left -= 1;
            }
        } else if update.left > 0 {
            let rect = Rect::new(input.u16()?, input.u16()?, input.u16()?, input.u16()?);
            let encoding = input.i32()?;
            update.part = self.begin(update, encoding, rect, input)?;
            *self.tally.entry(encoding).or_default() += 1;
            if encoding == pseudo::LAST_RECT {
                update.left = 0;
            } else if update.part.is_none() {
                update.left -= 1;
            }
        }
        Ok(update.left == 0)
    }

    fn draw(&mut self, part: &mut Part, input: &mut Reader<'_>) -> Result<bool, Stop> {
        let (rect, progress) = (part.rect, &mut part.progress);
        if let Some(picture) = &mut part.cursor {
            let forms = Forms::with_alpha(&self.map);
            let rect = Rect::new(0, 0, rect.width, rect.height);
            self.decoders.step(progress, input, rect, &forms, picture)
        } else {
            let forms = Forms::new(&self.pixel_format, &self.map);
            let picture = &mut self.picture;
            self.decoders.step(progress, input, rect, &forms, picture)
        }
    }

    /// Begins a rectangle. Answers what is left to draw; what is not pixels is read at once.
    fn begin(
        &mut self,
        update: &mut Update,
        encoding: i32,
        rect: Rect,
        input: &mut Reader<'_>,
    ) -> Result<Option<Part>, Stop> {
        if let Some(encoding) = Encoding::from_number(encoding) {
            return Ok(Some(Part {
                rect,
                progress: encoding.into(),
                cursor: None,
            }));
        }
        match encoding {
            pseudo::LAST_RECT => {}
            pseudo::CURSOR | pseudo::CURSOR_TWO_COLOURS => {
                decode::check(rect)?;
                let cursor = if encoding == pseudo::CURSOR {
                    let forms = Forms::new(&self.pixel_format, &self.map);
                    decode::coloured(input, &forms.plain, rect)?
                } else {
                    decode::two_colours(input, rect)?
                };
                self.events.push_back(Event::Cursor(cursor));
            }
            pseudo::CURSOR_WITH_ALPHA => {
                decode::check(rect)?;
                let encoding = input.i32()?;
                let progress = Encoding::from_number(encoding)
                    .filter(|encoding| *encoding != Encoding::CopyRect)
                    .ok_or(Error::UnknownEncoding(encoding))?
                    .into();
                return Ok(Some(Part {
                    rect,
                    progress,
                    cursor: Some(Picture::new(rect.width, rect.height)),
                }));
            }
            pseudo::DESKTOP_SIZE => self.resized(rect.width, rect.height, Vec::new())?,
            pseudo::EXTENDED_DESKTOP_SIZE => self.screens_changed(rect, input)?,
            pseudo::DESKTOP_NAME => {
                self.name = name(input)?;
                self.events.push_back(Event::Name(self.name.clone()));
            }
            pseudo::POINTER_MOTION => {
                let relative = rect.x == 0;
                if relative != self.relative_pointer {
                    self.relative_pointer = relative;
                    self.events.push_back(Event::RelativePointer(relative));
                }
            }
            pseudo::KEYCODES => _ = self.found(Feature::Keycodes),
            pseudo::EXTRA_BUTTONS => _ = self.found(Feature::ExtraButtons),
            pseudo::SOUND => {
                if self.found(Feature::Sound)
                    && let Some(format) = self.sound
                {
                    sound::start(format, &mut self.output);
                }
            }
            pseudo::LAMPS => {
                let lamps = Lamps::from(input.u8()?);
                self.events.push_back(Event::Lamps(lamps));
            }
            pseudo::VMWARE_LAMPS => {
                let [_, _, _, bits] = input.array()?;
                self.events.push_back(Event::Lamps(bits.into()));
            }
            pseudo::CLIPBOARD_AVAILABLE => {
                let available = input.u8()?;
                if available <= 1 {
                    let told = Clipboard::Available(available == 1);
                    self.events.push_back(Event::Clipboard(told));
                }
            }
            pseudo::OPEN_H264 => {
                let size = input.u32()? as usize;
                let flags = input.u32()?;
                let data = payload(input, size)?.to_vec();
                update.video = true;
                self.events.push_back(Event::Video(Video {
                    rect,
                    reset: flags & 1 != 0,
                    reset_all: flags & 2 != 0,
                    data,
                }));
            }
            _ => {
                let known = self
                    .extensions
                    .iter()
                    .position(|extension| extension.encodings().contains(&encoding));
                let index = known.ok_or(Error::UnknownEncoding(encoding))?;
                let drawn = self.extend(index, |extension, exchange| {
                    extension.rectangle(encoding, rect, input, exchange)
                })?;
                update.drawn.extend(drawn);
            }
        }
        Ok(None)
    }

    fn screens_changed(&mut self, rect: Rect, input: &mut Reader<'_>) -> Result<(), Stop> {
        const BY_THIS_CLIENT: u16 = 1;
        let count = input.u8()?;
        input.bytes(3)?;
        let mut screens = Vec::with_capacity(count.into());
        for _ in 0..count {
            screens.push(Screen {
                id: input.u32()?,
                place: Rect::new(input.u16()?, input.u16()?, input.u16()?, input.u16()?),
                flags: input.u32()?,
            });
        }
        self.found(Feature::Resize);
        let refused = rect.x == BY_THIS_CLIENT && rect.y != 0;
        if !refused {
            self.resized(rect.width, rect.height, screens)?;
        }
        if rect.x == BY_THIS_CLIENT {
            self.events.push_back(Event::ResizeAnswered(rect.y.into()));
        }
        Ok(())
    }

    fn resized(&mut self, width: u16, height: u16, screens: Vec<Screen>) -> Result<(), Error> {
        let old = (self.picture.width(), self.picture.height());
        if old == (width, height) && self.screens == screens {
            return Ok(());
        }
        self.set_size(width, height)?;
        self.screens.clone_from(&screens);
        self.events.push_back(Event::Resized {
            width,
            height,
            screens,
        });
        if self.continuous {
            // The server was given the old size as the part to send.
            self.set_continuous(true);
        }
        Ok(())
    }

    pub(super) fn end_update(&mut self, update: Update) {
        let pictured = update.video || !update.drawn.is_empty();
        if pictured {
            self.events.push_back(Event::Updated(update.drawn));
        }
        // An update without pixels, of a new pointer for example, uses up a request as well. It is made again then, or the
        // program would wait for its picture in vain. Not for the whole picture, even if it was: servers know what they
        // still owe, and some answer each request for the whole with an update of the screens alone.
        let open = core::mem::take(&mut self.requested) && !pictured;
        if !self.continuous && (open || self.automatic) {
            self.request_update(true);
        }
    }
}
