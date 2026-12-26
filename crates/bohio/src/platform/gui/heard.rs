//! What a computer plays, on its way from the system's capture to whoever listens.

#![forbid(unsafe_code)]

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use bohio_api::model::Ending;
use bohio_api::vocab::sound;
use bohio_api::{SoundFormat, SoundHeard, SoundPacket, SoundSession};
use guatiao::library::ProviderError;

/// Frames a second of every capture here; the system converts what a device plays.
pub(super) const RATE: u32 = 48_000;
/// Channels of every capture here: left and right.
pub(super) const CHANNELS: u16 = 2;
/// The bytes of one frame. The macOS capture gives samples and never counts bytes.
#[cfg(any(windows, target_os = "linux", test))]
pub(super) const FRAME: usize = CHANNELS as usize * 2;

/// The sound that waits to be read: a second of it at most.
pub(super) struct Heard {
    waits: Mutex<Waits>,
    came: Condvar,
    begun: Instant,
}

#[derive(Default)]
struct Waits {
    packets: VecDeque<SoundPacket>,
    frames: u64,
    dropped: u64,
    /// Where the last packet ended, in microseconds.
    end_us: u64,
    ended: Option<Ending>,
}

fn long(frames: u64) -> u64 {
    frames * 1_000_000 / u64::from(RATE)
}

impl Heard {
    pub(super) fn new() -> Self {
        Self {
            waits: Mutex::default(),
            came: Condvar::new(),
            begun: Instant::now(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Waits> {
        self.waits.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes a piece that has just been played: whole frames, or nothing for `frames` of silence.
    pub(super) fn give(&self, frames: u64, data: Vec<u8>) {
        let now = u64::try_from(self.begun.elapsed().as_micros()).unwrap_or(u64::MAX);
        self.give_at(now, frames, data);
    }

    fn give_at(&self, now_us: u64, frames: u64, data: Vec<u8>) {
        if frames == 0 {
            return;
        }
        let mut waits = self.lock();
        // Nothing comes while nothing plays, so the clock says where a piece belongs, and never before the last one's end.
        let at_us = now_us.saturating_sub(long(frames)).max(waits.end_us);
        waits.end_us = at_us + long(frames);
        waits.frames += frames;
        waits.packets.push_back(SoundPacket {
            at_us,
            frames,
            data: data.into(),
        });
        while waits.frames > u64::from(RATE) && waits.packets.len() > 1 {
            let lost = waits.packets.pop_front().map_or(0, |lost| lost.frames);
            waits.frames -= lost;
            waits.dropped += lost;
        }
        drop(waits);
        self.came.notify_all();
    }

    /// Says that no more comes.
    #[cfg_attr(
        not(any(test, target_os = "macos")),
        allow(
            dead_code,
            reason = "the other captures find the next output instead of ending"
        )
    )]
    pub(super) fn end(&self, ending: Ending) {
        self.lock().ended.get_or_insert(ending);
        self.came.notify_all();
    }

    fn read(&self, wait: Duration) -> SoundHeard {
        let empty = |waits: &mut Waits| waits.packets.is_empty() && waits.ended.is_none();
        let (mut waits, _) = self
            .came
            .wait_timeout_while(self.lock(), wait, empty)
            .unwrap_or_else(PoisonError::into_inner);
        let mut heard = SoundHeard::default();
        heard.packets = waits.packets.drain(..).collect();
        heard.dropped = std::mem::take(&mut waits.dropped);
        heard.ended.clone_from(&waits.ended);
        waits.frames = 0;
        heard
    }
}

/// Somebody who listens, and the capture that runs for them until this is dropped.
pub(super) struct Listener<C> {
    pub(super) heard: Arc<Heard>,
    pub(super) _capture: C,
}

impl<C: Send + Sync> SoundSession for Listener<C> {
    fn format(&self) -> Result<SoundFormat, ProviderError> {
        Ok(SoundFormat {
            codec: sound::PCM_S16LE.to_owned(),
            rate: RATE.into(),
            channels: CHANNELS.into(),
            scope: Some(sound::COMPUTER.to_owned()),
        })
    }

    fn read(&self, wait_ms: u64) -> Result<SoundHeard, ProviderError> {
        Ok(self.heard.read(Duration::from_millis(wait_ms)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pieces_follow_each_other_and_a_pause_shows_in_the_time() {
        let heard = Heard::new();
        heard.give_at(10_000, 480, vec![1; 480 * FRAME]);
        // Taken a little early: it still begins where the last one ended.
        heard.give_at(19_000, 480, Vec::new());
        heard.give_at(500_000, 480, vec![2; 480 * FRAME]);
        heard.give_at(500_000, 0, Vec::new());
        let read = heard.read(Duration::ZERO);
        let at: Vec<_> = read.packets.iter().map(|packet| packet.at_us).collect();
        assert_eq!(at, [0, 10_000, 490_000]);
        assert!(read.packets[1].data.0.is_empty());
        assert_eq!((read.dropped, read.ended), (0, None));
        assert!(heard.read(Duration::from_millis(1)).packets.is_empty());
    }

    #[test]
    fn a_second_is_kept_and_the_rest_is_counted() {
        let heard = Heard::new();
        for at in 1..=15_u64 {
            heard.give_at(at * 100_000, 4_800, Vec::new());
        }
        let read = heard.read(Duration::ZERO);
        assert_eq!((read.packets.len(), read.dropped), (10, 5 * 4_800));
        assert_eq!(heard.read(Duration::ZERO).dropped, 0);
    }

    #[test]
    fn an_end_wakes_who_waits_and_stays() {
        let heard = Arc::new(Heard::new());
        let ends = Arc::clone(&heard);
        let thread = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            ends.end(Ending::default());
        });
        assert!(heard.read(Duration::from_secs(30)).ended.is_some());
        assert!(heard.read(Duration::from_secs(30)).ended.is_some());
        thread.join().unwrap();
    }
}
