//! Video made in a test: H.264 whose blocks are plain samples or grey, which every decoder gives back as they were.

use bohio_api::guatiao::Bytes;
use bohio_api::video::{VideoFormat, VideoPacket};
use bohio_api::vocab::video;

/// Bits, the first of a byte at its top.
#[derive(Default)]
struct Bits {
    bytes: Vec<u8>,
    free: u32,
}

impl Bits {
    fn put(&mut self, value: u32, count: u32) {
        for at in (0..count).rev() {
            if self.free == 0 {
                self.bytes.push(0);
                self.free = 8;
            }
            self.free -= 1;
            if value >> at & 1 == 1
                && let Some(last) = self.bytes.last_mut()
            {
                *last |= 1 << self.free;
            }
        }
    }

    /// A number as Exp-Golomb code.
    fn number(&mut self, value: u32) {
        let length = (value + 1).ilog2();
        self.put(0, length);
        self.put(value + 1, length + 1);
    }

    /// Samples as they are, from the next whole byte on.
    fn samples(&mut self, samples: &[u8]) {
        self.free = 0;
        self.bytes.extend(samples);
    }

    /// The unit of `kind` these are, after its start code.
    fn unit(mut self, kind: u8) -> Vec<u8> {
        self.put(1, 1);
        let mut unit = vec![0, 0, 0, 1, kind];
        let mut zeros = 0;
        for byte in self.bytes {
            // What looks like a start code is broken up.
            if zeros == 2 && byte <= 3 {
                unit.push(3);
                zeros = 0;
            }
            zeros = if byte == 0 { zeros + 1 } else { 0 };
            unit.push(byte);
        }
        unit
    }
}

/// The samples of one block of 16 by 16 pixels: how bright it is, and its two parts of colour.
pub type Block = [u8; 3];

/// How a stream of [`picture`]s of `across` by `down` blocks is described.
#[must_use]
pub fn format(across: u32, down: u32) -> VideoFormat {
    let mut format = VideoFormat::new(video::H264, (across * 16).into(), (down * 16).into());
    format.framing = Some(video::ANNEX_B.to_owned());
    format.matrix = Some("bt709".to_owned());
    format.range = Some("limited".to_owned());
    format
}

/// What every second row of blocks of a [`picture`] is.
pub const GREY: Block = [128; 3];

/// Picture `number` of such a stream, which stands alone: `block` says what is in each column and row of blocks. The rows
/// with an odd number are [`GREY`] whatever it says: a driver may drop, in silence, a picture that is larger coded than
/// decoded, as one of nothing but plain samples is.
#[must_use]
pub fn picture(
    number: u32,
    across: u32,
    down: u32,
    block: impl Fn(u32, u32) -> Block,
) -> VideoPacket {
    let mut sequence = Bits::default();
    // The baseline profile that is also the main one, level 4.
    sequence.put(66, 8);
    sequence.put(0b1100_0000, 8);
    sequence.put(40, 8);
    // Set 0, 4 bits for a picture's number, shown in the order they are coded in, one picture to refer to, no gaps.
    for number in [0, 0, 2, 1] {
        sequence.number(number);
    }
    sequence.put(0, 1);
    sequence.number(across - 1);
    sequence.number(down - 1);
    // Whole frames, whole blocks to infer from, nothing cut off, nothing more said.
    sequence.put(0b1100, 4);

    let mut pictures = Bits::default();
    // Set 0 of sequence 0, coded without arithmetic, one group, one reference each, no weights, no change of quality.
    pictures.number(0);
    pictures.number(0);
    pictures.put(0b00, 2);
    for number in [0, 0, 0] {
        pictures.number(number);
    }
    pictures.put(0b000, 3);
    for number in [0, 0, 0] {
        pictures.number(number);
    }
    // Each slice says how its blocks' edges are smoothed.
    pictures.put(0b100, 3);

    let mut data = [sequence.unit(0x67), pictures.unit(0x68)].concat();
    // Each row is a slice of its own, so the grey ones take nothing over from the row above.
    for y in 0..down {
        let mut slice = Bits::default();
        // Its first block, all of blocks that stand alone, by set 0; number 0 among those that begin a sequence.
        slice.number(y * across);
        slice.number(7);
        slice.number(0);
        slice.put(0, 4);
        slice.number(number % 2);
        slice.put(0b00, 2);
        slice.number(0);
        // No edge is smoothed.
        slice.number(1);
        for x in 0..across {
            if y % 2 == 1 {
                // The mean of its neighbours, which is grey where it has none, and nothing beside that.
                slice.number(3);
                slice.number(0);
                slice.number(0);
                slice.put(1, 1);
                continue;
            }
            let [luma, u, v] = block(x, y);
            slice.number(25);
            slice.samples(&[luma; 256]);
            slice.samples(&[u; 64]);
            slice.samples(&[v; 64]);
        }
        data.extend(slice.unit(0x65));
    }
    VideoPacket {
        at_us: u64::from(number) * 33_333,
        key: true,
        data: Bytes(data),
    }
}
