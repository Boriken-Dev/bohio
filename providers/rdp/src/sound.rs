//! The sound of the far session (MS-RDPEA): 16-bit stereo PCM, over the static channel or the dynamic one, whichever
//! the server takes.

use std::borrow::Cow;
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use bohio_api::guatiao::Bytes;
use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::model::Ending;
use bohio_api::sound::{SoundFormat, SoundHeard, SoundPacket, SoundSession};
use bohio_api::vocab;
use ironrdp_rdpsnd::client::RdpsndClientHandler;
use ironrdp_rdpsnd::pdu::{AudioFormat, PitchPdu, VolumePdu, WaveFormat};

/// The rates that are offered, the one a listener gets before the server has chosen first.
const RATES: [u32; 3] = [44_100, 48_000, 22_050];

/// The bytes of a frame: a sample of the left and one of the right.
const FRAME: usize = 4;

/// The longest block of sound that is taken: five seconds at the highest rate.
const BLOCK: usize = 48_000 * FRAME * 5;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn pcm(rate: u32) -> AudioFormat {
    AudioFormat {
        format: WaveFormat::PCM,
        n_channels: 2,
        n_samples_per_sec: rate,
        n_avg_bytes_per_sec: rate * 4,
        n_block_align: 4,
        bits_per_sample: 16,
        data: None,
    }
}

/// `samples` at `from` frames a second, as `to` frames a second: each frame is the nearest of those there are.
fn at_rate(samples: &[u8], from: u32, to: u32) -> Cow<'_, [u8]> {
    let samples = &samples[..samples.len() / FRAME * FRAME];
    if from == to {
        return Cow::Borrowed(samples);
    }
    let there = (samples.len() / FRAME) as u64;
    let wanted = there * u64::from(to) / u64::from(from);
    let frame = |at: u64| {
        let from_frame = usize::try_from(at * u64::from(from) / u64::from(to)).unwrap_or(0);
        &samples[from_frame * FRAME..][..FRAME]
    };
    Cow::Owned((0..wanted).flat_map(frame).copied().collect())
}

/// What one listener was not given yet.
#[derive(Default)]
struct Waiting {
    packets: VecDeque<SoundPacket>,
    frames: u64,
    dropped: u64,
    /// When the next frame begins that follows without a gap.
    next: u64,
    ended: Option<Ending>,
}

struct Ear {
    rate: u32,
    since: Instant,
    waiting: Mutex<Waiting>,
    happened: Condvar,
}

impl Ear {
    fn new(rate: u32) -> Self {
        Self {
            rate,
            since: Instant::now(),
            waiting: Mutex::default(),
            happened: Condvar::new(),
        }
    }

    fn micros(&self, frames: u64) -> u64 {
        frames * 1_000_000 / u64::from(self.rate)
    }

    fn hear(&self, samples: &[u8], rate: u32) {
        let samples = at_rate(samples, rate, self.rate);
        let frames = (samples.len() / FRAME) as u64;
        if frames == 0 {
            return;
        }
        let now = u64::try_from(self.since.elapsed().as_micros()).unwrap_or(u64::MAX);
        let mut waiting = lock(&self.waiting);
        // A silent machine sends nothing, so what comes after a while begins later than what came before has ended.
        let at_us = waiting.next.max(now.saturating_sub(self.micros(frames)));
        waiting.next = at_us + self.micros(frames);
        waiting.frames += frames;
        waiting.packets.push_back(SoundPacket {
            at_us,
            frames,
            data: Bytes(samples.into_owned()),
        });
        // A second is kept for a listener that is slow to ask.
        while waiting.frames > u64::from(self.rate)
            && let Some(lost) = waiting.packets.pop_front()
        {
            waiting.frames -= lost.frames;
            waiting.dropped += lost.frames;
        }
        drop(waiting);
        self.happened.notify_all();
    }
}

#[derive(Default)]
struct Heard {
    ears: Vec<Arc<Ear>>,
    /// The rate the server last sent at.
    rate: Option<u32>,
    /// Whether the server and this client have a format in common, once the server has said what it has.
    agreed: Option<bool>,
    ended: Option<Ending>,
}

/// Everybody who listens to one session.
#[derive(Default, Clone)]
pub(crate) struct Ears(Arc<Mutex<Heard>>);

impl Ears {
    fn hear(&self, samples: &[u8], rate: u32) {
        let mut heard = lock(&self.0);
        heard.rate = Some(rate);
        for ear in &heard.ears {
            ear.hear(samples, rate);
        }
    }

    pub(crate) fn agreed(&self) -> Option<bool> {
        lock(&self.0).agreed
    }

    pub(crate) fn end(&self, ending: &Ending) {
        let mut heard = lock(&self.0);
        heard.ended = Some(ending.clone());
        for ear in &heard.ears {
            lock(&ear.waiting).ended = Some(ending.clone());
            ear.happened.notify_all();
        }
    }

    pub(crate) fn listen(&self) -> Object<dyn SoundSession> {
        let mut heard = lock(&self.0);
        let ear = Arc::new(Ear::new(heard.rate.unwrap_or(RATES[0])));
        lock(&ear.waiting).ended.clone_from(&heard.ended);
        heard.ears.push(Arc::clone(&ear));
        Listener {
            ear,
            ears: self.clone(),
        }
        .into_object()
    }
}

/// What the channel does with what it receives.
#[derive(Debug)]
pub(crate) struct Handler {
    formats: Vec<AudioFormat>,
    ears: Ears,
}

impl std::fmt::Debug for Ears {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ears").finish_non_exhaustive()
    }
}

impl Handler {
    pub(crate) fn new(ears: Ears) -> Self {
        Self {
            formats: RATES.into_iter().map(pcm).collect(),
            ears,
        }
    }
}

impl RdpsndClientHandler for Handler {
    fn get_formats(&self) -> &[AudioFormat] {
        &self.formats
    }

    fn choose_formats(&self, server: &[AudioFormat]) -> Vec<AudioFormat> {
        let offered = |mine: &&AudioFormat| {
            server
                .iter()
                .any(|theirs| mine.matches_for_negotiation(theirs))
        };
        let common: Vec<AudioFormat> = self.formats.iter().filter(offered).cloned().collect();
        lock(&self.ears.0).agreed = Some(!common.is_empty());
        common
    }

    fn wave(&mut self, format: &AudioFormat, _: u32, data: Cow<'_, [u8]>) {
        let rate = format.n_samples_per_sec;
        if *format == pcm(rate) && RATES.contains(&rate) && data.len() <= BLOCK {
            self.ears.hear(&data, rate);
        }
    }

    fn set_volume(&mut self, _: VolumePdu) {}

    fn set_pitch(&mut self, _: PitchPdu) {}

    fn close(&mut self) {}
}

/// Somebody who listens until they are let go of.
struct Listener {
    ear: Arc<Ear>,
    ears: Ears,
}

impl Drop for Listener {
    fn drop(&mut self) {
        lock(&self.ears.0)
            .ears
            .retain(|ear| !Arc::ptr_eq(ear, &self.ear));
    }
}

impl SoundSession for Listener {
    fn format(&self) -> Result<SoundFormat, ProviderError> {
        Ok(SoundFormat {
            codec: vocab::sound::PCM_S16LE.to_owned(),
            rate: self.ear.rate.into(),
            channels: 2,
            scope: Some(vocab::sound::SESSION.to_owned()),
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
        let ear = Ear::new(48_000);
        for _ in 0..5 {
            ear.hear(&vec![1; 12_000 * FRAME + 3], 48_000);
        }
        let waiting = lock(&ear.waiting);
        assert_eq!((waiting.frames, waiting.dropped), (48_000, 12_000));
        let times: Vec<u64> = waiting.packets.iter().map(|packet| packet.at_us).collect();
        assert!(
            times.windows(2).all(|pair| pair[1] - pair[0] >= 250_000),
            "{times:?}"
        );
    }

    #[test]
    fn another_rate_is_heard_at_the_listeners_own() {
        let frames: Vec<u8> = (0..4u8).flat_map(|n| [n; FRAME]).collect();
        let doubled = at_rate(&frames, 22_050, 44_100);
        let firsts: Vec<u8> = doubled.iter().step_by(FRAME).copied().collect();
        assert_eq!(firsts, [0, 0, 1, 1, 2, 2, 3, 3]);
        let halved = at_rate(&frames, 44_100, 22_050);
        assert_eq!(&*halved, [0, 0, 0, 0, 2, 2, 2, 2]);
        assert_eq!(&*at_rate(&frames[..7], 44_100, 44_100), &frames[..4]);
    }

    #[test]
    fn only_formats_both_sides_have_are_offered() {
        let ears = Ears::default();
        let handler = Handler::new(ears.clone());
        assert_eq!(ears.agreed(), None);
        let chosen = handler.choose_formats(&[pcm(48_000), pcm(8_000)]);
        assert_eq!(chosen, [pcm(48_000)]);
        assert_eq!(ears.agreed(), Some(true));
        assert!(handler.choose_formats(&[pcm(8_000)]).is_empty());
        assert_eq!(ears.agreed(), Some(false));
    }
}
