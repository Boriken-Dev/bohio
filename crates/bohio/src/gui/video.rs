// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The video a desktop's source already has, handed on as it is.
//!
//! The source keeps what is not read, and lets go of it up to the next key. So a slow link needs only that the engine stops
//! reading: it does while a packet it sent is older than [`BEHIND`] and not acknowledged.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use bohio_api::guatiao::library::Object;
use bohio_api::video::{VideoFormat, VideoSession, VideoWanted};
use bohio_proto::gui::{
    Done, GuiOutput, VideoAck, VideoBegins, VideoKey, VideoOff, VideoOn, VideoOver, VideoPacket,
    Want,
};
use bohio_proto::{ErrorBody, ErrorCode};
use bohio_x11::source::gui_error;

use super::{Reply, Stream, bad};

/// How long a stream that carries video waits for the client before it looks for more of it.
const LOOKING: Duration = Duration::from_millis(5);

/// How far a client may be behind before it is sent no more.
const BEHIND: Duration = Duration::from_secs(1);

/// How many codecs a client may name.
const MAX_CODECS: usize = 16;

/// Video a client asked for.
pub(super) struct Viewing {
    seq: u64,
    session: Object<dyn VideoSession>,
    /// The packets that are not acknowledged, and when each was sent.
    sent: VecDeque<(u64, Instant)>,
    /// How many packets the source left out since the last one that was sent.
    dropped: u32,
}

impl Viewing {
    fn is_behind(&self, now: Instant) -> bool {
        self.sent
            .front()
            .is_some_and(|(_, at)| now.saturating_duration_since(*at) > BEHIND)
    }

    fn took(&mut self, packet: u64) {
        while self.sent.front().is_some_and(|(sent, _)| *sent <= packet) {
            self.sent.pop_front();
        }
    }
}

impl Stream<'_> {
    pub(super) fn video_on(&mut self, request: VideoOn) -> Reply {
        self.viewing = None;
        self.need(Want::View)?;
        if request.codecs.is_empty() || request.codecs.len() > MAX_CODECS {
            return Err(bad(&format!("name from 1 to {MAX_CODECS} codecs")));
        }
        let display = self.state()?.display(request.display.as_ref())?.id.clone();
        let mut wanted = VideoWanted::of(Some(display.as_str()), &[]);
        wanted.codecs = request.codecs;
        let session = self.call(|| self.desktop.video(wanted))?;
        let format = session.format().map_err(|error| gui_error(&error))?;
        self.answer(&begins(request.seq, format, self.chunk)?)?;
        self.viewing = Some(Viewing {
            seq: request.seq,
            session,
            sent: VecDeque::new(),
            dropped: 0,
        });
        Ok(())
    }

    pub(super) fn video_off(&mut self, request: VideoOff) -> Reply {
        self.viewing = None;
        self.answer(&GuiOutput::VideoOver(VideoOver {
            seq: request.seq,
            reason: None,
        }))
    }

    pub(super) fn video_ack(&mut self, ack: VideoAck) -> Reply {
        if let Some(viewing) = &mut self.viewing {
            viewing.took(ack.packet);
        }
        Ok(())
    }

    pub(super) fn video_key(&mut self, request: VideoKey) -> Reply {
        self.need(Want::View)?;
        let Some(viewing) = &self.viewing else {
            return Err(bad("no video is sent"));
        };
        viewing
            .session
            .want_key()
            .map_err(|error| gui_error(&error))?;
        self.answer(&GuiOutput::Done(Done {
            seq: request.seq,
            later: true,
        }))
    }

    /// How long to wait for the client, which is `wait` without video.
    pub(super) fn looking(&self, wait: Duration) -> Duration {
        if self.viewing.is_some() {
            wait.min(LOOKING)
        } else {
            wait
        }
    }

    /// Sends the packets that came since the last time. `false` when the stream ended.
    pub(super) fn show_video(&mut self) -> bool {
        // Taken out, so that whatever ends it lets go of the source too.
        let Some(mut viewing) = self.viewing.take() else {
            return true;
        };
        if viewing.is_behind(Instant::now()) {
            self.viewing = Some(viewing);
            return true;
        }
        let seq = viewing.seq;
        let seen = match viewing.session.read(0) {
            Ok(seen) => seen,
            Err(error) => return self.video_over(seq, ErrorBody::from(gui_error(&error)).message),
        };
        if let Some(format) = seen.format {
            match begins(seq, format, self.chunk) {
                Ok(frame) if self.send(&frame) => {}
                Ok(_) => return false,
                Err(body) => return self.video_over(seq, body.message),
            }
        }
        let lost = u32::try_from(seen.dropped).unwrap_or(u32::MAX);
        viewing.dropped = viewing.dropped.saturating_add(lost);
        if lost > 0 && seen.packets.is_empty() {
            // The next key may be far away. A source that cannot hurry it goes on as it is.
            let _ = viewing.session.want_key();
        }
        for packet in seen.packets {
            self.filmed += 1;
            let data = packet.data.0;
            let header = VideoPacket {
                packet: self.filmed,
                at_us: packet.at_us,
                key: packet.key,
                dropped: std::mem::take(&mut viewing.dropped),
                length: data.len() as u64,
            };
            viewing.sent.push_back((self.filmed, Instant::now()));
            if !self.send(&GuiOutput::VideoPacket(header)) {
                return false;
            }
            for piece in data.chunks(self.chunk) {
                if !self.send(&GuiOutput::Data(piece.to_vec())) {
                    return false;
                }
            }
        }
        if let Some(ending) = seen.ended {
            return self.video_over(seq, ending.text.unwrap_or(ending.why));
        }
        self.viewing = Some(viewing);
        true
    }

    fn video_over(&self, seq: u64, reason: String) -> bool {
        let reason = Some(reason);
        self.send(&GuiOutput::VideoOver(VideoOver { seq, reason }))
    }
}

/// `format` for the wire, where one message holds up to `most` bytes of setup.
fn begins(seq: u64, format: VideoFormat, most: usize) -> Result<GuiOutput, ErrorBody> {
    let wrong = |what: &str| {
        ErrorBody::new(
            ErrorCode::Internal,
            format!("the desktop's video has {what}"),
        )
    };
    let side = |number: u64| {
        u32::try_from(number)
            .ok()
            .filter(|number| *number > 0)
            .ok_or_else(|| wrong("no size"))
    };
    let setup = format.setup.map(|setup| setup.0).unwrap_or_default();
    if setup.len() > most {
        return Err(wrong("a setup larger than this host sends"));
    }
    let small = |number: Option<u64>| number.and_then(|number| u32::try_from(number).ok());
    Ok(GuiOutput::VideoBegins(VideoBegins {
        seq,
        codec: format.codec,
        width: side(format.width)?,
        height: side(format.height)?,
        framing: format.framing,
        length_size: small(format.length_size),
        setup,
        rotation: small(format.rotation),
        matrix: format.matrix,
        range: format.range,
        primaries: format.primaries,
        transfer: format.transfer,
    }))
}
