//! Plays the sound of a remote desktop on this computer.
//!
//! What arrives waits for a moment before it is played, so that a network which delivers unevenly is not heard. The two
//! computers' clocks differ a little: what is played is stretched by as much as keeps that wait the same.
//!
//! [`Kept`] is the other way: the caller plays it, and reads about half a second of what has arrived.

mod mixer;

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{BufferSize, ErrorKind, SampleFormat, SizedSample, Stream, StreamConfig};
use ringbuf::HeapRb;
use ringbuf::traits::{Producer, Split};

use crate::mixer::{Frame, Mixer};

/// Something that plays sound.
pub trait Plays {
    /// Plays `samples`: signed, 16 bits, the low byte first, the channels taking turns.
    fn play(&mut self, samples: &[u8]);

    /// Plays nothing for as long as `frames` take.
    fn silence(&mut self, frames: u64);

    /// Why it plays no more, once it does not: the device was unplugged, or another one is to be used.
    fn broken(&self) -> Option<String>;
}

/// This computer's loudspeaker, playing what one desktop sends. It stops when it is dropped.
pub struct Speaker {
    waiting: ringbuf::HeapProd<Frame>,
    channels: usize,
    broken: Arc<Mutex<Option<String>>>,
    _stream: Stream,
}

impl Speaker {
    /// Opens the default loudspeaker for `rate` frames a second of `channels` samples each.
    ///
    /// # Errors
    ///
    /// Why it cannot be used, for a person.
    pub fn open(rate: u32, channels: usize) -> Result<Self, String> {
        if rate == 0 || channels == 0 {
            return Err("the sound has no rate or no channels".to_owned());
        }
        let device = cpal::default_host()
            .default_output_device()
            .ok_or("this computer has nothing to play sound on")?;
        let native = device
            .default_output_config()
            .map_err(|why| why.to_string())?;
        let config = StreamConfig {
            channels: native.channels(),
            sample_rate: native.sample_rate(),
            buffer_size: BufferSize::Default,
        };
        // Two seconds: the mixer keeps far less of it filled.
        let (waiting, ready) = HeapRb::new(rate as usize * 2).split();
        let mixer = Mixer::new(ready, rate, native.sample_rate());
        let broken = Arc::default();
        let stream = match native.sample_format() {
            SampleFormat::F32 => stream::<f32>(&device, config, mixer, &broken),
            SampleFormat::I16 => stream::<i16>(&device, config, mixer, &broken),
            SampleFormat::I32 => stream::<i32>(&device, config, mixer, &broken),
            SampleFormat::U16 => stream::<u16>(&device, config, mixer, &broken),
            other => Err(format!("its samples are of a kind not known here: {other}")),
        }?;
        stream.play().map_err(|why| why.to_string())?;
        Ok(Self {
            waiting,
            channels,
            broken,
            _stream: stream,
        })
    }
}

impl Plays for Speaker {
    fn play(&mut self, samples: &[u8]) {
        let (samples, _) = samples.as_chunks::<2>();
        let frames = samples.chunks_exact(self.channels).map(|frame| {
            let level = |at: usize| f32::from(i16::from_le_bytes(frame[at])) / 32768.0;
            [level(0), level(1.min(self.channels - 1))]
        });
        // What finds no room is lost: that is two seconds, and the mixer skips ahead long before.
        self.waiting.push_iter(frames);
    }

    fn silence(&mut self, frames: u64) {
        let frames = usize::try_from(frames).unwrap_or(usize::MAX);
        self.waiting
            .push_iter(std::iter::repeat_n([0.0; 2], frames));
    }

    fn broken(&self) -> Option<String> {
        self.broken
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

fn stream<T: SizedSample + cpal::FromSample<f32>>(
    device: &cpal::Device,
    config: StreamConfig,
    mut mixer: Mixer,
    broken: &Arc<Mutex<Option<String>>>,
) -> Result<Stream, String> {
    let channels = usize::from(config.channels);
    let broken = Arc::clone(broken);
    device
        .build_output_stream::<T, _, _>(
            config,
            move |out, _| {
                mixer.begin(out.len() / channels.max(1));
                for place in out.chunks_mut(channels.max(1)) {
                    let [left, right] = mixer.next();
                    match place {
                        [only] => *only = T::from_sample((left + right) / 2.0),
                        [first, second, others @ ..] => {
                            *first = T::from_sample(left);
                            *second = T::from_sample(right);
                            others.fill(T::EQUILIBRIUM);
                        }
                        [] => {}
                    }
                }
            },
            move |why| {
                // Late by a little, which is over when it is told.
                if why.kind() != ErrorKind::Xrun {
                    *broken.lock().unwrap_or_else(PoisonError::into_inner) = Some(why.to_string());
                }
            },
            None,
        )
        .map_err(|why| why.to_string())
}

/// How much one [`Kept`] holds, in microseconds: half a second. What is older goes first.
const KEPT_US: u64 = 500_000;

/// How long [`Kept::read`] waits at most when nothing has arrived.
const READ_WAIT: Duration = Duration::from_millis(250);

/// Sound kept until its caller reads it. About half a second stays; the oldest goes first.
pub struct Kept {
    pieces: Mutex<VecDeque<Piece>>,
    arrived: Condvar,
}

impl Default for Kept {
    fn default() -> Self {
        Self::new()
    }
}

/// One rate and channel count, not mixed with another.
struct Piece {
    rate: u32,
    channels: usize,
    samples: Vec<u8>,
}

impl Piece {
    fn frames(&self) -> u64 {
        let frame = self.channels.saturating_mul(2);
        if frame == 0 {
            return 0;
        }
        (self.samples.len() / frame) as u64
    }

    fn us(&self) -> u64 {
        frames_us(self.rate, self.frames())
    }
}

fn frames_us(rate: u32, frames: u64) -> u64 {
    if rate == 0 {
        return 0;
    }
    frames.saturating_mul(1_000_000) / u64::from(rate)
}

/// What one [`Kept::read`] takes. Its samples are one rate and one channel count.
pub struct Heard {
    /// Frames a second.
    pub rate: u32,
    /// Samples in one frame, taking turns.
    pub channels: usize,
    /// Signed, 16 bits, the low byte first. Silence is as many zeros as its frames take.
    pub samples: Vec<u8>,
}

impl Kept {
    /// Empty, until something is played into it.
    #[must_use]
    pub fn new() -> Self {
        Self {
            pieces: Mutex::default(),
            arrived: Condvar::new(),
        }
    }

    /// Plays into `kept` at `rate` frames a second of `channels` samples each.
    ///
    /// # Errors
    ///
    /// When `rate` or `channels` is 0.
    pub fn open(kept: &Arc<Self>, rate: u32, channels: usize) -> Result<Box<dyn Plays>, String> {
        if rate == 0 || channels == 0 {
            return Err("the sound has no rate or no channels".to_owned());
        }
        Ok(Box::new(ForCaller {
            kept: Arc::clone(kept),
            rate,
            channels,
        }))
    }

    /// The oldest of what has arrived, or nothing. Waits up to `wait` when there is none, and at most 250 ms.
    pub fn read(&self, wait: Duration) -> Option<Heard> {
        let wait = wait.min(READ_WAIT);
        let deadline = Instant::now() + wait;
        let mut pieces = lock(&self.pieces);
        loop {
            if let Some(piece) = pieces.pop_front() {
                return Some(Heard {
                    rate: piece.rate,
                    channels: piece.channels,
                    samples: piece.samples,
                });
            }
            let now = Instant::now();
            if now >= deadline {
                return None;
            }
            let (guard, result) = self
                .arrived
                .wait_timeout(pieces, deadline.saturating_duration_since(now))
                .unwrap_or_else(|poison| poison.into_inner());
            pieces = guard;
            if result.timed_out() && pieces.is_empty() {
                return None;
            }
        }
    }

    /// Forgets what has arrived.
    pub fn clear(&self) {
        lock(&self.pieces).clear();
    }

    fn push(&self, rate: u32, channels: usize, samples: &[u8]) {
        if samples.is_empty() || rate == 0 || channels == 0 {
            return;
        }
        let mut pieces = lock(&self.pieces);
        match pieces.back_mut() {
            Some(last) if last.rate == rate && last.channels == channels => {
                last.samples.extend_from_slice(samples);
            }
            _ => pieces.push_back(Piece {
                rate,
                channels,
                samples: samples.to_vec(),
            }),
        }
        trim(&mut pieces);
        drop(pieces);
        self.arrived.notify_all();
    }
}

fn lock(pieces: &Mutex<VecDeque<Piece>>) -> std::sync::MutexGuard<'_, VecDeque<Piece>> {
    pieces.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Drops whole frames from the front until about half a second is left.
fn trim(pieces: &mut VecDeque<Piece>) {
    loop {
        let total = pieces.iter().map(Piece::us).sum::<u64>();
        if total <= KEPT_US {
            return;
        }
        let Some(front) = pieces.front() else {
            return;
        };
        let have = front.frames();
        let rate = front.rate;
        let frame = front.channels.saturating_mul(2);
        if have == 0 || rate == 0 || frame == 0 {
            pieces.pop_front();
            continue;
        }
        let others = total.saturating_sub(frames_us(rate, have));
        if others >= KEPT_US {
            pieces.pop_front();
            continue;
        }
        let room = KEPT_US - others;
        let keep = u64::from(rate).saturating_mul(room) / 1_000_000;
        let drop = have.saturating_sub(keep).max(1).min(have);
        if drop == have {
            pieces.pop_front();
            continue;
        }
        let bytes = (drop as usize).saturating_mul(frame);
        if let Some(front) = pieces.front_mut() {
            let end = bytes.min(front.samples.len());
            front.samples.drain(..end);
        }
    }
}

/// Writes one format into a [`Kept`]. Another format is another of these, on the same kept sound.
struct ForCaller {
    kept: Arc<Kept>,
    rate: u32,
    channels: usize,
}

impl Plays for ForCaller {
    fn play(&mut self, samples: &[u8]) {
        let frame = self.channels.saturating_mul(2);
        if frame == 0 {
            return;
        }
        let whole = samples.len() - samples.len() % frame;
        if whole == 0 {
            return;
        }
        self.kept.push(self.rate, self.channels, &samples[..whole]);
    }

    fn silence(&mut self, frames: u64) {
        let frame = self.channels.saturating_mul(2);
        // A second is more than the half that is kept.
        let frames = frames.min(u64::from(self.rate.max(1)));
        let len = usize::try_from(frames)
            .unwrap_or(usize::MAX)
            .saturating_mul(frame);
        if len == 0 {
            return;
        }
        let zeros = vec![0; len];
        self.kept.push(self.rate, self.channels, &zeros);
    }

    fn broken(&self) -> Option<String> {
        None
    }
}

#[cfg(test)]
mod tests {
    use std::thread;
    use std::time::Duration;

    use super::*;

    fn kept() -> (Arc<Kept>, Box<dyn Plays>) {
        let kept = Arc::new(Kept::new());
        let play = Kept::open(&kept, 1000, 1).expect("opened");
        (kept, play)
    }

    #[test]
    fn samples_and_silence_are_read_in_order() {
        let (kept, mut play) = kept();
        play.play(&[1, 2]);
        play.silence(2);
        play.play(&[3, 4]);
        let heard = kept.read(Duration::ZERO).expect("it arrived");
        assert_eq!(heard.rate, 1000);
        assert_eq!(heard.channels, 1);
        assert_eq!(heard.samples, [1, 2, 0, 0, 0, 0, 3, 4]);
    }

    #[test]
    fn only_about_half_a_second_is_kept() {
        let (kept, mut play) = kept();
        let mut samples = vec![0x11; 600];
        samples.extend(std::iter::repeat_n(0x22, 1000));
        play.play(&samples);
        let heard = kept.read(Duration::ZERO).expect("it arrived");
        assert_eq!(heard.samples.len(), 1000);
        assert!(heard.samples.iter().all(|byte| *byte == 0x22));
    }

    #[test]
    fn a_new_format_is_its_own_answer() {
        let kept = Arc::new(Kept::new());
        let mut first = Kept::open(&kept, 1000, 1).expect("opened");
        first.play(&[1, 2, 3, 4]);
        let mut second = Kept::open(&kept, 2000, 2).expect("opened");
        second.play(&[9, 9, 9, 9, 8, 8, 8, 8]);
        let old = kept.read(Duration::ZERO).expect("the first");
        let new = kept.read(Duration::ZERO).expect("the second");
        assert_eq!(
            (old.rate, old.channels, old.samples),
            (1000, 1, vec![1, 2, 3, 4])
        );
        assert_eq!(
            (new.rate, new.channels, new.samples),
            (2000, 2, vec![9, 9, 9, 9, 8, 8, 8, 8])
        );
    }

    #[test]
    fn a_read_waits_for_what_arrives() {
        let (kept, mut play) = kept();
        let waiting = Arc::clone(&kept);
        let done = thread::spawn(move || waiting.read(Duration::from_millis(250)));
        thread::sleep(Duration::from_millis(30));
        play.play(&[5, 6]);
        let heard = done.join().expect("the read ends").expect("it arrived");
        assert_eq!(heard.samples, [5, 6]);
        assert!(kept.read(Duration::ZERO).is_none());
    }
}
