//! What is played next, out of what has arrived.

use ringbuf::HeapCons;
use ringbuf::traits::{Consumer, Observer};

/// A sample for the left and one for the right.
pub(crate) type Frame = [f32; 2];

/// How much of a second waits before it is played: 80 ms.
const WAIT: f64 = 0.08;
/// How much faster or slower it is played at most to keep that so, which nobody hears.
const STRETCH: f64 = 0.005;

pub(crate) struct Mixer {
    ready: HeapCons<Frame>,
    /// How many frames of the desktop's go into one of the device's.
    ratio: f64,
    /// How many frames are to wait.
    target: usize,
    /// Enough has arrived to play.
    playing: bool,
    step: f64,
    /// The two frames that what is played lies between, and how far it is from the first.
    between: [Frame; 2],
    along: f64,
}

impl Mixer {
    /// Plays what comes out of `ready` at `rate` frames a second on a device that takes `device` a second.
    pub(crate) fn new(ready: HeapCons<Frame>, rate: u32, device: u32) -> Self {
        let ratio = f64::from(rate) / f64::from(device.max(1));
        Self {
            ready,
            ratio,
            target: (f64::from(rate) * WAIT) as usize,
            playing: false,
            step: ratio,
            between: [[0.0; 2]; 2],
            along: 0.0,
        }
    }

    /// Prepares for `frames` frames of the device.
    pub(crate) fn begin(&mut self, frames: usize) {
        let needed = (frames as f64 * self.ratio) as usize;
        // A device that takes much at once needs that much more waiting.
        let target = self.target.max(needed * 2);
        let there = self.ready.occupied_len();
        if there >= target {
            self.playing = true;
        }
        if there > target * 3 {
            // It fell behind: what is old is left out.
            self.ready.skip(there - target);
        }
        let there = self.ready.occupied_len() as f64;
        let off = ((there - target as f64) / target.max(1) as f64).clamp(-1.0, 1.0);
        self.step = self.ratio * (1.0 + off * STRETCH);
    }

    /// The next frame for the device; silence while too little has arrived.
    pub(crate) fn next(&mut self) -> Frame {
        self.along += self.step;
        while self.along >= 1.0 {
            self.along -= 1.0;
            let next = if self.playing {
                self.ready.try_pop()
            } else {
                None
            };
            self.playing &= next.is_some();
            self.between = [self.between[1], next.unwrap_or_default()];
        }
        let [from, to] = self.between;
        let along = self.along as f32;
        [0, 1].map(|side| from[side] + (to[side] - from[side]) * along)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ringbuf::traits::{Producer, Split};
    use ringbuf::{HeapProd, HeapRb};

    fn mixer(rate: u32, device: u32) -> (HeapProd<Frame>, Mixer) {
        let (into, out) = HeapRb::new(rate as usize * 2).split();
        (into, Mixer::new(out, rate, device))
    }

    fn played(mixer: &mut Mixer, frames: usize) -> Vec<Frame> {
        mixer.begin(frames);
        (0..frames).map(|_| mixer.next()).collect()
    }

    #[test]
    fn it_waits_until_enough_is_there_and_again_after_it_ran_dry() {
        let (mut into, mut mixer) = mixer(1000, 1000);
        into.push_iter([[0.5, -0.5]; 79].into_iter());
        assert!(
            played(&mut mixer, 10)
                .iter()
                .all(|frame| *frame == [0.0; 2])
        );
        into.push_iter([[0.5, -0.5]; 1].into_iter());
        let heard = played(&mut mixer, 40);
        assert_eq!(heard[10], [0.5, -0.5]);
        // The rest is played, then there is silence until enough is there again.
        played(&mut mixer, 60);
        into.push_iter([[0.5, -0.5]; 20].into_iter());
        assert!(
            played(&mut mixer, 10)
                .iter()
                .all(|frame| *frame == [0.0; 2])
        );
    }

    #[test]
    fn another_rate_of_the_device_keeps_the_pitch() {
        let (mut into, mut mixer) = mixer(48_000, 44_100);
        // 480 waves a second.
        let wave = |at: usize| ((at as f32) * std::f32::consts::TAU / 100.0).sin();
        into.push_iter((0..48_000).map(|at| [wave(at); 2]));
        // It is more than is wanted at once: what is old is left out, and 80 ms are played.
        let heard = played(&mut mixer, 3000);
        let rises = heard
            .windows(2)
            .filter(|pair| pair[0][0] < 0.0 && pair[1][0] >= 0.0)
            .count();
        let expected = 3000.0 / 44_100.0 * 480.0;
        assert!(
            (rises as f64 - expected).abs() <= 1.5,
            "{rises} of {expected}"
        );
    }

    #[test]
    fn a_clock_that_is_faster_does_not_fill_it_up() {
        let (mut into, mut mixer) = mixer(48_000, 48_000);
        // The desktop's clock is a thousandth faster, for five minutes.
        for round in 0..30_000 {
            let extra = usize::from(round % 2 == 0);
            into.push_iter(
                [[0.1; 2]; 480]
                    .into_iter()
                    .chain([[0.1; 2]; 1].into_iter().take(extra)),
            );
            played(&mut mixer, 480);
        }
        let waiting = mixer.ready.occupied_len() as f64 / 48_000.0;
        assert!((0.06..0.14).contains(&waiting), "{waiting} s wait");
    }
}
