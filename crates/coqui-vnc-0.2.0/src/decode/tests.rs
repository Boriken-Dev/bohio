//! Frames another encoder wrote, whole and in pieces, and bytes nobody should send.

use super::*;
use crate::golden::hex;
use crate::pixel::{ColourMap, PixelFormat};

/// Draws `data` as one rectangle that fills the picture, `piece` bytes arriving at a time.
fn draw(
    decoders: &mut Decoders,
    encoding: Encoding,
    data: &[u8],
    (width, height): (u16, u16),
    piece: usize,
) -> Result<Picture, Stop> {
    let map = ColourMap::default();
    let forms = Forms::new(&PixelFormat::RGBX, &map);
    let rect = Rect::new(0, 0, width, height);
    let mut target = Picture::new(width, height);
    let mut progress = Progress::from(encoding);
    let (mut start, mut arrived) = (0, piece.min(data.len()));
    loop {
        let mut input = Reader::new(&data[start..arrived]);
        match decoders.step(&mut progress, &mut input, rect, &forms, &mut target) {
            Ok(complete) => {
                start += input.taken();
                if complete {
                    assert_eq!(start, data.len(), "{encoding:?} left bytes over");
                    return Ok(target);
                }
            }
            Err(Stop::Short(needed)) if start + needed <= data.len() => {
                assert!(
                    start + needed > arrived,
                    "{encoding:?} asked for what it had"
                );
                arrived = (arrived + piece).min(data.len());
            }
            Err(stop) => return Err(stop),
        }
    }
}

/// The frame as red, green, blue and alpha, and its encoded forms.
macro_rules! frames {
    ($($name:literal, $size:expr;)*) => {
        [$((
            $size,
            hex(include_str!(concat!("../../tests/golden_fixtures/", $name, ".rgba.hex"))),
            [
                (Encoding::Raw, hex(include_str!(concat!("../../tests/golden_fixtures/", $name, ".raw.hex")))),
                (Encoding::Rre, hex(include_str!(concat!("../../tests/golden_fixtures/", $name, ".rre.hex")))),
                (Encoding::Tight, hex(include_str!(concat!("../../tests/golden_fixtures/", $name, ".tight.hex")))),
                (Encoding::Zrle, hex(include_str!(concat!("../../tests/golden_fixtures/", $name, ".zrle.hex")))),
            ],
        )),*]
    };
}

#[test]
fn frames_of_another_encoder_are_drawn_exactly() {
    for (size, original, encoded) in frames! {
        "frame_64x64", (64, 64);
        "frame_100x75", (100, 75);
    } {
        let expected: Vec<u8> = original
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|pixel| [pixel[2], pixel[1], pixel[0], 255])
            .collect();
        for (encoding, data) in encoded {
            for piece in [data.len(), 1021, 7] {
                let picture = draw(&mut Decoders::default(), encoding, &data, size, piece).unwrap();
                assert!(picture.pixels() == expected, "{encoding:?} of {size:?}");
            }
        }
    }
}

#[test]
fn hextile_carries_its_colours() {
    let [red, green] = [[255, 0, 0, 0], [0, 255, 0, 0]];
    let data = [
        // Red, with a green foreground and one rectangle of two by one at (1, 0).
        &[2 | 4 | 8][..],
        &red,
        &green,
        &[1, 0x10, 0x10],
        // The next tile, one pixel wide, keeps both colours; its rectangle reaches out of it.
        &[8, 1, 0x01, 0xff],
    ]
    .concat();
    for piece in [1, 100] {
        let picture = draw(
            &mut Decoders::default(),
            Encoding::Hextile,
            &data,
            (17, 2),
            piece,
        )
        .unwrap();
        let greens: Vec<usize> = picture
            .pixels()
            .as_chunks::<4>()
            .0
            .iter()
            .enumerate()
            .filter(|(_, pixel)| pixel[1] == 255)
            .map(|(index, _)| index)
            .collect();
        assert_eq!(greens, [1, 2, 33]);
    }
}

#[test]
fn corre_uses_short_numbers() {
    let data = [0, 0, 0, 1, 1, 0, 0, 0, 2, 0, 0, 0, 1, 0, 1, 1];
    let picture = draw(
        &mut Decoders::default(),
        Encoding::CoRre,
        &data,
        (2, 1),
        data.len(),
    );
    assert_eq!(picture.unwrap().pixels(), [0, 0, 1, 255, 0, 0, 2, 255]);
}

#[test]
fn an_impossible_size_is_refused_before_it_arrives() {
    for encoding in [Encoding::Zrle, Encoding::Zlib] {
        let drawn = draw(
            &mut Decoders::default(),
            encoding,
            &[0xff, 0xff, 0xff, 0xff, 0],
            (4, 4),
            5,
        );
        assert!(matches!(drawn, Err(Stop::Failed(Error::TooLarge { .. }))));
    }
}

/// A small generator, so that a failure can be repeated from its seed.
fn noise(seed: u64) -> impl Iterator<Item = u8> {
    let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    core::iter::repeat_with(move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 24) as u8
    })
}

#[test]
fn no_bytes_make_a_decoder_panic() {
    for encoding in Encoding::ALL {
        for seed in 0..400 {
            let mut decoders = Decoders::default();
            let mut data: Vec<u8> = noise(seed).take(300).collect();
            if seed % 2 == 0 {
                // Small first bytes reach further: they are plausible kinds, counts and lengths.
                data[..8].iter_mut().for_each(|byte| *byte &= 3);
            }
            let _ = draw_some(&mut decoders, encoding, &data);
        }
    }
}

#[test]
fn a_damaged_frame_does_not_make_a_decoder_panic() {
    for (size, _, encoded) in frames! { "frame_64x64", (64, 64); } {
        for (encoding, data) in encoded {
            for seed in 0..60 {
                let mut data = data.clone();
                let mut noise = noise(seed);
                for _ in 0..4 {
                    let place = [noise.next(), noise.next(), noise.next()].map(Option::unwrap);
                    let place = u32::from_be_bytes([0, place[0], place[1], place[2]]) as usize;
                    let place = place % data.len();
                    data[place] ^= noise.next().unwrap() | 1;
                }
                let _ = draw_sized(&mut Decoders::default(), encoding, &data, size);
            }
        }
    }
}

fn draw_some(decoders: &mut Decoders, encoding: Encoding, data: &[u8]) -> Result<(), Stop> {
    draw_sized(decoders, encoding, data, (40, 20))
}

fn draw_sized(
    decoders: &mut Decoders,
    encoding: Encoding,
    data: &[u8],
    (width, height): (u16, u16),
) -> Result<(), Stop> {
    let map = ColourMap::default();
    let forms = Forms::new(&PixelFormat::BGRX, &map);
    let mut target = Picture::new(width, height);
    let rect = Rect::new(3, 2, width, height);
    let mut progress = Progress::from(encoding);
    let mut start = 0;
    loop {
        let mut input = Reader::new(&data[start..]);
        if decoders.step(&mut progress, &mut input, rect, &forms, &mut target)? {
            return Ok(());
        }
        start += input.taken();
    }
}
