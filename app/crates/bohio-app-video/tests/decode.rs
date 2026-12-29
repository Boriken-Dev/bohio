//! Video through the decoders of this computer.

use std::time::Duration;

use bohio_api::video::VideoFormat;
use bohio_app_video::testing::{Block, GREY, format, picture};
use bohio_app_video::{Decoders, Decodes, Own, Picture};

const WAIT: Duration = Duration::from_secs(20);

/// White, black, a red, and the grey of the rows between.
const COLOURS: [(Block, [u8; 3]); 4] = [
    ([235, 128, 128], [255, 255, 255]),
    ([16, 128, 128], [0, 0, 0]),
    ([63, 102, 240], [255, 0, 0]),
    (GREY, [130; 3]),
];

fn at(x: u32, y: u32, number: u32) -> usize {
    if y % 2 == 1 {
        return 3;
    }
    ((x + y + number) % 3) as usize
}

/// Whether this computer decodes H.264; else says that nothing was tried.
fn decodes(own: &Own) -> bool {
    let codecs = own.codecs();
    println!("decoded here: {codecs:?}");
    let known = codecs.iter().any(|codec| codec == "h264");
    if !known {
        println!("NOT TRIED: nothing here decodes h264");
    }
    known
}

fn next(decoder: &mut dyn Decodes) -> Picture {
    let picture = decoder.newest(WAIT).expect("it decodes");
    picture.expect("a picture in time")
}

fn colour(picture: &Picture, x: u32, y: u32) -> [u8; 3] {
    let from = (y as usize * picture.width as usize + x as usize) * 4;
    let pixel = &picture.bgra[from..from + 4];
    assert_eq!(pixel[3], 255);
    [pixel[2], pixel[1], pixel[0]]
}

fn near(one: [u8; 3], other: [u8; 3]) -> bool {
    one.iter().zip(other).all(|(a, b)| a.abs_diff(b) <= 4)
}

/// Decodes three pictures of `across` by `down` blocks one after the other.
fn come_out(own: &Own, across: u32, down: u32) {
    let mut decoder = own.open(&format(across, down)).expect("it opens");
    for number in 0..3 {
        let packet = picture(number, across, down, |x, y| COLOURS[at(x, y, number)].0);
        decoder.give(packet).expect("it is taken");
        let shown = next(&mut *decoder);
        assert_eq!((shown.width, shown.height), (across * 16, down * 16));
        for (x, y) in (0..across).flat_map(|x| (0..down).map(move |y| (x, y))) {
            let expected = COLOURS[at(x, y, number)].1;
            let got = colour(&shown, x * 16 + 8, y * 16 + 8);
            assert!(near(got, expected), "{number} {x} {y}: {got:?}");
        }
    }
}

#[test]
fn every_picture_comes_out_as_it_was() {
    let own = Own::default();
    if decodes(&own) {
        come_out(&own, 40, 30);
        // Drivers refuse one as small as this, which the system decodes by itself.
        come_out(&own, 4, 4);
    }
}

#[test]
fn a_turned_picture_is_put_upright() {
    let own = Own::default();
    if !decodes(&own) {
        return;
    }
    let mut turned = format(40, 30);
    turned.rotation = Some(90);
    let mut decoder = own.open(&turned).expect("it opens");
    let packet = picture(0, 40, 30, |x, y| COLOURS[usize::from((x, y) != (0, 0))].0);
    decoder.give(packet).expect("it is taken");
    let shown = next(&mut *decoder);
    assert_eq!((shown.width, shown.height), (480, 640));
    // What was at the top on the left is at the top on the right.
    assert!(near(colour(&shown, 472, 8), [255; 3]));
    assert!(near(colour(&shown, 24, 8), [0; 3]));
}

#[test]
fn only_the_newest_picture_is_given() {
    let own = Own::default();
    if !decodes(&own) {
        return;
    }
    let mut decoder = own.open(&format(40, 30)).expect("it opens");
    for number in 0..30 {
        let packet = picture(number, 40, 30, |x, y| COLOURS[at(x, y, number)].0);
        decoder.give(packet).expect("it is taken");
    }
    let mut shown = next(&mut *decoder);
    let mut given = 1;
    // The last one is told by nothing coming after it.
    while let Some(newer) = decoder.newest(Duration::from_secs(1)).expect("it decodes") {
        shown = newer;
        given += 1;
    }
    assert!(given <= 30);
    let got = colour(&shown, 8, 8);
    assert!(near(got, COLOURS[at(0, 0, 29)].1), "{got:?}");
    println!("{given} of 30 were shown");
}

#[test]
fn what_cannot_be_decoded_says_why() {
    let own = Own::default();
    let Err(why) = own.open(&VideoFormat::new("theora", 640, 480)) else {
        panic!("it opens");
    };
    assert!(why.contains("theora"), "{why}");
}
