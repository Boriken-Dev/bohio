//! What a stream carries beside the picture: the clipboard in its formats, and what the desktop plays.

use std::collections::VecDeque;
use std::time::Duration;

use bohio_proto::gui::{
    ClipboardAsk, ClipboardFetch, ClipboardFormat, ClipboardHeader, ClipboardHolds, ClipboardPart,
    ClipboardPut, GuiInput, GuiOutput, SoundBegins, SoundOff, SoundOn, SoundPiece,
};

use super::{Gui, Item};
use crate::Error;

/// What a clipboard held at one moment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ClipboardContent {
    /// The number [`ClipboardHolds::revision`] had at that moment.
    pub revision: u64,
    /// Whoever copied it asked that it is not kept.
    pub private: bool,
    /// The MIME types that were asked for and are there, and their bytes.
    pub items: Vec<(String, Vec<u8>)>,
    /// Those that are more than the host sends.
    pub left_out: Vec<ClipboardFormat>,
}

impl ClipboardContent {
    fn read(header: ClipboardHeader, bytes: &[u8]) -> Option<Self> {
        let mut left = bytes;
        let mut items = Vec::with_capacity(header.items.len());
        for part in header.items {
            let (now, rest) = left.split_at_checked(usize::try_from(part.length).ok()?)?;
            items.push((part.format, now.to_vec()));
            left = rest;
        }
        Some(Self {
            revision: header.revision,
            private: header.private,
            items,
            left_out: header.left_out,
        })
    }
}

/// What [`Gui::next_sound`] hears.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SoundEvent {
    /// The sound that follows is to be read in another way.
    Begins(SoundBegins),
    /// A piece of it.
    Piece(SoundPiece),
    /// It ended by itself, and why.
    Over(Option<String>),
}

/// How many bytes of sound wait for [`Gui::next_sound`]: about five seconds of plain stereo. The oldest are lost first.
const WAITING_BYTES: usize = 1024 * 1024;
/// How many events of it wait at most.
const WAITING_EVENTS: usize = 4096;
/// The most bytes in one `0x1b` frame.
const PIECE: usize = 32 * 1024;

/// The sound that is not taken yet.
#[derive(Debug, Default)]
pub(super) struct Sounds {
    waiting: VecDeque<SoundEvent>,
    bytes: usize,
    /// The frames that were lost here, for the next piece to tell.
    lost: u32,
}

impl Sounds {
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    /// `false` for a host that sends more than anybody listens to.
    pub(super) fn push(&mut self, event: SoundEvent) -> bool {
        if let SoundEvent::Piece(piece) = &event {
            self.bytes += piece.data.len();
        }
        self.waiting.push_back(event);
        while self.bytes > WAITING_BYTES || self.waiting.len() > WAITING_EVENTS {
            let oldest = self
                .waiting
                .iter()
                .position(|event| matches!(event, SoundEvent::Piece(_)));
            let Some(SoundEvent::Piece(piece)) = oldest.and_then(|at| self.waiting.remove(at))
            else {
                return false;
            };
            self.bytes -= piece.data.len();
            self.lost = self
                .lost
                .saturating_add(piece.frames)
                .saturating_add(piece.dropped);
        }
        true
    }

    fn pop(&mut self) -> Option<SoundEvent> {
        let mut event = self.waiting.pop_front()?;
        if let SoundEvent::Piece(piece) = &mut event {
            self.bytes -= piece.data.len();
            piece.dropped = piece.dropped.saturating_add(std::mem::take(&mut self.lost));
        }
        Some(event)
    }
}

impl Gui {
    /// Whether the host serves `word` ([`CLIPBOARD_FORMATS`](bohio_proto::gui::CLIPBOARD_FORMATS),
    /// [`SOUND`](bohio_proto::gui::SOUND)) on this stream. What it does not serve it leaves without an answer.
    pub fn serves(&self, word: &str) -> bool {
        self.ready.serves(word)
    }

    pub(super) fn must_serve(&self, word: &str) -> Result<(), Error> {
        if self.serves(word) {
            return Ok(());
        }
        Err(Error::Remote(bohio_proto::ErrorBody::new(
            bohio_proto::ErrorCode::Unsupported,
            format!("the host does not serve {word} on this stream"),
        )))
    }

    /// Which formats the desktop clipboard holds.
    ///
    /// # Errors
    ///
    /// As [`Gui::clipboard`]; `unsupported` from a host that serves only its text.
    pub fn clipboard_formats(&self, timeout: Option<Duration>) -> Result<ClipboardHolds, Error> {
        self.must_serve(bohio_proto::gui::CLIPBOARD_FORMATS)?;
        let seq = self.seq();
        let frame = GuiInput::ClipboardAsk(ClipboardAsk { seq });
        self.ask(seq, &frame, timeout, |item| match item {
            Item::Frame(GuiOutput::ClipboardHolds(holds)) => Some(holds),
            _ => None,
        })
    }

    /// What the desktop clipboard holds in `formats`, the most wanted first.
    ///
    /// # Errors
    ///
    /// As [`Gui::clipboard_formats`]; [`Error::Screen`] for more than [`Gui::set_clipboard_limit`] allows.
    pub fn clipboard_content(
        &self,
        formats: &[&str],
        timeout: Option<Duration>,
    ) -> Result<ClipboardContent, Error> {
        self.must_serve(bohio_proto::gui::CLIPBOARD_FORMATS)?;
        let seq = self.seq();
        let frame = GuiInput::ClipboardFetch(ClipboardFetch {
            seq,
            formats: formats.iter().map(|&format| format.to_owned()).collect(),
        });
        self.ask(seq, &frame, timeout, |item| match item {
            Item::Clipboard(header, bytes) => ClipboardContent::read(header, &bytes),
            _ => None,
        })
    }

    /// Replaces everything the desktop clipboard holds by `items`, which are one content in several MIME types, and says
    /// which of them it took.
    ///
    /// # Errors
    ///
    /// As [`Gui::clipboard_formats`]; `bad_request` for more than the host takes.
    pub fn put_clipboard(
        &self,
        items: &[(&str, &[u8])],
        timeout: Option<Duration>,
    ) -> Result<Vec<String>, Error> {
        self.must_serve(bohio_proto::gui::CLIPBOARD_FORMATS)?;
        // The host takes one content at a time.
        let _one = self
            .putting
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let seq = self.seq();
        let header = GuiInput::ClipboardPut(ClipboardPut {
            seq,
            items: items
                .iter()
                .map(|(format, data)| ClipboardPart {
                    format: (*format).to_owned(),
                    length: data.len() as u64,
                })
                .collect(),
        });
        let pieces = items
            .iter()
            .flat_map(|(_, data)| data.chunks(PIECE))
            .map(|piece| GuiInput::Data(piece.to_vec()));
        self.ask_with(
            seq,
            std::iter::once(header).chain(pieces),
            timeout,
            |item| match item {
                Item::Frame(GuiOutput::ClipboardTaken(taken)) => Some(taken.formats),
                _ => None,
            },
        )
    }

    /// Has the host send what the desktop plays, for [`Gui::next_sound`], and says how it is to be read. `codecs` are those
    /// the caller plays, the best first; plain samples for none.
    ///
    /// # Errors
    ///
    /// As [`Gui::snapshot`]; `denied` without `gui.sound`, `unsupported` from a desktop without sound.
    pub fn listen(&self, codecs: &[&str], timeout: Option<Duration>) -> Result<SoundBegins, Error> {
        self.must_serve(bohio_proto::gui::SOUND)?;
        let seq = self.seq();
        let frame = GuiInput::SoundOn(SoundOn {
            seq,
            codecs: codecs.iter().map(|&codec| codec.to_owned()).collect(),
        });
        self.ask(seq, &frame, timeout, |item| match item {
            Item::Frame(GuiOutput::SoundBegins(begins)) => Some(begins),
            _ => None,
        })
    }

    /// Has the host send no more of it.
    ///
    /// # Errors
    ///
    /// As [`Gui::snapshot`].
    pub fn hush(&self, timeout: Option<Duration>) -> Result<(), Error> {
        self.must_serve(bohio_proto::gui::SOUND)?;
        let seq = self.seq();
        self.ask(
            seq,
            &GuiInput::SoundOff(SoundOff { seq }),
            timeout,
            |item| match item {
                Item::Frame(GuiOutput::SoundOver(_)) => Some(()),
                _ => None,
            },
        )
    }

    /// The next of what the desktop plays. What nobody takes in time is lost, the oldest first, and the piece after it says
    /// how much.
    ///
    /// # Errors
    ///
    /// [`Error::Timeout`] when nothing came, and what ended the stream.
    pub fn next_sound(&self, timeout: Option<Duration>) -> Result<SoundEvent, Error> {
        self.wait(timeout, |inbox| inbox.sounds.pop().map(Ok))
    }

    /// Bounds how many bytes of clipboard content this side reads at once. The default is 32 MiB.
    pub fn set_clipboard_limit(&self, max_bytes: u64) {
        self.clipboard_limit
            .store(max_bytes, std::sync::atomic::Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sound_nobody_takes_is_lost_from_the_front_and_counted() {
        let mut sounds = Sounds::default();
        let begins = SoundBegins {
            seq: 1,
            codec: "pcm_s16le".to_owned(),
            rate: 48_000,
            channels: 2,
            scope: None,
        };
        assert!(sounds.push(SoundEvent::Begins(begins)));
        for at in 0..3 {
            assert!(sounds.push(SoundEvent::Piece(SoundPiece {
                at_us: at,
                frames: 10,
                dropped: 0,
                data: vec![0; WAITING_BYTES / 2],
            })));
        }
        assert!(matches!(sounds.pop(), Some(SoundEvent::Begins(_))));
        let Some(SoundEvent::Piece(piece)) = sounds.pop() else {
            panic!("no piece");
        };
        assert_eq!((piece.at_us, piece.dropped), (1, 10));
        assert!(sounds.pop().is_some() && sounds.pop().is_none());
        assert_eq!(sounds.bytes, 0);
    }

    #[test]
    fn content_that_is_shorter_than_its_parts_say_is_none() {
        let mut header = ClipboardHeader::new(1, 2, false);
        header.items = vec![ClipboardPart {
            format: "text/html".to_owned(),
            length: 3,
        }];
        assert_eq!(ClipboardContent::read(header.clone(), &[1, 2]), None);
        let content = ClipboardContent::read(header, &[1, 2, 3]).unwrap();
        assert_eq!(content.items, [("text/html".to_owned(), vec![1_u8, 2, 3])]);
    }
}
