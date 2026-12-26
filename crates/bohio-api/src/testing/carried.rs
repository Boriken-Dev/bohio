// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What a fake desktop has beside its picture: a clipboard and sound.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use guatiao::Bytes;
use guatiao::library::ProviderError;

use super::lock;
use crate::clipboard::{ClipboardFormat, ClipboardFormats, ClipboardItem};
use crate::model::Ending;
use crate::sound::{SoundFormat, SoundHeard, SoundPacket, SoundSession};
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
}
