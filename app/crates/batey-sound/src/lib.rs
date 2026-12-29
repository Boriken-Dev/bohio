//! Plays the sound of a remote desktop on this computer.
//!
//! What arrives waits for a moment before it is played, so that a network which delivers unevenly is not heard. The two
//! computers' clocks differ a little: what is played is stretched by as much as keeps that wait the same.

mod mixer;

use std::sync::{Arc, Mutex, PoisonError};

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
