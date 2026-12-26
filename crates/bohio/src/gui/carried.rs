// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What a stream carries beside the picture: the clipboard in its formats, and what the desktop plays.

use std::time::Duration;

use bohio_api::clipboard::{ClipboardFormat as Held, ClipboardItem};
use bohio_api::guatiao::library::Object;
use bohio_api::sound::{SoundFormat, SoundSession, SoundWanted};
use bohio_proto::gui::{
    CLIPBOARD_FORMATS, ClipboardAsk, ClipboardFetch, ClipboardFormat, ClipboardHeader,
    ClipboardHolds, ClipboardPart, ClipboardPut, ClipboardTaken, GuiOutput, NEWS, REFRESH, RESIZE,
    RequestError, SOUND, SoundBegins, SoundOff, SoundOn, SoundOver, SoundPiece, VIDEO, Want,
};
use bohio_proto::{ErrorBody, ErrorCode};
use bohio_x11::source::gui_error;

use super::{Desktop, Reply, Stream, bad, ended};
use crate::link::{GuiChange, NodeEvent};

/// How long a stream that carries sound waits for the client before it looks for more of it.
const LISTENING: Duration = Duration::from_millis(20);

/// How many formats of one content a client may put on the clipboard.
const MAX_PARTS: usize = 16;

/// Sound a client asked for.
pub(super) struct Hearing {
    seq: u64,
    session: Object<dyn SoundSession>,
}

/// Content that is on its way to the clipboard.
pub(super) struct Putting {
    seq: u64,
    items: Vec<ClipboardItem>,
    /// How many bytes each of `items` is to have.
    lengths: Vec<usize>,
    /// Which of them comes now.
    at: usize,
}

impl Putting {
    /// Takes `data`, and says whether that was all; an error for more than was said.
    fn take(&mut self, mut data: &[u8]) -> Result<bool, ErrorBody> {
        loop {
            let (Some(item), Some(length)) =
                (self.items.get_mut(self.at), self.lengths.get(self.at))
            else {
                return if data.is_empty() {
                    Ok(true)
                } else {
                    Err(bad("more bytes came than the request said"))
                };
            };
            let wanted = length.saturating_sub(item.data.0.len());
            let (now, rest) = data.split_at(wanted.min(data.len()));
            item.data.0.extend_from_slice(now);
            if now.len() < wanted {
                return Ok(false);
            }
            data = rest;
            self.at += 1;
        }
    }
}

/// What `desktop` serves of `granted` beyond the first version of the protocol.
pub(super) fn serves(desktop: &dyn Desktop, granted: &[Want]) -> Vec<String> {
    let can = desktop.capabilities();
    [
        (Want::Clipboard, can.clipboard_formats, CLIPBOARD_FORMATS),
        (Want::Sound, can.sound, SOUND),
        (Want::View, can.video, VIDEO),
        (Want::View, can.news && cfg!(feature = "gui"), NEWS),
        (Want::View, cfg!(feature = "gui"), REFRESH),
        (Want::Input, can.resize, RESIZE),
    ]
    .into_iter()
    .filter(|(want, can, _)| *can && granted.contains(want))
    .map(|(_, _, word)| word.to_owned())
    .collect()
}

fn on_the_wire(formats: Vec<Held>) -> Vec<ClipboardFormat> {
    formats
        .into_iter()
        .map(|held| ClipboardFormat {
            format: held.format,
            size: held.size,
        })
        .collect()
}

impl Stream<'_> {
    pub(super) fn answer(&self, frame: &GuiOutput) -> Reply {
        if self.send(frame) {
            Ok(())
        } else {
            Err(ended())
        }
    }

    fn tell_owner(&self, change: GuiChange) {
        self.context.events.event(&NodeEvent::Gui {
            peer: self.context.peer,
            session: self.context.session.to_owned(),
            change,
        });
    }

    pub(super) fn clipboard_ask(&mut self, request: ClipboardAsk) -> Reply {
        self.need(Want::Clipboard)?;
        let held = self.call(|| self.desktop.clipboard_formats())?;
        self.answer(&GuiOutput::ClipboardHolds(ClipboardHolds::new(
            request.seq,
            held.revision,
            held.private,
            on_the_wire(held.formats),
        )))
    }

    pub(super) fn clipboard_fetch(&mut self, request: ClipboardFetch) -> Reply {
        self.need(Want::Clipboard)?;
        let limit = self.config().clipboard_max_content;
        let wanted = request.formats;
        let held = self.call(|| self.desktop.clipboard(wanted, limit as u64))?;
        let total: usize = held.items.iter().map(|item| item.data.0.len()).sum();
        if total > limit {
            return Err(ErrorBody::new(
                ErrorCode::Internal,
                "the desktop gave more of its clipboard than was asked for",
            ));
        }
        self.counts.clipboard_reads += 1;
        self.tell_owner(GuiChange::ClipboardRead);
        let mut header = ClipboardHeader::new(request.seq, held.revision, held.private);
        header.items = held
            .items
            .iter()
            .map(|item| ClipboardPart {
                format: item.format.clone(),
                length: item.data.0.len() as u64,
            })
            .collect();
        header.left_out = on_the_wire(held.left_out);
        self.answer(&GuiOutput::ClipboardHeader(header))?;
        for item in &held.items {
            for piece in item.data.0.chunks(self.chunk) {
                self.answer(&GuiOutput::Data(piece.to_vec()))?;
            }
        }
        Ok(())
    }

    pub(super) fn clipboard_put(&mut self, request: ClipboardPut) -> Reply {
        if let Some(before) = self.putting.take() {
            let why = bad("another content came before this one was whole");
            self.answer(&GuiOutput::RequestError(RequestError::new(before.seq, why)))?;
        }
        self.need(Want::Clipboard)?;
        if request.items.is_empty() || request.items.len() > MAX_PARTS {
            return Err(bad(&format!("name from 1 to {MAX_PARTS} formats")));
        }
        let limit = self.config().clipboard_max_content as u64;
        let total = request
            .items
            .iter()
            .try_fold(0_u64, |total, part| total.checked_add(part.length));
        if total.is_none_or(|total| total > limit) {
            return Err(bad("the content is larger than this host takes"));
        }
        let mut putting = Putting {
            seq: request.seq,
            lengths: request
                .items
                .iter()
                .map(|part| usize::try_from(part.length).unwrap_or(usize::MAX))
                .collect(),
            items: request
                .items
                .iter()
                .map(|part| ClipboardItem::new(&part.format, Vec::new()))
                .collect(),
            at: 0,
        };
        if putting.take(&[])? {
            return self.put(putting);
        }
        self.putting = Some(putting);
        Ok(())
    }

    /// The bytes of a `clipboard_put`. Those of one that was refused still come, and are left alone.
    pub(super) fn clipboard_data(&mut self, data: &[u8]) -> (u64, Reply) {
        let Some(mut putting) = self.putting.take() else {
            return (0, Ok(()));
        };
        let seq = putting.seq;
        let reply = match putting.take(data) {
            Ok(true) => self.put(putting),
            Ok(false) => {
                self.putting = Some(putting);
                Ok(())
            }
            Err(why) => Err(why),
        };
        (seq, reply)
    }

    fn put(&mut self, putting: Putting) -> Reply {
        // The grant may have changed while the bytes came.
        self.need(Want::Clipboard)?;
        let Putting { seq, items, .. } = putting;
        let formats = self.call(|| self.desktop.set_clipboard(items))?;
        self.counts.clipboard_writes += 1;
        self.tell_owner(GuiChange::ClipboardWritten);
        self.answer(&GuiOutput::ClipboardTaken(ClipboardTaken { seq, formats }))
    }

    pub(super) fn sound_on(&mut self, request: SoundOn) -> Reply {
        self.quiet("another was asked for");
        self.need(Want::Sound)?;
        let mut wanted = SoundWanted::default();
        wanted.codecs = request.codecs;
        let session = self.call(|| self.desktop.sound(wanted))?;
        let format = session.format().map_err(|error| gui_error(&error))?;
        self.answer(&begins(request.seq, &format)?)?;
        self.hearing = Some(Hearing {
            seq: request.seq,
            session,
        });
        self.tell_owner(GuiChange::SoundStarted);
        Ok(())
    }

    pub(super) fn sound_off(&mut self, request: SoundOff) -> Reply {
        self.quiet("the client asked for no more");
        self.answer(&GuiOutput::SoundOver(SoundOver {
            seq: request.seq,
            reason: None,
        }))
    }

    /// Lets go of the sound, if there is any, and tells the owner why.
    pub(super) fn quiet(&mut self, reason: &str) {
        if self.hearing.take().is_some() {
            self.tell_owner(GuiChange::SoundEnded {
                reason: reason.to_owned(),
            });
        }
    }

    /// How long to wait for the client, which is `wait` with nothing to hear.
    pub(super) fn listening(&self, wait: Duration) -> Duration {
        if self.hearing.is_some() {
            wait.min(LISTENING)
        } else {
            wait
        }
    }

    /// Sends what was heard since the last time. `false` when the stream ended.
    pub(super) fn hear_sound(&mut self) -> bool {
        let Some(hearing) = &self.hearing else {
            return true;
        };
        let seq = hearing.seq;
        let heard = match hearing.session.read(0) {
            Ok(heard) => heard,
            Err(error) => return self.sound_over(seq, &ErrorBody::from(gui_error(&error)).message),
        };
        if let Some(format) = &heard.format {
            match begins(seq, format) {
                Ok(frame) if self.send(&frame) => {}
                Ok(_) => return false,
                Err(body) => return self.sound_over(seq, &body.message),
            }
        }
        let mut dropped = u32::try_from(heard.dropped).unwrap_or(u32::MAX);
        for packet in heard.packets {
            let piece = SoundPiece {
                at_us: packet.at_us,
                frames: u32::try_from(packet.frames).unwrap_or(u32::MAX),
                dropped: std::mem::take(&mut dropped),
                data: packet.data.0,
            };
            if !self.send(&GuiOutput::SoundPiece(piece)) {
                return false;
            }
        }
        if let Some(ending) = heard.ended {
            return self.sound_over(seq, ending.text.as_ref().unwrap_or(&ending.why));
        }
        true
    }

    fn sound_over(&mut self, seq: u64, reason: &str) -> bool {
        self.quiet(reason);
        let reason = Some(reason.to_owned());
        self.send(&GuiOutput::SoundOver(SoundOver { seq, reason }))
    }
}

fn begins(seq: u64, format: &SoundFormat) -> Result<GuiOutput, ErrorBody> {
    let number = |number: u64| {
        u32::try_from(number)
            .ok()
            .filter(|number| *number > 0)
            .ok_or_else(|| {
                ErrorBody::new(
                    ErrorCode::Internal,
                    "the desktop's sound has no rate or no channels",
                )
            })
    };
    Ok(GuiOutput::SoundBegins(SoundBegins {
        seq,
        codec: format.codec.clone(),
        rate: number(format.rate)?,
        channels: number(format.channels)?,
        scope: format.scope.clone(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_is_put_together_from_pieces_cut_anywhere() {
        let part = |length: usize| (ClipboardItem::new("x", Vec::new()), length);
        let (items, lengths) = [part(3), part(0), part(2)].into_iter().unzip();
        let mut putting = Putting {
            seq: 1,
            items,
            lengths,
            at: 0,
        };
        assert!(!putting.take(&[1, 2]).unwrap());
        assert!(!putting.take(&[3, 4]).unwrap());
        assert!(putting.take(&[5]).unwrap());
        let parts: Vec<_> = putting.items.iter().map(|item| &item.data.0[..]).collect();
        assert_eq!(parts, [&[1, 2, 3][..], &[], &[4, 5]]);
        assert!(putting.take(&[6]).is_err());
    }
}
