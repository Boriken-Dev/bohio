// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The contract suite: what every provider of a kind passes, written once beside the kind.
//!
//! Each function takes a source (an `Instance<dyn K>` or any implementation, as `&dyn K`) and panics with a message
//! naming what the source got wrong. They check what `describe` says against what the source does, that a call
//! comes back in the time it was given, and that nothing panics on an argument that is wrong but possible. A
//! provider's own tests call them over an endpoint the test starts.

mod exec;

use std::time::{Duration, Instant};

use guatiao::Status;
use guatiao::library::{Object, ProviderError};

pub use self::exec::exec;
use crate::ask::{Asker, Nobody};
use crate::clipboard::ClipboardItem;
use crate::desktop::{DesktopSession, DesktopSource};
use crate::discovery::{DiscoverySource, SearchWanted};
use crate::media::MediaSource;
use crate::model::{
    FrameHeader, InputModel, LineModel, ProgramSpec, SourceInfo, StateModel, TerminalOpen,
};
use crate::power::PowerSource;
use crate::sound::SoundWanted;
use crate::terminal::{Terminal, TerminalSource};
use crate::video::VideoWanted;
use crate::vocab;

/// What the suite waits, takes and bounds, as parameters rather than constants.
#[derive(Debug, Clone, Copy)]
pub struct ContractSettings {
    /// How long past the time it was given a call may take before the suite calls it late.
    pub slack: Duration,
    /// The wait a `read` is given.
    pub read_wait: Duration,
    /// How many slacks an exec program may run before the suite calls it endless.
    pub exec_slacks: u32,
    /// The most listing reads the suite makes of one directory before it calls the listing endless.
    pub listing_reads: usize,
    /// The maximum the suite asks of each listing read.
    pub listing_page: u64,
    /// What the suite types at an available terminal: real bytes, which the terminal takes whole.
    pub terminal_input: &'static [u8],
    /// Output the terminal must produce (as the answer to `terminal_input` or by itself) within
    /// `terminal_output_wait`; `None` checks that a read answers, not what it answers.
    pub terminal_output: Option<&'static [u8]>,
    /// How long the suite waits for `terminal_output`.
    pub terminal_output_wait: Duration,
    /// How long a search that does not watch may take to come to its end.
    pub search_wait: Duration,
    /// The power actions the suite may take of a source that offers them. Taking one acts on the system, so the
    /// default takes none and a real host is never powered off; a source over a test system names them all.
    pub power_actions: &'static [&'static str],
}

impl Default for ContractSettings {
    fn default() -> Self {
        Self {
            slack: Duration::from_secs(2),
            read_wait: Duration::from_millis(100),
            exec_slacks: 5,
            listing_reads: 100_000,
            listing_page: 16,
            terminal_input: b"echo bohio\n",
            terminal_output: None,
            terminal_output_wait: Duration::from_secs(10),
            search_wait: Duration::from_secs(30),
            power_actions: &[],
        }
    }
}

fn offered(info: &SourceInfo, word: &str) -> bool {
    info.offers.iter().any(|offered| offered == word)
}

fn status_of(error: &ProviderError) -> Status {
    error.status
}

fn describe_of(
    what: &str,
    first: Result<SourceInfo, ProviderError>,
    again: Result<SourceInfo, ProviderError>,
) -> SourceInfo {
    let info = first.unwrap_or_else(|error| panic!("{what}: describe failed: {error:?}"));
    assert!(
        !info.provider.is_empty(),
        "{what}: describe names no provider"
    );
    assert_eq!(
        info.available,
        info.reason.is_none(),
        "{what}: an unavailable source says why and an available one does not (available {}, reason {:?})",
        info.available,
        info.reason
    );
    let again = again.unwrap_or_else(|error| panic!("{what}: describe twice failed: {error:?}"));
    assert_eq!(
        info.provider, again.provider,
        "{what}: describe changes its provider"
    );
    for word in &info.offers {
        assert!(
            !info.lacks.contains(word),
            "{what}: describe both offers and lacks `{word}`"
        );
    }
    info
}

/// The suite of the terminal kind. `open` is what the suite opens the terminal with (a console source refuses a
/// program, so the caller says which request is meaningful). A source that is not available is checked for
/// saying so and for refusing to open, nothing more.
///
/// # Panics
///
/// With a message naming what the source got wrong.
pub fn terminal(source: &dyn TerminalSource, open: TerminalOpen, settings: &ContractSettings) {
    let info = describe_of("terminal", source.describe(), source.describe());
    if !info.available {
        assert!(
            source.open(open).is_err(),
            "terminal: an unavailable source opened a terminal"
        );
        return;
    }
    let terminal = source
        .open(open)
        .unwrap_or_else(|error| panic!("terminal: open failed: {error:?}"));

    // A read returns within the wait plus the slack, with a count, a timeout (0) or the end (-1).
    let mut buffer = [0_u8; 256];
    let started = Instant::now();
    let read = terminal
        .read(
            &mut buffer,
            u64::try_from(settings.read_wait.as_millis()).unwrap_or(u64::MAX),
        )
        .unwrap_or_else(|error| panic!("terminal: read failed: {error:?}"));
    assert!(
        started.elapsed() <= settings.read_wait + settings.slack,
        "terminal: a read of {:?} took {:?}",
        settings.read_wait,
        started.elapsed()
    );
    assert!(read >= -1, "terminal: read answered {read}");
    assert!(
        usize::try_from(read).map_or(true, |count| count <= buffer.len()),
        "terminal: read answered more than the buffer holds"
    );
    let mut seen = buffer[..usize::try_from(read).unwrap_or(0)].to_vec();
    // An empty buffer is not a reason to panic.
    let _ = terminal.read(&mut [], 0);

    // Writing nothing is allowed; real bytes are taken whole, or refused as `unsupported` when `write` is lacked.
    assert_eq!(
        terminal.write(&[]).unwrap_or(0),
        0,
        "terminal: an empty write took bytes"
    );
    let typed = terminal.write(settings.terminal_input);
    if info.lacks(vocab::terminal::WRITE) {
        assert_eq!(
            typed.as_ref().err().map(status_of),
            Some(Status::GUATIAO_ERR_UNSUPPORTED),
            "terminal: lacks `write` and does not answer unsupported: {typed:?}"
        );
    } else {
        let taken = typed.unwrap_or_else(|error| panic!("terminal: write failed: {error:?}"));
        assert_eq!(
            taken,
            settings.terminal_input.len() as u64,
            "terminal: a write of {} bytes took {taken}",
            settings.terminal_input.len()
        );
    }

    // The output the terminal is to print arrives within the wait.
    if let Some(want) = settings.terminal_output {
        let end = Instant::now() + settings.terminal_output_wait;
        let wait = u64::try_from(settings.read_wait.as_millis()).unwrap_or(u64::MAX);
        while !seen.windows(want.len().max(1)).any(|window| window == want) && Instant::now() < end
        {
            let count = terminal
                .read(&mut buffer, wait)
                .unwrap_or_else(|error| panic!("terminal: read failed: {error:?}"));
            if count < 0 {
                break;
            }
            seen.extend_from_slice(&buffer[..usize::try_from(count).unwrap_or(0)]);
        }
        assert!(
            seen.windows(want.len().max(1)).any(|window| window == want),
            "terminal: the output {:?} never arrived, read {:?}",
            String::from_utf8_lossy(want),
            String::from_utf8_lossy(&seen)
        );
    }

    // What `describe` says it lacks, the terminal refuses as `unsupported`; what it offers, it does.
    let resize = terminal.resize(80, 24);
    let signal = terminal.signal("interrupt");
    if info.lacks(vocab::terminal::RESIZE) {
        assert_eq!(
            resize.as_ref().err().map(status_of),
            Some(Status::GUATIAO_ERR_UNSUPPORTED),
            "terminal: lacks `resize` and does not answer unsupported: {resize:?}"
        );
    } else if offered(&info, vocab::terminal::RESIZE) {
        assert!(
            resize.is_ok(),
            "terminal: offers `resize` and fails it: {resize:?}"
        );
    }
    if info.lacks(vocab::terminal::SIGNALS) {
        assert_eq!(
            signal.as_ref().err().map(status_of),
            Some(Status::GUATIAO_ERR_UNSUPPORTED),
            "terminal: lacks `signals` and does not answer unsupported: {signal:?}"
        );
    } else if offered(&info, vocab::terminal::SIGNALS) {
        let delivery = signal
            .unwrap_or_else(|error| panic!("terminal: offers `signals` and fails it: {error:?}"));
        assert!(
            delivery.delivered,
            "terminal: offers `signals` and did not deliver `interrupt`: {delivery:?}"
        );
    }
    terminal_line(&terminal, &info);
    // A size no terminal has, and a signal no one knows, are refused or ignored, never a panic.
    let _ = terminal.resize(0, 0);
    let _ = terminal.signal("no-such-signal");

    let ending = terminal.ending();
    assert!(
        matches!(ending, Ok(None)),
        "terminal: it goes on and says it is over: {ending:?}"
    );
    let exit = terminal.exit();
    assert!(exit.is_ok(), "terminal: exit failed: {exit:?}");
    if info.lacks(vocab::terminal::EXIT_STATUS)
        && let Ok(Some(exit)) = exit
    {
        assert!(
            exit.code.is_none(),
            "terminal: lacks `exit_status` and reports a code"
        );
    }
    let _ = terminal.kill();

    // A source that starts no program refuses a request that names one.
    if info.lacks(vocab::terminal::PROGRAMS) {
        let request = TerminalOpen {
            program: Some(ProgramSpec {
                argv: vec!["bohio-contract-no-such-program".to_owned()],
                ..ProgramSpec::default()
            }),
            ..TerminalOpen::default()
        };
        let answer = source.open(request).map(drop);
        assert!(
            matches!(
                answer.as_ref().err().map(status_of),
                Some(Status::GUATIAO_ERR_BAD_VALUE | Status::GUATIAO_ERR_UNSUPPORTED)
            ),
            "terminal: lacks `programs` and opened one: {answer:?}"
        );
    }
}

/// A serial line's Break and settings, or that there are none.
fn terminal_line(terminal: &Object<dyn Terminal>, info: &SourceInfo) {
    let unsupported = |what: &str, error: Option<&ProviderError>| {
        assert_eq!(
            error.map(status_of),
            Some(Status::GUATIAO_ERR_UNSUPPORTED),
            "terminal: does not offer `{what}` and does not answer unsupported: {error:?}"
        );
    };
    let broke = terminal.send_break(1);
    if offered(info, vocab::terminal::BREAK) {
        broke.unwrap_or_else(|error| panic!("terminal: offers `break` and fails it: {error:?}"));
    } else {
        unsupported(vocab::terminal::BREAK, broke.err().as_ref());
    }
    let line = terminal.line();
    if !offered(info, vocab::terminal::LINE) {
        unsupported(vocab::terminal::LINE, line.err().as_ref());
        let set = terminal.set_line(LineModel::default());
        unsupported(vocab::terminal::LINE, set.err().as_ref());
        return;
    }
    let line = line.unwrap_or_else(|error| panic!("terminal: offers `line`: {error:?}"));
    let set = terminal
        .set_line(line.clone())
        .unwrap_or_else(|error| panic!("terminal: refuses the line it has: {error:?}"));
    assert_eq!(set, line, "terminal: setting the line it has changed it");
    let refused = terminal.set_line(LineModel {
        parity: Some("no-such-parity".to_owned()),
        ..LineModel::default()
    });
    assert_eq!(
        refused.as_ref().err().map(status_of),
        Some(Status::GUATIAO_ERR_BAD_VALUE),
        "terminal: took a parity no line has: {refused:?}"
    );
    assert_eq!(
        terminal.line().ok(),
        Some(line),
        "terminal: a refused setting changed the line"
    );
}

/// A picture in the formats a host shows, and with rows further apart than they are long.
fn desktop_pixels(session: &Object<dyn DesktopSession>, display: &str, size: FrameHeader) {
    let row = size.width * 4;
    let stride = row + 8;
    let room = usize::try_from(stride * size.height).expect("a picture fits memory");
    let mut picture = vec![7_u8; room];
    let written = session
        .read_pixels(display, None, vocab::pixels::BGRA8, stride, &mut picture)
        .unwrap_or_else(|error| panic!("desktop: read_pixels failed: {error:?}"));
    assert_eq!(
        written, size,
        "desktop: read_pixels wrote a picture other than frame_size said"
    );
    let row = usize::try_from(row).expect("a row fits memory");
    assert_eq!(
        picture[row..row + 8],
        [7; 8],
        "desktop: read_pixels wrote between the rows"
    );
    for (what, format, stride, room) in [
        ("a format nobody has", "no-such-format", stride, room),
        ("overlapping rows", vocab::pixels::BGRA8, 1, room),
        ("no room", vocab::pixels::BGRA8, stride, 0),
    ] {
        let answer = session.read_pixels(display, None, format, stride, &mut picture[..room]);
        assert_eq!(
            answer.as_ref().err().map(status_of),
            Some(Status::GUATIAO_ERR_BAD_VALUE),
            "desktop: read_pixels with {what} is not bad_value: {answer:?}"
        );
    }
}

/// What a desktop tells, and what it answers when it offers none of that.
fn desktop_news(
    session: &Object<dyn DesktopSession>,
    info: &SourceInfo,
    state: &StateModel,
    settings: &ContractSettings,
) {
    let unsupported = |what: &str, error: Option<&ProviderError>| {
        assert_eq!(
            error.map(status_of),
            Some(Status::GUATIAO_ERR_UNSUPPORTED),
            "desktop: does not offer `{what}` and does not answer unsupported: {error:?}"
        );
    };
    if offered(info, vocab::desktop::NEWS) {
        let mut untold: Vec<_> = state.displays.iter().collect();
        let until = Instant::now() + settings.slack;
        while !untold.is_empty() {
            assert!(
                Instant::now() < until,
                "desktop: the first news do not name every display whole: {untold:?}"
            );
            let news = session
                .news(100)
                .unwrap_or_else(|error| panic!("desktop: offers `news` and fails it: {error:?}"));
            untold.retain(|display| {
                !news.changed.iter().any(|changed| {
                    changed.display == display.id
                        && (changed.area.x, changed.area.y) == (0, 0)
                        && (changed.area.width, changed.area.height)
                            == (display.width, display.height)
                })
            });
        }
        let started = Instant::now();
        session
            .news(0)
            .unwrap_or_else(|error| panic!("desktop: news failed the second time: {error:?}"));
        assert!(
            started.elapsed() <= settings.slack,
            "desktop: news that were not to be waited for took {:?}",
            started.elapsed()
        );
    } else {
        unsupported(vocab::desktop::NEWS, session.news(0).err().as_ref());
    }
    if let Some(display) = state.displays.first()
        && !offered(info, vocab::desktop::RESIZE)
    {
        let answer = session.resize(&display.id, display.width, display.height);
        unsupported(vocab::desktop::RESIZE, answer.err().as_ref());
    }
    if offered(info, vocab::desktop::REFRESH) {
        session
            .refresh()
            .unwrap_or_else(|error| panic!("desktop: offers `refresh` and fails it: {error:?}"));
    } else {
        unsupported(vocab::desktop::REFRESH, session.refresh().err().as_ref());
    }
    let picture = session
        .pointer_picture(&mut [])
        .unwrap_or_else(|error| panic!("desktop: pointer_picture failed: {error:?}"));
    assert!(
        picture.is_none() || offered(info, vocab::desktop::POINTER_PICTURE),
        "desktop: has a picture of the pointer and does not offer `pointer_picture`"
    );
}

/// Whether the source offers `word` and this session of it does not lack it.
fn has(info: &SourceInfo, state: &StateModel, word: &str) -> bool {
    offered(info, word) && !state.lacks.iter().any(|lack| lack == word)
}

/// The clipboard in its formats, and what a desktop answers that has only the text of it.
fn desktop_clipboard(session: &Object<dyn DesktopSession>, info: &SourceInfo, state: &StateModel) {
    if !has(info, state, vocab::desktop::CLIPBOARD_FORMATS) {
        for answer in [
            session.clipboard_formats().map(drop),
            session.clipboard(Vec::new(), 0).map(drop),
            session.set_clipboard(Vec::new()).map(drop),
        ] {
            assert_eq!(
                answer.as_ref().err().map(status_of),
                Some(Status::GUATIAO_ERR_UNSUPPORTED),
                "desktop: does not offer `clipboard_formats` and does not answer unsupported: {answer:?}"
            );
        }
        return;
    }
    let held = session
        .clipboard_formats()
        .unwrap_or_else(|error| panic!("desktop: clipboard_formats failed: {error:?}"));
    let names: Vec<_> = held
        .formats
        .iter()
        .map(|format| format.format.clone())
        .collect();
    let none = session
        .clipboard(vec!["application/x-bohio-contract".to_owned()], 1 << 20)
        .unwrap_or_else(|error| panic!("desktop: clipboard failed: {error:?}"));
    assert!(
        none.items.is_empty() && none.left_out.is_empty(),
        "desktop: clipboard gave a format nobody has: {none:?}"
    );
    let limit = 1 << 20;
    let given = session
        .clipboard(names.clone(), limit)
        .unwrap_or_else(|error| panic!("desktop: clipboard failed: {error:?}"));
    let size: u64 = given
        .items
        .iter()
        .map(|item| item.data.0.len() as u64)
        .sum();
    assert!(
        size <= limit,
        "desktop: clipboard gave {size} bytes where {limit} were allowed"
    );
    assert!(
        given.items.iter().all(|item| names.contains(&item.format)),
        "desktop: clipboard gave a format that was not asked for"
    );
    let taken = session.set_clipboard(vec![ClipboardItem::new(
        "application/x-bohio-contract",
        vec![0],
    )]);
    assert!(
        taken.as_ref().map_or(true, Vec::is_empty),
        "desktop: took a format nobody knows: {taken:?}"
    );
}

/// Listening, which ends when the listener is let go of.
fn desktop_sound(
    session: &Object<dyn DesktopSession>,
    info: &SourceInfo,
    state: &StateModel,
    settings: &ContractSettings,
) {
    let answer = session.sound(SoundWanted::default());
    if !has(info, state, vocab::desktop::SOUND) {
        let status = answer.as_ref().err().map(status_of);
        assert_eq!(
            status,
            Some(Status::GUATIAO_ERR_UNSUPPORTED),
            "desktop: does not offer `sound` and does not answer unsupported"
        );
        return;
    }
    let heard = answer.unwrap_or_else(|error| panic!("desktop: sound failed: {error:?}"));
    let format = heard
        .format()
        .unwrap_or_else(|error| panic!("desktop: the format of the sound failed: {error:?}"));
    assert_eq!(
        format.codec,
        vocab::sound::PCM_S16LE,
        "desktop: sound was wanted in no codec and is not plain samples"
    );
    assert!(
        format.rate > 0 && format.channels > 0,
        "desktop: sound without a rate or without channels: {format:?}"
    );
    let started = Instant::now();
    let read = heard
        .read(0)
        .unwrap_or_else(|error| panic!("desktop: reading sound failed: {error:?}"));
    assert!(
        started.elapsed() <= settings.slack,
        "desktop: sound that was not to be waited for took {:?}",
        started.elapsed()
    );
    for packet in &read.packets {
        let size = packet.frames * format.channels * 2;
        let given = packet.data.0.len() as u64;
        assert!(
            given == size || given == 0,
            "desktop: {} frames of sound are {given} bytes and not {size}",
            packet.frames
        );
    }
}

/// Watching the video, which ends when the viewer is let go of.
fn desktop_video(
    session: &Object<dyn DesktopSession>,
    info: &SourceInfo,
    state: &StateModel,
    settings: &ContractSettings,
) {
    use vocab::video::{AV1, H264, HEVC, VP8, VP9};
    let unknown = session.video(VideoWanted::of(None, &["no-such-codec"]));
    assert_eq!(
        unknown.as_ref().err().map(status_of),
        Some(Status::GUATIAO_ERR_UNSUPPORTED),
        "desktop: video in a codec nobody knows is not refused as unsupported"
    );
    let codecs = [H264, HEVC, AV1, VP9, VP8];
    let answer = session.video(VideoWanted::of(None, &codecs));
    if !has(info, state, vocab::desktop::VIDEO) {
        assert_eq!(
            answer.as_ref().err().map(status_of),
            Some(Status::GUATIAO_ERR_UNSUPPORTED),
            "desktop: does not offer `video` and does not answer unsupported"
        );
        return;
    }
    let video = answer.unwrap_or_else(|error| panic!("desktop: video failed: {error:?}"));
    let format = video
        .format()
        .unwrap_or_else(|error| panic!("desktop: the format of the video failed: {error:?}"));
    assert!(
        codecs.contains(&&*format.codec) && format.width > 0 && format.height > 0,
        "desktop: video in a codec that was not wanted, or of no size: {format:?}"
    );
    video
        .want_key()
        .unwrap_or_else(|error| panic!("desktop: asking for a key failed: {error:?}"));
    let started = Instant::now();
    let seen = video
        .read(0)
        .unwrap_or_else(|error| panic!("desktop: reading video failed: {error:?}"));
    assert!(
        started.elapsed() <= settings.slack,
        "desktop: video that was not to be waited for took {:?}",
        started.elapsed()
    );
    assert!(
        seen.packets.first().is_none_or(|packet| packet.key),
        "desktop: the first packet of a video is no key"
    );
}

/// The suite of the desktop kind.
///
/// # Panics
///
/// With a message naming what the source got wrong.
pub fn desktop(source: &dyn DesktopSource, settings: &ContractSettings) {
    let info = describe_of("desktop", source.describe(), source.describe());
    if !info.available {
        assert!(
            source.open().is_err(),
            "desktop: an unavailable source opened a session"
        );
        return;
    }
    let session = source
        .open()
        .unwrap_or_else(|error| panic!("desktop: open failed: {error:?}"));
    let started = Instant::now();
    let state = session
        .state()
        .unwrap_or_else(|error| panic!("desktop: state failed: {error:?}"));
    assert!(
        started.elapsed() <= settings.slack,
        "desktop: state took {:?}",
        started.elapsed()
    );
    let display = state
        .displays
        .iter()
        .find(|display| display.primary)
        .or_else(|| state.displays.first());
    if let Some(display) = display
        && offered(&info, vocab::desktop::CAPTURE)
    {
        let header = session
            .frame_size(&display.id, None)
            .unwrap_or_else(|error| panic!("desktop: frame_size failed: {error:?}"));
        assert!(
            !header.is_empty(),
            "desktop: frame_size of a display is empty"
        );
        let mut frame = vec![0_u8; usize::try_from(header.len()).expect("a frame fits memory")];
        let written = session
            .capture(&display.id, None, &mut frame)
            .unwrap_or_else(|error| panic!("desktop: capture failed: {error:?}"));
        assert_eq!(
            written, header,
            "desktop: capture wrote a frame other than frame_size said"
        );
        desktop_pixels(&session, &display.id, header);
    }
    desktop_news(&session, &info, &state, settings);
    desktop_clipboard(&session, &info, &state);
    desktop_sound(&session, &info, &state, settings);
    desktop_video(&session, &info, &state, settings);
    // A display no desktop has is `not_found`, never a panic.
    let missing = session.frame_size("no-such-display", None);
    assert_eq!(
        missing.as_ref().err().map(status_of),
        Some(Status::GUATIAO_ERR_NOT_FOUND),
        "desktop: frame_size of a display it does not have is not not_found: {missing:?}"
    );
    let mut small = [0_u8; 3];
    let missing = session.capture("no-such-display", None, &mut small);
    assert_eq!(
        missing.as_ref().err().map(status_of),
        Some(Status::GUATIAO_ERR_NOT_FOUND),
        "desktop: capture of a display it does not have is not not_found: {missing:?}"
    );
    let pointer_move = || InputModel {
        kind: vocab::input::MOVE.to_owned(),
        x: Some(0),
        y: Some(0),
        ..InputModel::default()
    };
    if info.lacks(vocab::desktop::INPUT) {
        let answer = session.input(vec![pointer_move()]);
        assert_eq!(
            answer.as_ref().err().map(status_of),
            Some(Status::GUATIAO_ERR_UNSUPPORTED),
            "desktop: lacks `input` and does not answer unsupported: {answer:?}"
        );
    } else if offered(&info, vocab::desktop::INPUT) {
        let taken = session
            .input(vec![pointer_move()])
            .unwrap_or_else(|error| panic!("desktop: offers `input` and fails it: {error:?}"));
        assert_eq!(
            taken, 1,
            "desktop: one pointer move was taken as {taken} events"
        );
    }
    if info.lacks(vocab::desktop::CLIPBOARD) {
        let answer = session.clipboard_text();
        assert_eq!(
            answer.as_ref().err().map(status_of),
            Some(Status::GUATIAO_ERR_UNSUPPORTED),
            "desktop: lacks `clipboard` and does not answer unsupported: {answer:?}"
        );
        let answer = session.set_clipboard_text("bohio contract");
        assert_eq!(
            answer.as_ref().err().map(status_of),
            Some(Status::GUATIAO_ERR_UNSUPPORTED),
            "desktop: lacks `clipboard` and sets it: {answer:?}"
        );
    } else if offered(&info, vocab::desktop::CLIPBOARD) {
        // What the clipboard held is put back, so a suite over a person's desktop leaves it as it was.
        let before = session.clipboard_text().ok();
        let text = "bohio contract clipboard";
        session.set_clipboard_text(text).unwrap_or_else(|error| {
            panic!("desktop: offers `clipboard` and fails to set it: {error:?}")
        });
        let read = session.clipboard_text().unwrap_or_else(|error| {
            panic!("desktop: offers `clipboard` and fails to read it: {error:?}")
        });
        if let Some(before) = before {
            let _ = session.set_clipboard_text(&before);
        }
        assert_eq!(read, text, "desktop: the clipboard text did not round-trip");
    }
    // An event kind no source knows is refused or ignored, never a panic.
    let _ = session.input(vec![InputModel {
        kind: "no-such-kind".to_owned(),
        ..InputModel::default()
    }]);
}

/// The suite of the power kind.
///
/// # Panics
///
/// With a message naming what the source got wrong.
pub fn power(source: &dyn PowerSource, settings: &ContractSettings) {
    let info = describe_of("power", source.describe(), source.describe());
    if !info.available {
        assert!(
            source.state().is_err(),
            "power: an unavailable source answered a state"
        );
        return;
    }
    let started = Instant::now();
    let state = source
        .state()
        .unwrap_or_else(|error| panic!("power: state failed: {error:?}"));
    assert!(
        started.elapsed() <= settings.slack,
        "power: state took {:?}",
        started.elapsed()
    );
    assert!(
        [
            vocab::power_state::ON,
            vocab::power_state::OFF,
            vocab::power_state::UNKNOWN
        ]
        .contains(&state.state.as_str()),
        "power: state is `{}`, not one of on, off, unknown",
        state.state
    );
    for action in vocab::power::ACTIONS {
        if info.lacks(action) {
            let answer = source.act(action);
            assert_eq!(
                answer.as_ref().err().map(status_of),
                Some(Status::GUATIAO_ERR_UNSUPPORTED),
                "power: lacks `{action}` and does not answer unsupported: {answer:?}"
            );
        } else if offered(&info, action) && settings.power_actions.contains(&action) {
            let answer = source
                .act(action)
                .unwrap_or_else(|error| panic!("power: offers `{action}` and fails it: {error:?}"));
            assert!(
                [
                    vocab::power_state::ON,
                    vocab::power_state::OFF,
                    vocab::power_state::UNKNOWN
                ]
                .contains(&answer.state.as_str()),
                "power: `{action}` answered the state `{}`, not one of on, off, unknown",
                answer.state
            );
        }
    }
    // A word no source knows is refused, never taken for an action.
    assert!(
        source.act("no-such-action").is_err(),
        "power: an action nobody defined succeeded"
    );
}

/// The suite of the media kind.
///
/// # Panics
///
/// With a message naming what the source got wrong.
pub fn media(source: &dyn MediaSource, settings: &ContractSettings) {
    let info = describe_of("media", source.describe(), source.describe());
    if !info.available {
        assert!(
            source.status().is_err(),
            "media: an unavailable source answered a status"
        );
        return;
    }
    let started = Instant::now();
    let slots = source
        .status()
        .unwrap_or_else(|error| panic!("media: status failed: {error:?}"));
    assert!(
        started.elapsed() <= settings.slack,
        "media: status took {:?}",
        started.elapsed()
    );
    let inserted = source.insert_url("no-such-slot", "http://example.invalid/image.iso");
    if info.lacks(vocab::media::INSERT_URL) {
        assert_eq!(
            inserted.as_ref().err().map(status_of),
            Some(Status::GUATIAO_ERR_UNSUPPORTED),
            "media: lacks `insert_url` and does not answer unsupported: {inserted:?}"
        );
    } else if offered(&info, vocab::media::INSERT_URL) {
        assert_eq!(
            inserted.as_ref().err().map(status_of),
            Some(Status::GUATIAO_ERR_NOT_FOUND),
            "media: offers `insert_url` and took a slot it does not have: {inserted:?}"
        );
    }
    let mut seen = Vec::new();
    for slot in &slots {
        assert!(
            !slot.slot.is_empty(),
            "media: status names a slot with no name"
        );
        assert!(
            !seen.contains(&slot.slot),
            "media: status names the slot `{}` twice",
            slot.slot
        );
        seen.push(slot.slot.clone());
        if !slot.inserted {
            assert!(
                slot.image.is_none() && slot.size.is_none(),
                "media: the empty slot `{}` names an image or a size: {slot:?}",
                slot.slot
            );
        }
    }
    let eject = source.eject("no-such-slot");
    if info.lacks(vocab::media::EJECT) {
        assert_eq!(
            eject.as_ref().err().map(status_of),
            Some(Status::GUATIAO_ERR_UNSUPPORTED),
            "media: lacks `eject` and does not answer unsupported: {eject:?}"
        );
    } else {
        assert_eq!(
            eject.as_ref().err().map(status_of),
            Some(Status::GUATIAO_ERR_NOT_FOUND),
            "media: ejected a slot it does not have: {eject:?}"
        );
        // Ejecting what is empty changes nothing and answers the slot as it is.
        if let Some(empty) = slots.iter().find(|slot| !slot.inserted) {
            let ejected = source
                .eject(&empty.slot)
                .unwrap_or_else(|error| panic!("media: ejecting an empty slot failed: {error:?}"));
            assert!(
                ejected.slot == empty.slot && !ejected.inserted,
                "media: ejecting the empty slot `{}` answered {ejected:?}",
                empty.slot
            );
        }
    }
}

mod files;
pub use files::files;

/// The suite of the discovery kind: one search that does not watch, with nobody to ask. What it finds depends on what is
/// there, so the suite checks how it is told.
///
/// # Panics
///
/// With a message naming what the source got wrong.
pub fn discovery(source: &dyn DiscoverySource, settings: &ContractSettings) {
    let info = describe_of("discovery", source.describe(), source.describe());
    let started = Instant::now();
    let answer = source.search(SearchWanted::default(), Nobody.into_object());
    assert!(
        started.elapsed() <= settings.slack,
        "discovery: search took {:?}: it answers before anything is found",
        started.elapsed()
    );
    if !info.available {
        assert!(answer.is_err(), "discovery: an unavailable source searched");
        return;
    }
    let search = answer.unwrap_or_else(|error| panic!("discovery: search failed: {error:?}"));
    let next = |wait: Duration| {
        let asked = Instant::now();
        let wait_ms = u64::try_from(wait.as_millis()).unwrap_or(u64::MAX);
        let news = search
            .next(wait_ms)
            .unwrap_or_else(|error| panic!("discovery: next failed: {error:?}"));
        assert!(
            asked.elapsed() <= wait + settings.slack,
            "discovery: next was given {wait:?} and took {:?}",
            asked.elapsed()
        );
        news
    };
    let mut complete = false;
    let ended = loop {
        assert!(
            started.elapsed() <= settings.search_wait,
            "discovery: a search that does not watch is not over after {:?}",
            started.elapsed()
        );
        let news = next(settings.read_wait);
        let mut ids: Vec<_> = news.found.iter().map(|found| &found.id).collect();
        ids.extend(&news.gone);
        ids.sort_unstable();
        let told = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), told, "discovery: one id was told twice at once");
        for found in &news.found {
            assert!(
                !found.id.is_empty() && !found.name.is_empty(),
                "discovery: something without an id or a name: {found:?}"
            );
            for way in &found.ways {
                assert!(
                    way.address.contains("://"),
                    "discovery: an address without a scheme: {:?}",
                    way.address
                );
            }
        }
        complete |= news.complete;
        if let Some(ended) = news.ended {
            break ended;
        }
    };
    assert_eq!(
        complete,
        ended.why == vocab::ending::EXITED,
        "discovery: a search is complete when it came to its end, and only then"
    );
    let again = Instant::now();
    assert_eq!(
        next(settings.search_wait).ended,
        Some(ended),
        "discovery: a search that is over says so every time"
    );
    assert!(
        again.elapsed() <= settings.slack,
        "discovery: a search that is over took {:?} to say so",
        again.elapsed()
    );
}
