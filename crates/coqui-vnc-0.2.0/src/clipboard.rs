//! The clipboard: Latin-1 text with every server, and with those that have the extension also Unicode, RTF, HTML and
//! pictures, which are announced first and sent only when they are asked for.

use core::ops::{BitAnd, BitOr};
use std::io::Write as _;

use flate2::Compression;
use flate2::write::ZlibEncoder;

use crate::Error;
use crate::decode::Inflate;
use crate::number::from_client::CUT_TEXT;
use crate::wire::{Reader, Source as _, Stop};

const CAPS: u32 = 1 << 24;
const REQUEST: u32 = 1 << 25;
const PEEK: u32 = 1 << 26;
const NOTIFY: u32 = 1 << 27;
const PROVIDE: u32 = 1 << 28;
const ACTIONS: u32 = 0xff00_0000;
const FORMATS: u32 = 0xffff;

/// The most small bytes an extended message has beside its data.
pub(crate) const OVERHEAD: usize = 1024;

/// A set of clipboard formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Formats(u32);

impl Formats {
    /// Nothing.
    pub const NONE: Self = Self(0);
    /// Unicode text.
    pub const TEXT: Self = Self(1);
    /// Rich Text Format.
    pub const RTF: Self = Self(2);
    /// HTML, as Windows keeps it.
    pub const HTML: Self = Self(4);
    /// A picture: a Windows bitmap without its file header.
    pub const PICTURE: Self = Self(8);
    /// All of them.
    pub const ALL: Self = Self(15);

    /// Whether every one of `formats` is in the set.
    #[must_use]
    pub const fn contains(self, formats: Self) -> bool {
        self.0 & formats.0 == formats.0
    }

    /// Whether the set is empty.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

impl BitOr for Formats {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl BitAnd for Formats {
    type Output = Self;

    fn bitand(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }
}

/// What the clipboard holds, in one of its formats.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ClipboardItem {
    /// Text whose lines end with a newline alone.
    Text(String),
    /// Rich Text Format.
    Rtf(Vec<u8>),
    /// HTML, with the header that Windows puts in front of it.
    Html(Vec<u8>),
    /// A Windows bitmap that begins with its information header.
    Picture(Vec<u8>),
}

impl ClipboardItem {
    /// The format it is in.
    #[must_use]
    pub const fn format(&self) -> Formats {
        match self {
            Self::Text(_) => Formats::TEXT,
            Self::Rtf(_) => Formats::RTF,
            Self::Html(_) => Formats::HTML,
            Self::Picture(_) => Formats::PICTURE,
        }
    }

    fn read(format: Formats, data: &[u8]) -> Option<Self> {
        Some(match format {
            Formats::TEXT => {
                let end = data.iter().position(|byte| *byte == 0);
                let text = String::from_utf8_lossy(&data[..end.unwrap_or(data.len())]);
                Self::Text(text.replace("\r\n", "\n"))
            }
            Formats::RTF => Self::Rtf(data.to_vec()),
            Formats::HTML => Self::Html(data.to_vec()),
            Formats::PICTURE => Self::Picture(data.to_vec()),
            _ => return None,
        })
    }

    fn write(&self) -> Vec<u8> {
        match self {
            Self::Text(text) => {
                let lines = text.replace("\r\n", "\n").replace('\n', "\r\n");
                [lines.as_bytes(), &[0]].concat()
            }
            Self::Rtf(data) | Self::Html(data) | Self::Picture(data) => data.clone(),
        }
    }
}

/// What happens to the remote clipboard.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Clipboard {
    /// It holds something new, in these formats. None of them means that it was emptied.
    Offered(Formats),
    /// What it holds has arrived.
    Arrived(Vec<ClipboardItem>),
    /// It holds more than this side takes: this many bytes.
    TooLarge(u64),
    /// Whether it can be reached now, which may change when a guest starts its agent.
    Available(bool),
}

/// Both sides of the clipboard as far as they are known.
#[derive(Debug)]
pub(crate) struct State {
    /// The formats taken from the server, and asked for as soon as it has them.
    wanted: Formats,
    /// The most bytes taken at once.
    pub(crate) limit: usize,
    /// What the server's extension can do, once it has said so.
    theirs: Option<u32>,
    /// What this side has.
    ours: Vec<ClipboardItem>,
}

impl State {
    pub(crate) fn new(wanted: Formats, limit: usize) -> Self {
        Self {
            wanted,
            limit,
            theirs: None,
            ours: Vec::new(),
        }
    }

    pub(crate) fn is_extended(&self) -> bool {
        self.theirs.is_some()
    }

    /// Tells the server what this side has now.
    pub(crate) fn offer(&mut self, items: Vec<ClipboardItem>, out: &mut Vec<u8>) {
        self.ours = items;
        if self.is_extended() {
            self.announce(out);
            return;
        }
        let text = self.ours.iter().find_map(|item| match item {
            ClipboardItem::Text(text) => Some(text),
            _ => None,
        });
        if let Some(text) = text {
            let text: Vec<u8> = text
                .replace("\r\n", "\n")
                .chars()
                .map(|letter| u8::try_from(letter).unwrap_or(b'?'))
                .collect();
            out.extend([CUT_TEXT, 0, 0, 0]);
            out.extend((text.len() as u32).to_be_bytes());
            out.extend(text);
        }
    }

    /// Says which formats there are; to a server that could not ask for them, sends them at once.
    fn announce(&self, out: &mut Vec<u8>) {
        let theirs = self.theirs.unwrap_or_default();
        if theirs & NOTIFY != 0 {
            let formats = self.ours.iter().fold(0, |all, item| all | item.format().0);
            message(NOTIFY | formats, &[], out);
        } else if theirs & PROVIDE != 0 {
            self.provide(Formats(theirs & FORMATS), out);
        }
    }

    /// Asks for what the server has in these formats.
    pub(crate) fn request(&self, formats: Formats, out: &mut Vec<u8>) {
        if !formats.is_empty() {
            message(REQUEST | formats.0, &[], out);
        }
    }

    fn provide(&self, formats: Formats, out: &mut Vec<u8>) {
        let mut items: Vec<&ClipboardItem> = self
            .ours
            .iter()
            .filter(|item| formats.contains(item.format()))
            .collect();
        items.sort_by_key(|item| item.format().0);
        items.dedup_by_key(|item| item.format());
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        let mut sent = 0;
        for item in items {
            let data = item.write();
            // Writing into memory does not fail.
            let _ = encoder.write_all(&(data.len() as u32).to_be_bytes());
            let _ = encoder.write_all(&data);
            sent |= item.format().0;
        }
        message(PROVIDE | sent, &encoder.finish().unwrap_or_default(), out);
    }

    /// Plain text from the server, for a client that wants any.
    pub(crate) fn plain(&self, text: &[u8]) -> Option<Clipboard> {
        self.wanted.contains(Formats::TEXT).then(|| {
            let text = text.iter().copied().map(char::from).collect();
            Clipboard::Arrived(vec![ClipboardItem::Text(text)])
        })
    }

    /// An extended message, complete.
    pub(crate) fn extended(
        &mut self,
        data: &[u8],
        out: &mut Vec<u8>,
    ) -> Result<Option<Clipboard>, Error> {
        let mut input = Reader::new(data);
        let Ok(flags) = input.u32() else {
            return Err(Error::Malformed("a clipboard message without its flags"));
        };
        let formats = Formats(flags & Formats::ALL.0);
        if flags & CAPS != 0 {
            // The sizes that follow say what may be sent without being asked, which is never done here.
            self.theirs = Some(flags);
            let formats = self.wanted.0;
            let nothing_unasked = vec![0; formats.count_ones() as usize * 4];
            let actions = CAPS | REQUEST | PEEK | NOTIFY | PROVIDE;
            message(actions | formats, &nothing_unasked, out);
            if !self.ours.is_empty() {
                self.announce(out);
            }
            return Ok(None);
        }
        Ok(match flags & ACTIONS {
            REQUEST => {
                self.provide(formats, out);
                None
            }
            PEEK => {
                self.announce(out);
                None
            }
            NOTIFY => {
                self.request(formats & self.wanted, out);
                Some(Clipboard::Offered(formats))
            }
            PROVIDE => Some(self.arrived(flags, input.bytes(data.len() - 4).unwrap_or(&[]))?),
            _ => None,
        })
    }

    fn arrived(&self, flags: u32, data: &[u8]) -> Result<Clipboard, Error> {
        let mut inflate = Inflate::default();
        let mut data = inflate.open(data);
        let mut items = Vec::new();
        let mut total = 0;
        for bit in (0..16).filter(|bit| flags >> bit & 1 != 0) {
            let size = whole(data.take(4))?;
            let size = u32::from_be_bytes([size[0], size[1], size[2], size[3]]) as usize;
            total += size;
            if total > self.limit {
                return Ok(Clipboard::TooLarge(total as u64));
            }
            let data = whole(data.take(size))?;
            items.extend(ClipboardItem::read(Formats(1 << bit), data));
        }
        Ok(Clipboard::Arrived(items))
    }
}

fn whole(data: Result<&[u8], Stop>) -> Result<&[u8], Error> {
    data.map_err(|stop| match stop {
        Stop::Failed(error) => error,
        Stop::Short(_) => Error::Malformed("a clipboard message that ends early"),
    })
}

fn message(flags: u32, data: &[u8], out: &mut Vec<u8>) {
    out.extend([CUT_TEXT, 0, 0, 0]);
    // A length below zero marks the extended form.
    out.extend((-(data.len() as i32 + 4)).to_be_bytes());
    out.extend(flags.to_be_bytes());
    out.extend(data);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The body of the only message in `out`.
    fn body(out: &mut Vec<u8>) -> Vec<u8> {
        let message = core::mem::take(out);
        assert_eq!(message[..4], [CUT_TEXT, 0, 0, 0]);
        let size = i32::from_be_bytes(message[4..8].try_into().unwrap());
        assert_eq!(size.unsigned_abs() as usize, message.len() - 8);
        message[8..].to_vec()
    }

    fn items() -> Vec<ClipboardItem> {
        vec![
            ClipboardItem::Picture(vec![40, 0, 0, 0]),
            ClipboardItem::Text("día\n€".into()),
            ClipboardItem::Html(b"<b>a</b>".to_vec()),
        ]
    }

    /// Two sides that have told each other what they can do.
    fn pair() -> (State, State) {
        let mut out = Vec::new();
        let mut left = State::new(Formats::ALL, 1000);
        let mut right = State::new(Formats::ALL, 1000);
        let caps = CAPS | REQUEST | PEEK | NOTIFY | PROVIDE | FORMATS;
        left.extended(&caps.to_be_bytes(), &mut out).unwrap();
        right.extended(&body(&mut out), &mut out).unwrap();
        (left, right)
    }

    #[test]
    fn an_offer_is_asked_for_and_sent() {
        let (mut left, mut right) = pair();
        let mut out = Vec::new();
        left.offer(items(), &mut out);
        let offered = right.extended(&body(&mut out), &mut out).unwrap();
        let formats = Formats::TEXT | Formats::HTML | Formats::PICTURE;
        assert_eq!(offered, Some(Clipboard::Offered(formats)));
        left.extended(&body(&mut out), &mut out).unwrap();
        let arrived = right.extended(&body(&mut out), &mut out).unwrap();
        let mut expected = items();
        expected.sort_by_key(|item| item.format().0);
        assert_eq!(arrived, Some(Clipboard::Arrived(expected)));
    }

    #[test]
    fn a_plain_server_gets_latin_1() {
        let mut state = State::new(Formats::TEXT, 1000);
        let mut out = Vec::new();
        state.offer(items(), &mut out);
        assert_eq!(out, *b"\x06\0\0\0\0\0\0\x05d\xeda\n?");
        // Once it turns out to have the extension, it is told about the same clipboard.
        out.clear();
        let caps = (CAPS | NOTIFY).to_be_bytes();
        state.extended(&caps, &mut out).unwrap();
        assert_eq!(out[out.len() - 4..], (NOTIFY | 13).to_be_bytes());
    }

    #[test]
    fn too_much_is_told_and_nonsense_refused() {
        let (mut left, mut right) = pair();
        right.limit = 5;
        let mut out = Vec::new();
        left.offer(items(), &mut out);
        out.clear();
        left.provide(Formats::ALL, &mut out);
        let message = body(&mut out);
        let arrived = right.extended(&message, &mut out).unwrap();
        assert!(matches!(arrived, Some(Clipboard::TooLarge(_))));
        assert!(right.extended(&message[..9], &mut out).is_err());
        assert!(right.extended(&[1, 2], &mut out).is_err());
    }
}
