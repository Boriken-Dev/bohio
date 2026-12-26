//! A desktop's picture as the video its source already has.

use std::collections::VecDeque;
use std::time::Duration;

use bohio_proto::gui::{
    DisplayId, GuiInput, GuiOutput, VIDEO, VideoAck, VideoBegins, VideoKey, VideoOff, VideoOn,
    VideoPacket,
};

use super::{Gui, Item, OPEN_WAIT};
use crate::Error;

/// What [`Gui::next_video`] gives.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum VideoEvent {
    /// The packets that follow are to be decoded in another way.
    Begins(VideoBegins),
    /// A coded picture, and its bytes as the encoder wrote them.
    Packet(VideoPacket, Vec<u8>),
    /// It ended by itself, and why.
    Over(Option<String>),
}

/// How many bytes of video wait for [`Gui::next_video`]. A host stops far earlier, since a packet is acknowledged when it
/// is taken.
const WAITING_BYTES: usize = 128 * 1024 * 1024;
/// How many events of it wait at most.
const WAITING_EVENTS: usize = 4096;

/// The video that is not taken yet.
#[derive(Debug, Default)]
pub(super) struct Videos {
    waiting: VecDeque<VideoEvent>,
    bytes: usize,
}

impl Videos {
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    /// `false` for a host that sends more without being told that anything arrived.
    pub(super) fn push(&mut self, event: VideoEvent) -> bool {
        if let VideoEvent::Packet(_, data) = &event {
            self.bytes += data.len();
        }
        self.waiting.push_back(event);
        self.bytes <= WAITING_BYTES && self.waiting.len() <= WAITING_EVENTS
    }

    fn pop(&mut self) -> Option<VideoEvent> {
        let event = self.waiting.pop_front()?;
        if let VideoEvent::Packet(_, data) = &event {
            self.bytes -= data.len();
        }
        Some(event)
    }
}

impl Gui {
    /// Has the host send the video of `display` (the primary one for none), for [`Gui::next_video`], in the first of
    /// `codecs` it has. It says how the packets are to be decoded; the first of them is a key.
    ///
    /// # Errors
    ///
    /// As [`Gui::snapshot`]; `unsupported` from a desktop without video, or with none in these codecs.
    pub fn view(
        &self,
        display: Option<&DisplayId>,
        codecs: &[&str],
        timeout: Option<Duration>,
    ) -> Result<VideoBegins, Error> {
        self.must_serve(VIDEO)?;
        let seq = self.seq();
        let frame = GuiInput::VideoOn(VideoOn {
            seq,
            display: display.cloned(),
            codecs: codecs.iter().map(|&codec| codec.to_owned()).collect(),
        });
        self.ask(seq, &frame, timeout, |item| match item {
            Item::Frame(GuiOutput::VideoBegins(begins)) => Some(begins),
            _ => None,
        })
    }

    /// Has the host send no more of it.
    ///
    /// # Errors
    ///
    /// As [`Gui::snapshot`].
    pub fn stop_viewing(&self, timeout: Option<Duration>) -> Result<(), Error> {
        self.must_serve(VIDEO)?;
        let seq = self.seq();
        let frame = GuiInput::VideoOff(VideoOff { seq });
        self.ask(seq, &frame, timeout, |item| match item {
            Item::Frame(GuiOutput::VideoOver(_)) => Some(()),
            _ => None,
        })
    }

    /// Asks for a key soon: the decoder lost its place.
    ///
    /// # Errors
    ///
    /// As [`Gui::snapshot`]; `bad_request` when no video is sent.
    pub fn want_key(&self, timeout: Option<Duration>) -> Result<(), Error> {
        self.must_serve(VIDEO)?;
        let seq = self.seq();
        let frame = GuiInput::VideoKey(VideoKey { seq });
        self.ask(seq, &frame, timeout, |item| match item {
            Item::Frame(GuiOutput::Done(_)) => Some(()),
            _ => None,
        })
    }

    /// The next of the video, which tells the host that it arrived. A caller that falls more than a second behind is sent no
    /// more until it caught up, and then goes on at a key that says how much was left out.
    ///
    /// # Errors
    ///
    /// [`Error::Timeout`] when nothing came (a still picture sends nothing), and what ended the stream.
    pub fn next_video(&self, timeout: Option<Duration>) -> Result<VideoEvent, Error> {
        let event = self.wait(timeout, |inbox| inbox.videos.pop().map(Ok))?;
        if let VideoEvent::Packet(packet, _) = &event {
            let packet = packet.packet;
            // A stream that is over still gives what arrived; the next call says why it is over.
            if let Ok(ack) = GuiInput::VideoAck(VideoAck { packet }).encode() {
                let _ = self.channel.send_timeout(&ack, Some(OPEN_WAIT));
            }
        }
        Ok(event)
    }

    /// Bounds how many bytes one coded picture may have. The default is 64 MiB; a host that sends a larger one ends the
    /// stream.
    pub fn set_video_limit(&self, max_bytes: u64) {
        self.video_limit
            .store(max_bytes, std::sync::atomic::Ordering::Relaxed);
    }
}
