//! The sound of a virtual machine. Its server sends it only while somebody listens.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use bohio_api::guatiao::Bytes;
use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::model::Ending;
use bohio_api::sound::{SoundFormat, SoundHeard, SoundPacket, SoundSession};
use bohio_api::{unavailable, vocab};
use coqui_vnc::{Feature, SoundFormat as Wire};

use crate::far::{Hand, Shared};
use crate::session::lock;

/// Frames a second.
const RATE: u32 = 48_000;
/// The bytes of a frame: a sample of the left and one of the right.
const FRAME: usize = 4;
/// How many frames are kept for a listener that is slow to ask: a second of them.
const KEPT: u64 = RATE as u64;

/// What the server is asked for.
pub(crate) fn format() -> Wire {
    Wire {
        rate: RATE,
        ..Wire::default()
    }
}

fn micros(frames: u64) -> u64 {
    frames * 1_000_000 / u64::from(RATE)
}

/// What one listener was not given yet.
struct Waiting {
    packets: VecDeque<SoundPacket>,
    frames: u64,
    dropped: u64,
    /// When the next frame begins that follows without a gap.
    next: u64,
    ended: Option<Ending>,
}

struct Ear {
    since: Instant,
    waiting: Mutex<Waiting>,
    happened: Condvar,
}

impl Ear {
    fn new() -> Self {
        Self {
            since: Instant::now(),
            waiting: Mutex::new(Waiting {
                packets: VecDeque::new(),
                frames: 0,
                dropped: 0,
                next: 0,
                ended: None,
            }),
            happened: Condvar::new(),
        }
    }

    fn hear(&self, samples: &[u8]) {
        let frames = (samples.len() / FRAME) as u64;
        if frames == 0 {
            return;
        }
        let now = u64::try_from(self.since.elapsed().as_micros()).unwrap_or(u64::MAX);
        let mut waiting = lock(&self.waiting);
        // A silent machine sends nothing, so what comes after a while begins later than what came before has ended.
        let at_us = waiting.next.max(now.saturating_sub(micros(frames)));
        waiting.next = at_us + micros(frames);
        waiting.frames += frames;
        waiting.packets.push_back(SoundPacket {
            at_us,
            frames,
            data: Bytes(samples[..samples.len() / FRAME * FRAME].to_vec()),
        });
        while waiting.frames > KEPT
            && let Some(lost) = waiting.packets.pop_front()
        {
            waiting.frames -= lost.frames;
            waiting.dropped += lost.frames;
        }
        drop(waiting);
        self.happened.notify_all();
    }

    fn end(&self, ending: &Ending) {
        lock(&self.waiting).ended = Some(ending.clone());
        self.happened.notify_all();
    }
}

/// Everybody who listens to one machine.
#[derive(Default)]
pub(crate) struct Ears(Mutex<Vec<Arc<Ear>>>);

impl Ears {
    pub(crate) fn hear(&self, samples: &[u8]) {
        for ear in lock(&self.0).iter() {
            ear.hear(samples);
        }
    }

    /// The server has said that it can send sound, and begins at once unless nobody listens.
    pub(crate) fn hush(&self, hand: &Hand) {
        let ears = lock(&self.0);
        if ears.is_empty() {
            let _ = hand.act(|desktop| desktop.stop_sound());
        }
    }

    pub(crate) fn end(&self, ending: &Ending) {
        for ear in lock(&self.0).iter() {
            ear.end(ending);
        }
    }
}

/// Whether the machine at the other end has sound.
pub(crate) fn has(hand: &Hand) -> bool {
    hand.act(|desktop| desktop.supports(Feature::Sound))
}

/// Somebody who listens until they are let go of.
struct Listener {
    ear: Arc<Ear>,
    shared: Arc<Shared>,
    hand: Hand,
}

pub(crate) fn listen(
    shared: &Arc<Shared>,
    hand: &Hand,
) -> Result<Object<dyn SoundSession>, ProviderError> {
    if !has(hand) {
        return Err(ProviderError::unsupported("this machine sends no sound"));
    }
    let ear = Arc::new(Ear::new());
    let mut ears = lock(&shared.ears.0);
    if ears.is_empty() {
        hand.act(|desktop| desktop.start_sound(format()))
            .map_err(|why| ProviderError::unsupported(&why.to_string()))?;
    }
    ears.push(Arc::clone(&ear));
    drop(ears);
    // The end may have come before this one was among those who are told.
    if let Some(ending) = &lock(&shared.screen).ended {
        let text = ending.text.as_deref();
        return Err(unavailable(text.unwrap_or("the connection is over")));
    }
    let listener = Listener {
        ear,
        shared: Arc::clone(shared),
        hand: hand.clone(),
    };
    Ok(listener.into_object())
}

impl Drop for Listener {
    fn drop(&mut self) {
        let mut ears = lock(&self.shared.ears.0);
        ears.retain(|ear| !Arc::ptr_eq(ear, &self.ear));
        if ears.is_empty() {
            let _ = self.hand.act(|desktop| desktop.stop_sound());
        }
    }
}

impl SoundSession for Listener {
    fn format(&self) -> Result<SoundFormat, ProviderError> {
        Ok(SoundFormat {
            codec: vocab::sound::PCM_S16LE.to_owned(),
            rate: RATE.into(),
            channels: 2,
            scope: Some(vocab::sound::COMPUTER.to_owned()),
        })
    }

    fn read(&self, wait_ms: u64) -> Result<SoundHeard, ProviderError> {
        let nothing = |waiting: &mut Waiting| waiting.packets.is_empty() && waiting.ended.is_none();
        let (mut waiting, _) = self
            .ear
            .happened
            .wait_timeout_while(
                lock(&self.ear.waiting),
                Duration::from_millis(wait_ms),
                nothing,
            )
            .unwrap_or_else(PoisonError::into_inner);
        waiting.frames = 0;
        let mut heard = SoundHeard::default();
        heard.packets = waiting.packets.drain(..).collect();
        heard.dropped = std::mem::take(&mut waiting.dropped);
        heard.ended.clone_from(&waiting.ended);
        Ok(heard)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_slow_listener_misses_is_counted_and_the_time_goes_on() {
        let ear = Ear::new();
        for _ in 0..5 {
            ear.hear(&vec![1; RATE as usize / 4 * FRAME + 3]);
        }
        let waiting = lock(&ear.waiting);
        assert_eq!((waiting.frames, waiting.dropped), (KEPT, KEPT / 4));
        let times: Vec<u64> = waiting.packets.iter().map(|packet| packet.at_us).collect();
        assert!(
            times.windows(2).all(|pair| pair[1] - pair[0] >= 250_000),
            "{times:?}"
        );
        assert_eq!(waiting.packets[0].data.0.len(), RATE as usize);
    }
}
