// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What a fake desktop has beside its picture: a clipboard, sound and video.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use guatiao::Bytes;
use guatiao::library::ProviderError;

use super::lock;
use crate::clipboard::{ClipboardFormat, ClipboardFormats, ClipboardItem};
use crate::model::Ending;
use crate::sound::{SoundFormat, SoundHeard, SoundPacket, SoundSession};
use crate::video::{VideoFormat, VideoPacket, VideoSeen, VideoSession};
use crate::vocab;

/// What was copied last.
#[derive(Debug, Default)]
pub(super) struct Copied {
    pub(super) revision: u64,
    pub(super) private: bool,
    pub(super) items: Vec<ClipboardItem>,
}

impl Copied {
    pub(super) fn put(&mut self, items: Vec<ClipboardItem>, private: bool) {
        self.revision += 1;
        self.private = private;
        self.items = items;
    }

    pub(super) fn text(&self) -> String {
        self.items
            .iter()
            .find(|item| item.format == vocab::clipboard::TEXT)
            .map(|item| String::from_utf8_lossy(&item.data.0).into_owned())
            .unwrap_or_default()
    }

    pub(super) fn formats(&self) -> ClipboardFormats {
        let formats = self
            .items
            .iter()
            .map(|item| ClipboardFormat::new(&item.format, Some(item.data.0.len() as u64)))
            .collect();
        let formats = ClipboardFormats::new(self.revision, formats);
        if self.private {
            formats.private()
        } else {
            formats
        }
    }
}

/// How many frames wait for a listener that is slow to ask: a second of them.
const KEPT: u64 = 48_000;

#[derive(Debug, Default)]
struct Waiting {
    packets: VecDeque<SoundPacket>,
    dropped: u64,
    at: u64,
    ended: Option<Ending>,
}

/// The loudspeaker of a fake desktop, for one who listens: two channels at 48000 frames a second.
#[derive(Debug, Default)]
pub(super) struct Speaker {
    waiting: Mutex<Waiting>,
    happened: Condvar,
}

impl Speaker {
    /// Plays `frames`, a sample of the left and one of the right in each.
    pub(super) fn play(&self, frames: &[[i16; 2]]) {
        let mut waiting = lock(&self.waiting);
        let count = frames.len() as u64;
        let packet = SoundPacket {
            at_us: waiting.at * 1_000_000 / KEPT,
            frames: count,
            data: Bytes(
                frames
                    .iter()
                    .flatten()
                    .flat_map(|sample| sample.to_le_bytes())
                    .collect(),
            ),
        };
        waiting.at += count;
        waiting.packets.push_back(packet);
        while waiting
            .packets
            .iter()
            .map(|packet| packet.frames)
            .sum::<u64>()
            > KEPT
        {
            let lost = waiting
                .packets
                .pop_front()
                .map_or(0, |packet| packet.frames);
            waiting.dropped += lost;
        }
        drop(waiting);
        self.happened.notify_all();
    }

    pub(super) fn end(&self, ending: Ending) {
        lock(&self.waiting).ended = Some(ending);
        self.happened.notify_all();
    }
}

/// Somebody who listens to a [`Speaker`].
pub(super) struct Listener(pub(super) Arc<Speaker>);

impl SoundSession for Listener {
    fn format(&self) -> Result<SoundFormat, ProviderError> {
        Ok(SoundFormat {
            codec: vocab::sound::PCM_S16LE.to_owned(),
            rate: KEPT,
            channels: 2,
            scope: Some(vocab::sound::SESSION.to_owned()),
        })
    }

    fn read(&self, wait_ms: u64) -> Result<SoundHeard, ProviderError> {
        let end = Instant::now() + Duration::from_millis(wait_ms);
        let mut waiting = lock(&self.0.waiting);
        loop {
            let left = end.saturating_duration_since(Instant::now());
            if !waiting.packets.is_empty() || waiting.ended.is_some() || left.is_zero() {
                return Ok(SoundHeard {
                    packets: std::mem::take(&mut waiting.packets).into(),
                    dropped: std::mem::take(&mut waiting.dropped),
                    format: None,
                    ended: waiting.ended.clone(),
                });
            }
            waiting = self
                .0
                .happened
                .wait_timeout(waiting, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}

/// How many packets wait for a viewer that is slow to ask.
const PACKETS: usize = 8;

#[derive(Debug, Default)]
struct Unseen {
    packets: VecDeque<VideoPacket>,
    dropped: u64,
    /// Packets were left out: the next that is kept has to be a key.
    lost: bool,
    format: VideoFormat,
    changed: bool,
    keys_wanted: u32,
    ended: Option<Ending>,
}

/// The encoder of a fake desktop, for one who watches.
#[derive(Debug)]
pub(super) struct Encoder {
    unseen: Mutex<Unseen>,
    happened: Condvar,
}

impl Encoder {
    pub(super) fn new(format: VideoFormat) -> Self {
        Self {
            unseen: Mutex::new(Unseen {
                format,
                ..Unseen::default()
            }),
            happened: Condvar::new(),
        }
    }

    pub(super) fn show(&self, packet: VideoPacket) {
        let mut unseen = lock(&self.unseen);
        if packet.key {
            unseen.lost = false;
        }
        if unseen.lost {
            unseen.dropped += 1;
            return;
        }
        if unseen.packets.len() == PACKETS {
            unseen.dropped += unseen.packets.len() as u64;
            unseen.packets.clear();
            if !packet.key {
                unseen.lost = true;
                unseen.dropped += 1;
                return;
            }
        }
        unseen.packets.push_back(packet);
        drop(unseen);
        self.happened.notify_all();
    }

    /// What follows is of another format. What waits is let go of.
    pub(super) fn turn(&self, format: VideoFormat) {
        let mut unseen = lock(&self.unseen);
        unseen.dropped += unseen.packets.len() as u64;
        unseen.packets.clear();
        unseen.format = format;
        unseen.changed = true;
        unseen.lost = true;
    }

    pub(super) fn keys_wanted(&self) -> u32 {
        lock(&self.unseen).keys_wanted
    }

    pub(super) fn end(&self, ending: Ending) {
        lock(&self.unseen).ended = Some(ending);
        self.happened.notify_all();
    }
}

/// Somebody who watches the video of an [`Encoder`].
pub(super) struct Viewer(pub(super) Arc<Encoder>);

impl VideoSession for Viewer {
    fn format(&self) -> Result<VideoFormat, ProviderError> {
        Ok(lock(&self.0.unseen).format.clone())
    }

    fn read(&self, wait_ms: u64) -> Result<VideoSeen, ProviderError> {
        let end = Instant::now() + Duration::from_millis(wait_ms);
        let mut unseen = lock(&self.0.unseen);
        loop {
            let left = end.saturating_duration_since(Instant::now());
            if !unseen.packets.is_empty() || unseen.ended.is_some() || left.is_zero() {
                let format = std::mem::take(&mut unseen.changed).then(|| unseen.format.clone());
                return Ok(VideoSeen {
                    packets: std::mem::take(&mut unseen.packets).into(),
                    dropped: std::mem::take(&mut unseen.dropped),
                    format,
                    ended: unseen.ended.clone(),
                });
            }
            unseen = self
                .0
                .happened
                .wait_timeout(unseen, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    fn want_key(&self) -> Result<(), ProviderError> {
        lock(&self.0.unseen).keys_wanted += 1;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slow_listener_is_told_what_it_lost() {
        let speaker = Arc::new(Speaker::default());
        let listener = Listener(Arc::clone(&speaker));
        assert_eq!(listener.read(0).unwrap(), SoundHeard::default());
        let half = vec![[1, -1]; 24_000];
        for _ in 0..3 {
            speaker.play(&half);
        }
        let heard = listener.read(0).unwrap();
        assert_eq!((heard.packets.len(), heard.dropped), (2, 24_000));
        assert_eq!(heard.packets[0].at_us, 500_000);
        assert_eq!(heard.packets[0].data.0[..4], [1, 0, 255, 255]);
        assert_eq!(listener.read(0).unwrap().dropped, 0);
    }

    #[test]
    fn a_slow_viewer_goes_on_at_a_key() {
        let encoder = Arc::new(Encoder::new(VideoFormat::new(vocab::video::H264, 4, 2)));
        let viewer = Viewer(Arc::clone(&encoder));
        let show = |at_us: u64, key: bool| {
            encoder.show(VideoPacket {
                at_us,
                key,
                data: Bytes(vec![0]),
            });
        };
        show(0, true);
        for at in 1..=9 {
            show(at, false);
        }
        assert!(viewer.read(0).unwrap().packets.is_empty());
        show(10, true);
        show(11, false);
        let seen = viewer.read(0).unwrap();
        let kept: Vec<_> = seen
            .packets
            .iter()
            .map(|one| (one.at_us, one.key))
            .collect();
        assert_eq!(kept, [(10, true), (11, false)]);
        assert_eq!(seen.dropped, 0, "it was told with the answer before");
    }
}
