//! The protocol after the login.

mod send;
#[cfg(test)]
mod tests;
mod update;

use alloc::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::clipboard::{self, Clipboard, Formats};
use crate::decode::Decoders;
use crate::event::{Event, Feature, Screen};
use crate::extension::{Exchange, Extension};
use crate::number::{from_client, from_server, qemu};
use crate::options::Options;
use crate::picture::Picture;
use crate::pixel::{ColourMap, PixelFormat};
use crate::sound::{self, SoundFormat};
use crate::wire::{Reader, Stop};
use crate::{Error, Rect};
use update::Update;

/// The longest name of a desktop that is taken.
const LONGEST_NAME: u32 = 64 * 1024;

/// What a server says about its desktop when the login is done.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Desktop {
    /// The width of the picture.
    pub width: u16,
    /// The height of the picture.
    pub height: u16,
    /// How the server keeps its pixels.
    pub pixel_format: PixelFormat,
    /// Its name.
    pub name: String,
}

impl Desktop {
    /// Reads the message that ends the login.
    ///
    /// # Errors
    ///
    /// [`Stop::Short`] while it has not all arrived.
    pub fn read(input: &mut Reader<'_>) -> Result<Self, Stop> {
        Ok(Self {
            width: input.u16()?,
            height: input.u16()?,
            pixel_format: PixelFormat::read(input)?,
            name: name(input)?,
        })
    }
}

/// A name with its length in front.
fn name(input: &mut Reader<'_>) -> Result<String, Stop> {
    let size = input.u32()?;
    if size > LONGEST_NAME {
        return Err(Error::TooLarge {
            what: "the desktop's name",
            size: size.into(),
        }
        .into());
    }
    let name = input.bytes(size as usize)?;
    Ok(String::from_utf8_lossy(name).into_owned())
}

/// Where in the stream the next byte belongs.
#[derive(Debug, Default)]
enum State {
    /// At the number of a message.
    #[default]
    Message,
    /// Among the rectangles of an update.
    Update(Update),
    /// In data that nobody wants, of which this much is left.
    Skip(usize),
    /// Nowhere: something could not be read.
    Failed,
}

/// The client's side of the protocol, from the end of the login on.
///
/// It does no input or output of its own: bytes from the server go into [`Session::receive`], bytes for the server come
/// out of [`Session::take_output`], and what the server told comes out of [`Session::next_event`]. The picture is drawn as
/// its data arrives; [`Event::Updated`] says when it is whole again.
///
/// ```
/// # fn example(desktop: coqui_vnc::Desktop, from_server: &[u8]) -> Result<(), coqui_vnc::Error> {
/// use coqui_vnc::{Event, Options, Session};
///
/// let mut session = Session::new(desktop, Options::new())?;
/// let to_server = session.take_output();
/// session.receive(from_server)?;
/// while let Some(event) = session.next_event() {
///     if let Event::Updated(parts) = event {
///         println!("{} parts of {:?} are new", parts.len(), session.picture());
///     }
/// }
/// # Ok(())
/// # }
/// ```
#[derive(Debug)]
pub struct Session {
    pixel_format: PixelFormat,
    map: ColourMap,
    picture: Picture,
    screens: Vec<Screen>,
    name: String,
    decoders: Decoders,
    clipboard: clipboard::State,
    wants_clipboard: bool,
    sound: Option<SoundFormat>,
    extensions: Vec<Box<dyn Extension>>,
    max_pixels: usize,

    state: State,
    /// Bytes that arrived and are not read, and how many the next step needs.
    arrived: Vec<u8>,
    needed: usize,
    output: Vec<u8>,
    events: VecDeque<Event>,

    features: BTreeSet<Feature>,
    tally: BTreeMap<i32, u64>,
    relative_pointer: bool,
    automatic: bool,
    /// Whether an update was asked for and no pixels have come since.
    requested: bool,
    wants_continuous: bool,
    continuous: bool,
}

impl Session {
    /// Starts a session on this desktop: tells the server what the client wants and asks for the whole picture.
    ///
    /// # Errors
    ///
    /// [`Error::Malformed`] for pixels that cannot be read, and [`Error::TooLarge`] for a picture beyond
    /// [`Options::max_pixels`].
    pub fn new(desktop: Desktop, options: Options) -> Result<Self, Error> {
        let pixel_format = options.pixel_format.unwrap_or(desktop.pixel_format);
        if !pixel_format.is_supported() {
            return Err(Error::Malformed("pixels of an impossible format"));
        }
        let mut output = Vec::new();
        if options.pixel_format.is_some() {
            output.extend([from_client::SET_PIXEL_FORMAT, 0, 0, 0]);
            pixel_format.write(&mut output);
        }
        let encodings = options.numbers();
        output.extend([from_client::SET_ENCODINGS, 0]);
        output.extend((encodings.len() as u16).to_be_bytes());
        output.extend(encodings.iter().flat_map(|number| number.to_be_bytes()));

        let mut session = Self {
            pixel_format,
            map: ColourMap::default(),
            picture: Picture::default(),
            screens: Vec::new(),
            name: desktop.name,
            decoders: Decoders::default(),
            clipboard: clipboard::State::new(options.clipboard, options.clipboard_limit),
            wants_clipboard: options.clipboard != Formats::NONE,
            sound: options.sound,
            extensions: options.extensions,
            max_pixels: options.max_pixels,
            state: State::Message,
            arrived: Vec::new(),
            needed: 1,
            output,
            events: VecDeque::new(),
            features: BTreeSet::new(),
            tally: BTreeMap::new(),
            relative_pointer: false,
            automatic: options.automatic,
            requested: false,
            wants_continuous: options.continuous,
            continuous: false,
        };
        session.set_size(desktop.width, desktop.height)?;
        session.request_update(false);
        Ok(session)
    }

    /// Takes in bytes from the server, however they are cut.
    ///
    /// # Errors
    ///
    /// What was wrong with them. The session cannot go on after that.
    pub fn receive(&mut self, bytes: &[u8]) -> Result<(), Error> {
        if matches!(self.state, State::Failed) {
            return Err(Error::Ended);
        }
        self.arrived.extend_from_slice(bytes);
        if self.arrived.len() < self.needed {
            return Ok(());
        }
        let mut arrived = core::mem::take(&mut self.arrived);
        let mut read = 0;
        loop {
            let mut input = Reader::new(&arrived[read..]);
            let (sent, told) = (self.output.len(), self.events.len());
            match self.step(&mut input) {
                Ok(()) => read += input.taken(),
                Err(Stop::Short(needed)) => {
                    self.output.truncate(sent);
                    self.events.truncate(told);
                    self.needed = needed;
                    break;
                }
                Err(Stop::Failed(error)) => {
                    self.state = State::Failed;
                    return Err(error);
                }
            }
        }
        arrived.drain(..read);
        self.arrived = arrived;
        Ok(())
    }

    /// What is to be sent to the server, which is then forgotten here.
    #[must_use = "the server waits for it"]
    pub fn take_output(&mut self) -> Vec<u8> {
        core::mem::take(&mut self.output)
    }

    /// Whether there is anything to be sent.
    #[must_use]
    pub fn has_output(&self) -> bool {
        !self.output.is_empty()
    }

    /// How many bytes wait to be sent. A server that takes nothing lets them grow, so a program that has much to say stops
    /// while they are many.
    #[must_use]
    pub fn unsent(&self) -> usize {
        self.output.len()
    }

    /// The next thing the server told.
    pub fn next_event(&mut self) -> Option<Event> {
        self.events.pop_front()
    }

    /// The picture as far as it has arrived.
    #[must_use]
    pub fn picture(&self) -> &Picture {
        &self.picture
    }

    /// The desktop's name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The screens the picture is made of. Empty where the server does not tell.
    #[must_use]
    pub fn screens(&self) -> &[Screen] {
        &self.screens
    }

    /// Whether the server has said that it can do this.
    #[must_use]
    pub fn supports(&self, feature: Feature) -> bool {
        self.features.contains(&feature)
    }

    /// How many rectangles of each encoding have arrived, by the encoding's number.
    #[must_use]
    pub fn tally(&self) -> &BTreeMap<i32, u64> {
        &self.tally
    }

    fn found(&mut self, feature: Feature) -> bool {
        let new = self.features.insert(feature);
        if new {
            self.events.push_back(Event::Supports(feature));
        }
        new
    }

    /// Reads one step's worth. Where that is too short, the state is as it was.
    fn step(&mut self, input: &mut Reader<'_>) -> Result<(), Stop> {
        match core::mem::take(&mut self.state) {
            State::Message => {
                let next = self.message(input);
                self.state = next?;
                Ok(())
            }
            State::Update(mut update) => {
                let complete = self.update(&mut update, input);
                match complete {
                    Ok(true) => self.end_update(update),
                    _ => self.state = State::Update(update),
                }
                complete.map(|_| ())
            }
            State::Skip(left) => {
                let here = input.rest().min(left);
                if left > 0 && here == 0 {
                    self.state = State::Skip(left);
                    return Err(Stop::Short(1));
                }
                input.bytes(here)?;
                if left > here {
                    self.state = State::Skip(left - here);
                }
                Ok(())
            }
            State::Failed => Err(Error::Ended.into()),
        }
    }

    /// Reads a message, and answers what follows it.
    fn message(&mut self, input: &mut Reader<'_>) -> Result<State, Stop> {
        let number = input.u8()?;
        match number {
            from_server::FRAMEBUFFER_UPDATE => {
                input.u8()?;
                return Ok(State::Update(Update::new(input.u16()?)));
            }
            from_server::COLOUR_MAP => {
                input.u8()?;
                let (first, count) = (input.u16()?, input.u16()?);
                let entries = input.bytes(usize::from(count) * 6)?;
                for (index, entry) in entries.as_chunks::<6>().0.iter().enumerate() {
                    let part = |at: usize| u16::from_be_bytes([entry[at], entry[at + 1]]);
                    self.map
                        .set(usize::from(first) + index, [part(0), part(2), part(4)]);
                }
            }
            from_server::BELL => self.events.push_back(Event::Bell),
            from_server::CUT_TEXT => return self.cut_text(input),
            from_server::END_OF_CONTINUOUS_UPDATES => {
                if self.found(Feature::ContinuousUpdates) && self.wants_continuous {
                    self.set_continuous(true);
                } else {
                    self.continuous = false;
                }
            }
            from_server::FENCE => self.fence(input)?,
            from_server::POWER => {
                let [_, _, code] = input.array()?;
                match code {
                    1 => _ = self.found(Feature::Power),
                    _ => self.events.push_back(Event::PowerRefused),
                }
            }
            from_server::QEMU => match input.u8()? {
                qemu::SOUND => self.events.extend(sound::read(input)?.map(Event::Sound)),
                _ => return Err(Error::UnknownMessage(number).into()),
            },
            _ => {
                let known = self
                    .extensions
                    .iter()
                    .position(|extension| extension.has_message(number));
                let Some(index) = known else {
                    return Err(Error::UnknownMessage(number).into());
                };
                self.extend(index, |extension, exchange| {
                    extension.message(number, input, exchange)
                })?;
            }
        }
        Ok(State::Message)
    }

    /// Lets an extension read. Answers what it drew.
    fn extend(
        &mut self,
        index: usize,
        read: impl FnOnce(&mut dyn Extension, &mut Exchange<'_>) -> Result<(), Stop>,
    ) -> Result<Option<Rect>, Stop> {
        let extension = &mut self.extensions[index];
        let mut exchange = Exchange {
            name: extension.name(),
            picture: &mut self.picture,
            output: &mut self.output,
            events: &mut self.events,
            drawn: None,
        };
        read(extension.as_mut(), &mut exchange)?;
        Ok(exchange.drawn)
    }

    fn cut_text(&mut self, input: &mut Reader<'_>) -> Result<State, Stop> {
        input.bytes(3)?;
        let size = input.i32()?;
        // Without the extension there are no lengths below zero, only ones nobody can mean.
        let extended = size < 0 && self.wants_clipboard;
        let size = if extended {
            size.unsigned_abs() as usize
        } else {
            size as u32 as usize
        };
        if size > self.clipboard.limit.saturating_add(clipboard::OVERHEAD) {
            if self.wants_clipboard {
                let told = Clipboard::TooLarge(size as u64);
                self.events.push_back(Event::Clipboard(told));
            }
            return Ok(State::Skip(size));
        }
        let data = input.bytes(size)?;
        let told = if extended {
            let was_extended = self.clipboard.is_extended();
            let told = self.clipboard.extended(data, &mut self.output)?;
            if !was_extended && self.clipboard.is_extended() {
                self.found(Feature::ExtendedClipboard);
            }
            told
        } else {
            self.clipboard.plain(data)
        };
        self.events.extend(told.map(Event::Clipboard));
        Ok(State::Message)
    }

    /// Answers a request to say when everything before it is done, which here is always at once.
    fn fence(&mut self, input: &mut Reader<'_>) -> Result<(), Stop> {
        const REQUEST: u32 = 1 << 31;
        const KNOWN: u32 = 0b111;
        input.bytes(3)?;
        let flags = input.u32()?;
        let size = input.u8()?;
        let payload = input.bytes(size.into())?;
        self.found(Feature::Fence);
        if flags & REQUEST != 0 {
            self.output.extend([from_client::FENCE, 0, 0, 0]);
            self.output.extend((flags & KNOWN).to_be_bytes());
            self.output.push(size);
            self.output.extend(payload);
        }
        Ok(())
    }

    fn set_size(&mut self, width: u16, height: u16) -> Result<(), Error> {
        let pixels = usize::from(width) * usize::from(height);
        if pixels > self.max_pixels {
            return Err(Error::TooLarge {
                what: "the picture",
                size: pixels as u64,
            });
        }
        self.picture.resize(width, height);
        Ok(())
    }
}
