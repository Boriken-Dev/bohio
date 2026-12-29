//! A session against a server that is a list of bytes.

use super::*;
use crate::clipboard::ClipboardItem;
use crate::decode::Encoding;
use crate::event::{Lamps, ResizeAnswer};
use crate::input::{Buttons, Key, Power};
use crate::number::pseudo;
use crate::sound::Sound;

fn desktop() -> Desktop {
    Desktop {
        width: 4,
        height: 2,
        pixel_format: PixelFormat::RGBX,
        name: "test".into(),
    }
}

fn session(options: Options) -> Session {
    let mut session = Session::new(desktop(), options).unwrap();
    let _ = session.take_output();
    session
}

/// The header of a rectangle, and what it holds.
fn rect(place: [u16; 4], encoding: i32, data: &[u8]) -> Vec<u8> {
    let mut bytes: Vec<u8> = place.iter().flat_map(|n| n.to_be_bytes()).collect();
    bytes.extend(encoding.to_be_bytes());
    bytes.extend(data);
    bytes
}

fn update(rects: &[Vec<u8>]) -> Vec<u8> {
    [&[0, 0, 0, rects.len() as u8][..], &rects.concat()].concat()
}

/// Events and answers to `bytes`, which must not depend on how they are cut.
fn told(options: impl Fn() -> Options, bytes: &[u8]) -> (Session, Vec<Event>, Vec<u8>) {
    let run = |piece: usize| {
        let mut session = session(options());
        let mut events = Vec::new();
        let mut output = Vec::new();
        for piece in bytes.chunks(piece) {
            session.receive(piece).unwrap();
            events.extend(core::iter::from_fn(|| session.next_event()));
            output.extend(session.take_output());
        }
        (session, events, output)
    };
    let whole = run(bytes.len());
    for piece in [1, 3] {
        let cut = run(piece);
        assert_eq!((&cut.1, &cut.2), (&whole.1, &whole.2));
        assert_eq!(cut.0.picture(), whole.0.picture());
    }
    whole
}

fn quiet() -> Options {
    Options::new().automatic(false)
}

#[test]
fn a_session_begins_with_what_the_client_wants() {
    let options =
        Options::basic([Encoding::Hextile, Encoding::Raw]).pixel_format(PixelFormat::BGRX);
    let mut session = Session::new(desktop(), options).unwrap();
    let mut expected = vec![
        0, 0, 0, 0, 32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 16, 8, 0, 0, 0, 0,
    ];
    expected.extend([2, 0, 0, 2, 0, 0, 0, 5, 0, 0, 0, 0]);
    expected.extend([3, 0, 0, 0, 0, 0, 0, 4, 0, 2]);
    assert_eq!(session.take_output(), expected);
}

#[test]
fn an_update_is_drawn_and_the_next_one_asked_for() {
    let raw = rect([0, 0, 1, 2], 0, &[1, 2, 3, 0, 4, 5, 6, 0]);
    let copy = rect([3, 0, 1, 2], 1, &[0, 0, 0, 0]);
    let (session, events, output) = told(Options::new, &update(&[raw, copy]));
    let parts = vec![Rect::new(0, 0, 1, 2), Rect::new(3, 0, 1, 2)];
    assert_eq!(events, [Event::Updated(parts)]);
    assert_eq!(session.picture().row(3, 1, 1), [4, 5, 6, 255]);
    assert_eq!(output, [3, 1, 0, 0, 0, 0, 0, 4, 0, 2]);
    assert_eq!(session.tally().get(&1), Some(&1));
}

#[test]
fn a_request_stays_open_until_pixels_come() {
    let named = update(&[rect([0; 4], pseudo::DESKTOP_NAME, b"\0\0\0\x02hi")]);
    let pixel = update(&[rect([0, 0, 1, 1], 0, &[1, 2, 3, 0])]);
    let again: &[u8] = &[3, 1, 0, 0, 0, 0, 0, 4, 0, 2];
    assert_eq!(told(quiet, &named).2, again);
    assert_eq!(told(quiet, &[&*named, &pixel].concat()).2, again);
    assert!(told(quiet, &[&*pixel, &named].concat()).2.is_empty());
}

#[test]
fn an_update_may_end_before_its_count() {
    let fill = rect([0, 0, 4, 2], 7, &[0x80, 9, 9, 9]);
    let mut bytes = update(&[fill, rect([0; 4], pseudo::LAST_RECT, &[])]);
    bytes[2..4].fill(0xff);
    bytes.push(2);
    let (_, events, _) = told(quiet, &bytes);
    let parts = vec![Rect::new(0, 0, 4, 2)];
    assert_eq!(events, [Event::Updated(parts), Event::Bell]);
}

#[test]
fn what_is_not_pixels_leaves_the_pixels_after_it_in_place() {
    let screen = [0, 0, 0, 7, 0, 0, 0, 0, 0, 4, 0, 3, 0, 0, 0, 1];
    let rects = [
        rect([0; 4], pseudo::DESKTOP_NAME, b"\0\0\0\x02hi"),
        rect([0; 4], pseudo::LAMPS, &[0b110]),
        rect([0; 4], pseudo::VMWARE_LAMPS, &[0, 0, 0, 1]),
        rect([0; 4], pseudo::POINTER_MOTION, &[]),
        rect([0; 4], pseudo::KEYCODES, &[]),
        rect([0; 4], pseudo::EXTRA_BUTTONS, &[]),
        rect([0; 4], pseudo::CLIPBOARD_AVAILABLE, &[1]),
        rect([0; 4], pseudo::CURSOR_TWO_COLOURS, &[]),
        rect(
            [0, 0, 1, 1],
            pseudo::CURSOR_TWO_COLOURS,
            &[1, 2, 3, 4, 5, 6, 0x80, 0x80],
        ),
        rect(
            [1, 0, 2, 1],
            pseudo::CURSOR,
            &[1, 2, 3, 0, 4, 5, 6, 0, 0b0100_0000],
        ),
        rect(
            [0, 0, 1, 1],
            pseudo::CURSOR_WITH_ALPHA,
            &[0, 0, 0, 0, 64, 0, 128, 128],
        ),
        rect(
            [0, 0, 4, 3],
            pseudo::EXTENDED_DESKTOP_SIZE,
            &[&[1, 0, 0, 0], &screen[..]].concat(),
        ),
        rect(
            [0, 0, 1, 1],
            pseudo::OPEN_H264,
            &[0, 0, 0, 2, 0, 0, 0, 1, 8, 9],
        ),
        rect([0, 0, 1, 1], 0, &[1, 1, 1, 1]),
    ];
    let (session, events, _) = told(quiet, &update(&rects));
    let cursor = |hot_x, width, pixels: &[u8]| {
        Event::Cursor(crate::Cursor {
            width,
            height: width.min(1),
            hot_x,
            hot_y: 0,
            pixels: pixels.to_vec(),
        })
    };
    let lamps = |bits: u8| Event::Lamps(Lamps::from(bits));
    let screens = vec![Screen {
        id: 7,
        place: Rect::new(0, 0, 4, 3),
        flags: 1,
    }];
    assert_eq!(
        events,
        [
            Event::Name("hi".into()),
            lamps(6),
            lamps(1),
            Event::RelativePointer(true),
            Event::Supports(Feature::Keycodes),
            Event::Supports(Feature::ExtraButtons),
            Event::Clipboard(Clipboard::Available(true)),
            cursor(0, 0, &[]),
            cursor(0, 1, &[3, 2, 1, 255]),
            cursor(1, 2, &[0, 0, 0, 0, 4, 5, 6, 255]),
            cursor(0, 1, &[255, 0, 128, 128]),
            Event::Supports(Feature::Resize),
            Event::Resized {
                width: 4,
                height: 3,
                screens: screens.clone()
            },
            Event::Video(crate::Video {
                rect: Rect::new(0, 0, 1, 1),
                reset: true,
                reset_all: false,
                data: vec![8, 9],
            }),
            Event::Updated(vec![Rect::new(0, 0, 1, 1)]),
        ]
    );
    assert_eq!((session.name(), session.screens()), ("hi", &screens[..]));
    assert_eq!(session.picture().height(), 3);
}

#[test]
fn a_refused_size_changes_nothing() {
    let refused = rect([1, 3, 9, 9], pseudo::EXTENDED_DESKTOP_SIZE, &[0; 4]);
    let (mut session, events, _) = told(quiet, &update(&[refused]));
    let answer = Event::ResizeAnswered(ResizeAnswer::InvalidLayout);
    assert_eq!(events, [Event::Supports(Feature::Resize), answer]);
    assert_eq!(session.picture().width(), 4);

    session.resize(8, 6).unwrap();
    let expected = [
        251, 0, 0, 8, 0, 6, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 8, 0, 6, 0, 0, 0, 0,
    ];
    assert_eq!(session.take_output(), expected);
}

#[test]
fn sound_starts_once_the_server_has_it() {
    let options = || quiet().sound(SoundFormat::default());
    let mut bytes = update(&[rect([0; 4], pseudo::SOUND, &[])]);
    bytes.extend([255, 1, 0, 1]);
    bytes.extend([255, 1, 0, 2, 0, 0, 0, 4, 1, 2, 3, 4]);
    bytes.extend([255, 1, 0, 0]);
    let (mut session, events, output) = told(options, &bytes);
    let expected = [
        Event::Supports(Feature::Sound),
        Event::Sound(Sound::Started),
        Event::Sound(Sound::Samples(vec![1, 2, 3, 4])),
        Event::Sound(Sound::Ended),
    ];
    assert_eq!(events, expected);
    // Signed 16-bit stereo at 48 000, then the start.
    let start = [255, 1, 0, 2, 3, 2, 0, 0, 0xbb, 0x80, 255, 1, 0, 0];
    assert_eq!(output[..14], start);
    session.stop_sound().unwrap();
    assert_eq!(session.take_output(), [255, 1, 0, 1]);

    let mut without = self::session(quiet());
    assert!(matches!(
        without.start_sound(SoundFormat::default()),
        Err(Error::Unsupported(Feature::Sound))
    ));
}

#[test]
fn a_clipboard_of_either_kind_arrives() {
    let plain = b"\x03\0\0\0\0\0\0\x02\xedx";
    let (_, events, _) = told(quiet, plain);
    let text = |text: &str| Clipboard::Arrived(vec![ClipboardItem::Text(text.into())]);
    assert_eq!(events, [Event::Clipboard(text("íx"))]);

    // The server can do everything, and has text and HTML.
    let mut bytes = b"\x03\0\0\0\xff\xff\xff\xfc\x1f\0\0\x05".to_vec();
    bytes.extend(b"\x03\0\0\0\xff\xff\xff\xfc\x08\0\0\x05");
    let (_, events, output) = told(quiet, &bytes);
    let offered = Clipboard::Offered(Formats::TEXT | Formats::HTML);
    let expected = [
        Event::Supports(Feature::ExtendedClipboard),
        Event::Clipboard(offered),
    ];
    assert_eq!(events, expected);
    // What this side can do, with nothing to be sent unasked, and the request for the text.
    let mut expected = b"\x06\0\0\0\xff\xff\xff\xf8\x1f\0\0\x01\0\0\0\0".to_vec();
    expected.extend(b"\x06\0\0\0\xff\xff\xff\xfc\x02\0\0\x01");
    assert_eq!(output, expected);
}

#[test]
fn a_clipboard_too_large_is_skipped() {
    let options = || quiet().clipboard_limit(10);
    let bytes = [b"\x03\0\0\0\0\0\x08\0".as_slice(), &[7; 2048], &[2]].concat();
    let (_, events, _) = told(options, &bytes);
    let too_large = Event::Clipboard(Clipboard::TooLarge(2048));
    assert_eq!(events, [too_large, Event::Bell]);
}

#[test]
fn a_fence_is_answered_with_what_is_known() {
    let bytes = [248, 0, 0, 0, 0xff, 0, 0, 0xff, 2, 8, 9];
    let (_, events, output) = told(quiet, &bytes);
    assert_eq!(events, [Event::Supports(Feature::Fence)]);
    assert_eq!(output, [248, 0, 0, 0, 0, 0, 0, 7, 2, 8, 9]);
}

#[test]
fn updates_may_come_unasked() {
    let options = || Options::new().continuous(true);
    let size = rect([0, 0, 5, 2], pseudo::DESKTOP_SIZE, &[]);
    let bytes = [vec![150], update(&[size])].concat();
    let (_, _, output) = told(options, &bytes);
    let on = |width| [150, 1, 0, 0, 0, 0, 0, width, 0, 2];
    assert_eq!(output, [on(4), on(5)].concat());
}

#[test]
fn power_is_asked_for_only_where_there_is_some() {
    let mut session = session(quiet());
    assert!(session.power(Power::Reset).is_err());
    session.receive(&[250, 0, 1, 1, 250, 0, 1, 0]).unwrap();
    session.power(Power::Reset).unwrap();
    assert_eq!(session.take_output(), [250, 0, 1, 4]);
    let events: Vec<Event> = core::iter::from_fn(|| session.next_event()).collect();
    let expected = [Event::Supports(Feature::Power), Event::PowerRefused];
    assert_eq!(events, expected);
}

#[test]
fn keys_and_buttons_use_what_the_server_has() {
    let mut session = session(quiet());
    let right = Key::new(0xff53).scancode(0xcd);
    let buttons = Buttons::LEFT | Buttons::FORWARD;
    session.key(right, true);
    session.pointer(1, 2, buttons);
    let plain = [&[4, 1, 0, 0, 0, 0, 0xff, 0x53][..], &[5, 1, 0, 1, 0, 2]].concat();
    assert_eq!(session.take_output(), plain);

    let rects = [
        rect([0; 4], pseudo::KEYCODES, &[]),
        rect([0; 4], pseudo::EXTRA_BUTTONS, &[]),
    ];
    session.receive(&update(&rects)).unwrap();
    let _ = session.take_output();
    session.key(right, true);
    session.key(Key::new(0x61), false);
    session.pointer(1, 2, buttons);
    session.pointer(1, 2, Buttons::BACK);
    session.move_pointer(-1, 1, Buttons::NONE);
    let expected = [
        &[255, 0, 0, 1, 0, 0, 0xff, 0x53, 0, 0, 0, 0xcd][..],
        &[4, 0, 0, 0, 0, 0, 0, 0x61],
        &[5, 0x81, 0, 1, 0, 2, 2],
        &[5, 0x80, 0, 1, 0, 2, 1],
        &[5, 0, 0x7f, 0xfe, 0x80, 0],
    ];
    assert_eq!(session.take_output(), expected.concat());
}

#[test]
fn indexed_pixels_take_the_colours_that_were_set() {
    let format = PixelFormat {
        bits_per_pixel: 8,
        depth: 8,
        true_colour: false,
        ..PixelFormat::BGRX
    };
    let colours = [1, 0, 0, 5, 0, 1, 255, 0, 128, 0, 0, 0];
    let bytes = [&colours[..], &update(&[rect([0, 0, 1, 1], 0, &[5])])].concat();
    let (session, _, _) = told(|| quiet().pixel_format(format), &bytes);
    assert_eq!(session.picture().row(0, 0, 1), [0, 128, 255, 255]);
}

/// Reads message 90, and draws rectangles of encoding -9000 in one colour.
#[derive(Debug)]
struct Other;

impl Extension for Other {
    fn name(&self) -> &'static str {
        "other"
    }

    fn encodings(&self) -> Vec<i32> {
        vec![-9000]
    }

    fn has_message(&self, number: u8) -> bool {
        number == 90
    }

    fn message(
        &mut self,
        _: u8,
        input: &mut Reader<'_>,
        exchange: &mut Exchange<'_>,
    ) -> Result<(), Stop> {
        // Told and sent before the last read, so that a short message would do both twice.
        exchange.emit(vec![input.u8()?]);
        exchange.send(b"again");
        exchange.emit(vec![input.u8()?]);
        Ok(())
    }

    fn rectangle(
        &mut self,
        _: i32,
        rect: Rect,
        input: &mut Reader<'_>,
        exchange: &mut Exchange<'_>,
    ) -> Result<(), Stop> {
        let colour = input.array()?;
        exchange.draw(rect).fill(rect, colour);
        Ok(())
    }
}

#[test]
fn an_extension_reads_what_is_not_built_in() {
    let options = || quiet().extension(Other);
    assert!(options().numbers().contains(&-9000));
    let drawn = rect([1, 1, 1, 1], -9000, &[1, 2, 3, 4]);
    let bytes = [&[90, 7, 8][..], &update(&[drawn])].concat();
    let (session, events, output) = told(options, &bytes);
    let emitted = |byte| Event::Extension {
        name: "other",
        data: vec![byte],
    };
    let updated = Event::Updated(vec![Rect::new(1, 1, 1, 1)]);
    assert_eq!(events, [emitted(7), emitted(8), updated]);
    assert_eq!(output, b"again");
    assert_eq!(session.picture().row(1, 1, 1), [1, 2, 3, 4]);
}

#[test]
fn what_nobody_knows_ends_the_session() {
    let mut session = session(quiet());
    assert!(matches!(
        session.receive(&[90]),
        Err(Error::UnknownMessage(90))
    ));
    assert!(matches!(session.receive(&[2]), Err(Error::Ended)));

    let mut session = self::session(quiet());
    let unknown = update(&[rect([0; 4], -9000, &[])]);
    assert!(matches!(
        session.receive(&unknown),
        Err(Error::UnknownEncoding(-9000))
    ));

    let mut session = self::session(quiet().max_pixels(100));
    let large = update(&[rect([0, 0, 11, 10], pseudo::DESKTOP_SIZE, &[])]);
    assert!(matches!(
        session.receive(&large),
        Err(Error::TooLarge { size: 110, .. })
    ));
}

#[test]
fn no_bytes_make_a_session_panic() {
    let numbers = [0, 1, 2, 3, 150, 248, 250, 255];
    let encodings = Options::new()
        .sound(SoundFormat::default())
        .video(true)
        .relative_pointer(true)
        .numbers();
    let mut state = 1_u64;
    let mut noise = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 24) as usize
    };
    for _ in 0..4000 {
        let mut session = session(Options::new().max_pixels(10_000));
        for _ in 0..8 {
            let mut bytes = vec![numbers[noise() % numbers.len()]];
            if bytes[0] == 0 {
                let place = [0; 4].map(|_: u16| (noise() % 40) as u16);
                let encoding = encodings[noise() % encodings.len()];
                bytes = update(&[rect(place, encoding, &[])]);
            }
            let mask = if noise() % 2 == 0 { 3 } else { 255 };
            bytes.extend((0..noise() % 60).map(|_| noise() as u8 & mask));
            if session.receive(&bytes).is_err() {
                break;
            }
        }
    }
}
