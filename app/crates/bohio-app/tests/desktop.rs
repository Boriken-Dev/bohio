//! The desktop of a real node.

mod common;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bohio::gui::{Changes, Pointer};
use bohio::policy::Permission;
use bohio_api::{ClipboardItem, Notice};
use bohio_app::Error;
use bohio_app::model::{Area, Clip, Ending};
use bohio_proto::gui::{InputEvent, KeyAction, Rect};

use common::*;

#[test]
fn it_shows_its_pixels_and_what_changes() {
    let screen = Arc::new(Painted::default());
    let node = TestNode::showing(&screen);
    let app = App::new();
    node.admit(&app, ALL);
    let mut opened = app.opened(&node, desktop(None));
    assert!(opened.heard.controls && opened.heard.clipboard);
    assert_eq!(opened.session.write(b"x"), Err(Error::NotNow));
    opened.shows(&screen, "0", WIDE, HIGH);

    opened.heard.changed.clear();
    let square = Rect::new(70, 5, 6, 6);
    screen.painted.lock().unwrap().push((square, [200, 3, 9]));
    opened.until("the square is told", |heard| {
        heard.changed.iter().any(|area| {
            area.x <= 70 && area.y <= 5 && area.x + area.width >= 76 && area.y + area.height >= 11
        })
    });
    opened.shows(&screen, "0", WIDE, HIGH);
    let whole = Area {
        x: 0,
        y: 0,
        width: WIDE,
        height: HIGH,
    };
    assert!(
        !opened.heard.changed.contains(&whole),
        "a small change is not the whole picture"
    );
    let outside = Area { x: 1, ..whole };
    let mut pixels = vec![0; (WIDE * HIGH * 4) as usize];
    let read = opened
        .session
        .read_picture(outside, WIDE as usize * 4, &mut pixels);
    assert!(matches!(read, Err(Error::BadRequest(_))), "{read:?}");
}

#[test]
fn what_is_done_here_is_done_there_in_order() {
    let screen = Arc::new(Painted::default());
    let node = TestNode::showing(&screen);
    let app = App::new();
    node.admit(&app, ALL);
    let mut opened = app.opened(&node, desktop(None));
    opened.shows(&screen, "0", WIDE, HIGH);
    let session = Arc::clone(&opened.session);
    for buttons in [0b1, 0, 1 << 4, 0, 0b100, 0] {
        session.pointer(12, 34, buttons).unwrap();
    }
    for (keysym, down) in [(0xffe3, true), (0x76, true), (0x76, false)] {
        session.key(keysym, 0, down).unwrap();
    }
    session.set_clipboard(Clip::of_text("pasted")).unwrap();
    screen.wait_for("the input arrives", |done| done.len() == 9);
    let kinds: Vec<String> = screen
        .done
        .lock()
        .unwrap()
        .iter()
        .map(|event| match event {
            InputEvent::Move { x, y, .. } => format!("move {x},{y}"),
            InputEvent::Button { button, action, .. } => format!("{button:?} {action:?}"),
            InputEvent::Scroll { dx, dy, .. } => format!("scroll {dx},{dy}"),
            InputEvent::Key { key, action } => format!("{key} {action:?}"),
            other => format!("{other:?}"),
        })
        .collect();
    assert_eq!(
        kinds,
        [
            "move 12,34",
            "Left Press",
            "Left Release",
            "scroll 0,1",
            "Right Press",
            "Right Release",
            "control Press",
            "v Press",
            "v Release",
        ]
    );
    let until = Instant::now() + WAIT;
    while *screen.clipboard.lock().unwrap() != "pasted" {
        assert!(Instant::now() < until, "the clipboard never arrived");
        std::thread::sleep(Duration::from_millis(10));
    }
    "copied there ñ".clone_into(&mut screen.clipboard.lock().unwrap());
    opened.listen(Duration::from_millis(200));
    assert!(opened.heard.copied.is_empty(), "nobody asked for it");
    session.ask_clipboard().unwrap();
    opened.until("what was copied there comes", |heard| {
        heard.copied == [Clip::of_text("copied there ñ")]
    });

    // Control is still down, and the end lets it go.
    session.end();
    screen.wait_for("control is let go", |done| {
        matches!(
            done.last(),
            Some(InputEvent::Key { key, action: KeyAction::Release }) if key == "control"
        )
    });
    assert_eq!(opened.ended(), (Ending::Closed, String::new()));
}

#[test]
fn a_clipboard_goes_in_every_format_both_ways() {
    let screen = Arc::new(Painted {
        clips: Some(Mutex::default()),
        ..Painted::default()
    });
    let node = TestNode::showing(&screen);
    let app = App::new();
    node.admit(&app, ALL);
    let mut opened = app.opened(&node, desktop(None));
    opened.shows(&screen, "0", WIDE, HIGH);
    let clip = Clip {
        html: Some("<b>hi</b>".to_owned()),
        picture: Some(vec![7; 300_000].into()),
        ..Clip::of_text("hi")
    };
    opened.session.set_clipboard(clip.clone()).unwrap();
    opened.session.ask_clipboard().unwrap();
    opened.until("it comes back whole", |heard| {
        heard.copied == [clip.clone()]
    });

    let rtf = ClipboardItem::new("text/rtf", b"{}".to_vec());
    *screen.clips.as_ref().unwrap().lock().unwrap() = vec![rtf];
    opened.session.ask_clipboard().unwrap();
    opened.until("one with nothing for this side is empty", |heard| {
        heard.copied.get(1) == Some(&Clip::default())
    });
}

#[test]
fn one_that_may_only_be_seen_says_so_and_takes_nothing() {
    let screen = Arc::new(Painted::default());
    let node = TestNode::showing(&screen);
    let app = App::new();
    node.admit(&app, [Permission::GuiView]);
    let mut opened = app.opened(&node, desktop(None));
    opened.shows(&screen, "0", WIDE, HIGH);
    assert!(!opened.heard.controls && !opened.heard.clipboard);
    let session = Arc::clone(&opened.session);
    assert_eq!(session.key(0x76, 0, true), Err(Error::NotAllowed));
    assert_eq!(session.pointer(1, 1, 1), Err(Error::NotAllowed));
    assert_eq!(
        session.set_clipboard(Clip::of_text("mine")),
        Err(Error::NotAllowed)
    );
    assert_eq!(session.ask_clipboard(), Err(Error::NotAllowed));
    opened.heard.changed.clear();
    session.refresh().unwrap();
    opened.until("the whole picture comes again", |heard| {
        let covered: u32 = heard
            .changed
            .iter()
            .map(|area| area.width * area.height)
            .sum();
        covered >= WIDE * HIGH
    });
    assert_eq!(*screen.done.lock().unwrap(), []);
    assert_eq!(*screen.clipboard.lock().unwrap(), "");
}

#[test]
fn a_key_the_node_has_no_name_for_is_told_once() {
    let screen = Arc::new(Painted::default());
    let node = TestNode::showing(&screen);
    let app = App::new();
    node.admit(&app, ALL);
    let mut opened = app.opened(&node, desktop(None));
    for _ in 0..3 {
        opened.session.key(0xfe03, 0, true).unwrap();
    }
    opened.session.key(0x76, 0, true).unwrap();
    screen.wait_for("the key after it arrives", |done| done.len() == 1);
    opened.until("it is told", |heard| !heard.notices.is_empty());
    assert_eq!(
        opened.heard.notices,
        ["the node has no key for keysym 0xfe03"]
    );
}

#[test]
fn another_display_is_shown_by_its_id() {
    let screen = Arc::new(Painted::default());
    let node = TestNode::showing(&screen);
    let app = App::new();
    node.admit(&app, ALL);
    let mut opened = app.opened(&node, desktop(Some("side")));
    opened.shows(&screen, "side", WIDE / 2, HIGH / 2);
    opened.session.pointer(3, 4, 0).unwrap();
    screen.wait_for("the pointer moves there", |done| {
        matches!(done, [InputEvent::Move { display: Some(id), x: 3, y: 4 }] if id.0 == "side")
    });
    opened.session.end();
    opened.ended();
    assert_eq!(
        app.refused(&node, desktop(Some("9"))),
        (
            Ending::Failed,
            "the machine has no display \"9\"; it has 0, side".to_owned()
        )
    );
}

#[test]
fn one_that_is_not_allowed_names_what_to_allow() {
    let node = TestNode::showing(&Arc::default());
    let app = App::new();
    for allowed in [Permission::Shell, Permission::GuiInput] {
        node.admit(&app, [allowed]);
        let (ending, words) = app.refused(&node, desktop(None));
        assert_eq!(ending, Ending::Refused);
        assert!(
            words.ends_with("--add --allow gui.view,gui.input,gui.clipboard"),
            "{words}"
        );
    }
}

#[test]
fn a_node_that_goes_away_ends_it() {
    let screen = Arc::new(Painted::default());
    let mut node = TestNode::showing(&screen);
    let app = App::new();
    node.admit(&app, ALL);
    let mut opened = app.opened(&node, desktop(None));
    opened.shows(&screen, "0", WIDE, HIGH);
    node.end();
    let (ending, words) = opened.ended();
    assert!(
        matches!(ending, Ending::Lost | Ending::ByNode),
        "{ending:?}"
    );
    assert_ne!(words, "");
}

#[test]
fn what_happens_beside_its_picture_is_told_and_it_gets_another_size() {
    let screen = Arc::new(Painted {
        news: Some(Mutex::default()),
        ..Painted::default()
    });
    let node = TestNode::showing(&screen);
    let app = App::new();
    node.admit(&app, ALL);
    let mut opened = app.opened(&node, desktop(None));
    assert!(opened.heard.resizes);
    opened.shows(&screen, "0", WIDE, HIGH);
    assert!(opened.heard.pointer.is_none(), "nobody knows how it looks");

    let rgba: Vec<u8> = (0..24).collect();
    *screen.pointer.lock().unwrap() = Some(Pointer {
        width: 3,
        height: 2,
        hot: (1, 0),
        rgba: rgba.clone(),
    });
    let mut happened = Changes::default();
    (happened.pointer, happened.clipboard, happened.bell) = (true, true, true);
    happened.notices = vec![Notice {
        severity: "warning".to_owned(),
        code: "not_encrypted".to_owned(),
        text: "anybody can\u{7} read this".to_owned(),
    }];
    *screen.news.as_ref().unwrap().lock().unwrap() = happened;
    opened.until("it is told", |heard| !heard.notices.is_empty());
    let heard = &opened.heard;
    assert_eq!(heard.notices, ["anybody can read this"]);
    assert_eq!((heard.bells, heard.clipboard_changes), (1, 1));
    assert_eq!(heard.pointer, Some(((3, 2), (1, 0), rgba)));

    opened.session.resize_screen(120, 80).expect("taken");
    opened.heard.changed.clear();
    opened.session.refresh().expect("taken");
    opened.until("the whole picture comes again", |heard| {
        heard
            .changed
            .iter()
            .any(|area| (area.width, area.height) == (WIDE, HIGH))
    });
    let sizes = screen.sizes.lock().unwrap();
    assert_eq!(sizes.len(), 1);
    assert_eq!((sizes[0].0.0.as_str(), sizes[0].1), ("0", (120, 80)));
}

#[test]
fn its_sound_is_played_where_it_is_allowed() {
    let screen = Arc::new(Painted {
        tune: Some(vec![1, 2, 3, 4]),
        ..Painted::default()
    });
    let node = TestNode::showing(&screen);
    let app = App::new();
    node.admit(&app, ALL);
    let opened = app.opened(&node, desktop(None));
    assert!(!opened.heard.sound, "it is not allowed");
    drop(opened);

    let listener = App::new();
    node.admit(&listener, [Permission::GuiView, Permission::GuiSound]);
    let mut opened = listener.opened(&node, desktop(None));
    opened.until("it says that it has sound", |heard| heard.sound);
    assert!(listener.played.lock().unwrap().is_empty());
    for _ in 0..2 {
        listener.played.lock().unwrap().clear();
        opened.heard.playing.clear();
        opened.session.play_sound(true).unwrap();
        opened.until("it plays", |heard| heard.playing == [true]);
        let until = Instant::now() + WAIT;
        while *listener.played.lock().unwrap() != [1, 2, 3, 4] {
            assert!(Instant::now() < until, "nothing was played");
            std::thread::sleep(Duration::from_millis(5));
        }
        opened.session.play_sound(false).unwrap();
        opened.until("it is quiet", |heard| heard.playing == [true, false]);
    }
}

/// What `session` reads, runs of one rate and channel count joined, until two reads find nothing.
fn gathered(session: &bohio_app::Session) -> Vec<(u32, u32, Vec<u8>)> {
    let mut pieces: Vec<(u32, u32, Vec<u8>)> = Vec::new();
    let until = Instant::now() + WAIT;
    let mut quiet = 0u8;
    while Instant::now() < until {
        let sound = session.sound(250).expect("the sound is read");
        if sound.samples.0.is_empty() {
            if pieces.is_empty() {
                continue;
            }
            quiet += 1;
            if quiet >= 2 {
                break;
            }
            continue;
        }
        quiet = 0;
        let samples = sound.samples.0;
        match pieces.last_mut() {
            Some((rate, channels, held)) if *rate == sound.rate && *channels == sound.channels => {
                held.extend(samples);
            }
            _ => pieces.push((sound.rate, sound.channels, samples)),
        }
    }
    pieces
}

fn caller(feed: SoundFeed) -> (TestNode, App) {
    let screen = Arc::new(Painted {
        feed: Some(feed),
        ..Painted::default()
    });
    let node = TestNode::showing(&screen);
    let app = App::calling();
    node.admit(&app, [Permission::GuiView, Permission::GuiSound]);
    (node, app)
}

fn playing<'a>(app: &'a App, node: &TestNode) -> Opened<'a> {
    let mut opened = app.opened(node, desktop(None));
    opened.session.play_sound(true).unwrap();
    opened.until("it plays", |heard| heard.playing == [true]);
    opened
}

#[test]
fn sound_is_read_in_order_silence_included() {
    let feed = SoundFeed::at(1000, 1)
        .then(SoundStep::Samples(vec![1, 2]))
        .then(SoundStep::Quiet(2))
        .then(SoundStep::Samples(vec![3, 4]));
    let (node, app) = caller(feed);
    let opened = playing(&app, &node);
    assert_eq!(
        gathered(&opened.session),
        [(1000, 1, vec![1, 2, 0, 0, 0, 0, 3, 4])]
    );
}

#[test]
fn sound_keeps_about_half_a_second() {
    let mut samples = vec![0x11; 600];
    samples.extend(std::iter::repeat_n(0x22, 1000));
    let feed = SoundFeed::at(1000, 1).then(SoundStep::Samples(samples));
    let (node, app) = caller(feed);
    let opened = playing(&app, &node);
    let pieces = gathered(&opened.session);
    assert_eq!(pieces.len(), 1);
    assert_eq!(pieces[0].0, 1000);
    assert_eq!(pieces[0].1, 1);
    assert_eq!(pieces[0].2.len(), 1000);
    assert!(pieces[0].2.iter().all(|byte| *byte == 0x22));
}

#[test]
fn a_change_of_format_is_not_mixed() {
    let feed = SoundFeed::at(1000, 1)
        .then(SoundStep::Samples(vec![1, 2, 3, 4]))
        .then(SoundStep::Format(2000, 2))
        .then(SoundStep::Samples(vec![9, 9, 9, 9, 8, 8, 8, 8]));
    let (node, app) = caller(feed);
    let opened = playing(&app, &node);
    assert_eq!(
        gathered(&opened.session),
        [
            (1000, 1, vec![1, 2, 3, 4]),
            (2000, 2, vec![9, 9, 9, 9, 8, 8, 8, 8]),
        ]
    );
}

#[test]
fn a_core_that_plays_itself_refuses_to_give_the_sound() {
    let screen = Arc::new(Painted {
        tune: Some(vec![1, 2, 3, 4]),
        ..Painted::default()
    });
    let node = TestNode::showing(&screen);
    let app = App::new();
    node.admit(&app, [Permission::GuiView, Permission::GuiSound]);
    let opened = app.opened(&node, desktop(None));
    assert_eq!(opened.session.sound(0), Err(Error::Unsupported));
}

#[test]
fn its_video_is_shown_in_place_of_its_pictures_until_it_fails() {
    let film = Film::default();
    let screen = Arc::new(Painted {
        film: Some(film.clone()),
        ..Painted::default()
    });
    let node = TestNode::showing(&screen);
    let app = App::new();
    node.admit(&app, ALL);
    let mut opened = app.opened(&node, desktop(None));
    // Nothing came of the video yet.
    opened.shows(&screen, "0", WIDE, HIGH);

    let (wide, high) = (WIDE / 2, HIGH / 2);
    film.show(wide as u8, high as u8, [10, 20, 30]);
    opened.until("the video is shown", |heard| heard.size == (wide, high));
    let shown = opened.picture(wide, high);
    assert!(shown.chunks(4).all(|pixel| pixel == [30, 20, 10, 255]));
    // It is half as large as the display, where the pointer goes.
    opened.session.pointer(10, 20, 0).unwrap();
    screen.wait_for("the pointer moves", |done| {
        done.iter()
            .any(|event| matches!(event, InputEvent::Move { x, y, .. } if (*x, *y) == (20, 40)))
    });

    film.send(b"no".to_vec());
    opened.until("its pictures are back", |heard| heard.size == (WIDE, HIGH));
    opened.until("it says why", |heard| {
        heard.notices.iter().any(|words| words.contains("torn"))
    });
    opened.shows(&screen, "0", WIDE, HIGH);
}
