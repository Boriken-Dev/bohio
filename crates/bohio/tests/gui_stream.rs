//! A watch of a host's desktop over `bohio-gui/1`: tiles, codecs, flow control and the adaptive ladder, against the painted
//! in-memory desktop. The first tests run over memory pipes; the last runs a host over loopback TCP behind a relay that
//! limits its rate and delays it, as a slow link does.

#![forbid(unsafe_code)]

#[path = "../examples/support/painted.rs"]
mod painted;

use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use bohio::access::Sources;
use bohio::config::{AccessConfig, GuiConfig, LinkConfig, NodeConfig, SourceTables, Span};
use bohio::listen;
use bohio::node::{MemoryGrants, MemoryKeys, Node, PeerLink};
use bohio::policy::{Grant, Permission};
use bohio_api::guatiao::Bytes;
use bohio_api::model::{Ending, Notice, PointerModel, RectModel};
use bohio_api::testing::{self, DesktopLink};
use bohio_api::video::{VideoFormat, VideoPacket};
use bohio_api::{ClipboardItem, vocab};
use bohio_client::Error;
use bohio_client::connect::Connection;
use bohio_client::control::Control;
use bohio_client::gui::{Gui, SoundEvent, ToldInfo, VideoEvent, Watch, WatchEvent};
use bohio_client::link::{Settings, stream};
use bohio_proto::ErrorCode;
use bohio_proto::gui::{
    GuiRequest, InputEvent, KeyAction, NEWS, REFRESH, RESIZE, Rect, RectEncoding, UpdateHeader,
    Want, WatchEncoding,
};
use cabuya::auth::{Identity, Method, Proof, Trust};
use coqui_peer::PeerId;
use coqui_transport::{Channel, Failure, StreamChannel, memory};
use painted::{Painted, pattern};

const WAIT: Duration = Duration::from_secs(30);
const RECHECK: Duration = Duration::from_millis(400);

struct Peer {
    node: Arc<Node>,
    id: PeerId,
    keys: Arc<MemoryKeys>,
    grants: Arc<MemoryGrants>,
}

impl Peer {
    fn new(gui: GuiConfig, desktop: Option<Arc<Painted>>) -> Arc<Self> {
        Self::with(gui, |node| match desktop {
            Some(desktop) => node.with_desktop(desktop),
            None => node,
        })
    }

    fn with(gui: GuiConfig, serving: impl FnOnce(Node) -> Node) -> Arc<Self> {
        let config = NodeConfig {
            link: LinkConfig {
                recheck: Span(RECHECK),
                ..LinkConfig::default()
            },
            gui,
            ..NodeConfig::default()
        };
        let identity = Identity::generate(Method::DEFAULT).expect("an identity");
        let id = identity.peer_id();
        let keys = Arc::new(MemoryKeys::new());
        let grants = Arc::new(MemoryGrants::new());
        let node =
            Node::new(config, identity, keys.clone(), grants.clone()).expect("the node is built");
        Arc::new(Self {
            node: Arc::new(serving(node)),
            id,
            keys,
            grants,
        })
    }
}

struct Wire {
    channels: [Arc<StreamChannel>; 2],
    threads: Vec<JoinHandle<()>>,
}

impl Wire {
    fn make(dialer: &Arc<Peer>, answerer: &Arc<Peer>) -> Self {
        let settings = Settings::default();
        let (one, two) = memory::pipe(1024 * 1024);
        let dial_end = Arc::new(stream(one, &settings).expect("a channel"));
        let answer_end = Arc::new(stream(two, &settings).expect("a channel"));
        let mut threads = Vec::new();
        threads.push(thread::spawn({
            let (peer, channel, expect) = (dialer.clone(), dial_end.clone(), answerer.id);
            move || {
                let _ = peer.node.connect_channel(&*channel, &expect, None);
                channel.close();
            }
        }));
        threads.push(thread::spawn({
            let (peer, channel) = (answerer.clone(), answer_end.clone());
            move || {
                peer.node.serve_channel(&*channel, None);
                channel.close();
            }
        }));
        Self {
            channels: [dial_end, answer_end],
            threads,
        }
    }
}

impl Drop for Wire {
    fn drop(&mut self) {
        for channel in &self.channels {
            channel.close();
        }
        for handle in self.threads.drain(..) {
            let _ = handle.join();
        }
    }
}

struct World {
    desktop: Arc<Painted>,
    host: Arc<Peer>,
    client: Arc<Peer>,
    link: PeerLink,
    _wire: Wire,
}

fn config() -> GuiConfig {
    GuiConfig {
        enabled: true,
        // A watch polls the connection often enough that a test does not wait on the default.
        poll_interval: Span(Duration::from_millis(10)),
        ..GuiConfig::default()
    }
}

fn world(gui: GuiConfig, grant: Grant) -> World {
    let desktop = Arc::new(Painted::new());
    let host = Peer::new(gui, Some(desktop.clone()));
    let client = Peer::new(GuiConfig::default(), None);
    let (link, wire) = joined(&host, &client, grant);
    World {
        desktop,
        host,
        client,
        link,
        _wire: wire,
    }
}

/// A link of `client` to `host`, which gives it `grant`.
fn joined(host: &Arc<Peer>, client: &Arc<Peer>, grant: Grant) -> (PeerLink, Wire) {
    host.keys.accept(client.id);
    host.grants.set(client.id, grant);
    client.keys.accept(host.id);
    let wire = Wire::make(client, host);
    let until = Instant::now() + WAIT;
    loop {
        if let Some(link) = client.node.peer(&host.id) {
            return (link, wire);
        }
        assert!(Instant::now() < until, "no link came up");
        thread::sleep(Duration::from_millis(20));
    }
}

/// A host whose desktop is a provider's, and what a test does to it.
struct Provided {
    screen: Arc<DesktopLink>,
    host: Arc<Peer>,
    client: Arc<Peer>,
    link: PeerLink,
    _wire: Wire,
}

/// The fake provider's desktop `name`, 320 by 200, which tells what changes or does not.
fn provided(name: &str, tells: bool) -> Provided {
    provided_to(name, tells, viewer())
}

fn provided_to(name: &str, tells: bool, grant: Grant) -> Provided {
    #[derive(serde::Deserialize)]
    struct Whole {
        source: SourceTables,
    }
    let tables = format!("[source.screen]\nprovider = \"fake_desktop\"\nlink = \"{name}\"\n");
    let tables = toml::from_str::<Whole>(&tables).expect("a source table");
    let screen = testing::desktop_link(name);
    screen.resize(320, 200);
    screen.set_tells(tells);
    let sources = Sources::unconfigured();
    sources
        .register_library("bohio-api-testing", testing::library)
        .expect("the fake providers register");
    let access = AccessConfig {
        desktop: Some(vec!["screen".to_owned()]),
        terminal: Some(Vec::new()),
        ..AccessConfig::default()
    };
    sources
        .reconfigure(&tables.source, &access)
        .expect("the source is built");
    let host = Peer::with(config(), |node| node.with_sources(sources));
    let client = Peer::new(GuiConfig::default(), None);
    let (link, wire) = joined(&host, &client, grant);
    Provided {
        screen,
        host,
        client,
        link,
        _wire: wire,
    }
}

const fn area(x: u64, y: u64, width: u64, height: u64) -> RectModel {
    RectModel {
        x,
        y,
        width,
        height,
    }
}

/// The colour a viewer sees at `x`, `y`.
fn seen(gui: &Gui, x: usize, y: usize) -> [u8; 3] {
    let screen = gui.screen().expect("a picture");
    let at = (y * screen.width as usize + x) * 3;
    screen.rgb[at..at + 3].try_into().expect("a pixel")
}

#[test]
fn of_a_desktop_that_tells_what_changes_only_that_is_read() {
    let world = provided("stream-tells", true);
    let gui = Gui::open(&world.link, &GuiRequest::new([Want::View])).expect("the stream opens");
    gui.watch(&lossless(15)).unwrap();
    let (first, _) = update(&gui, WAIT).expect("a key frame");
    assert!(first.key);
    assert_eq!(world.screen.pixels_read(), 320 * 200);

    // Nothing happens: nothing is read, and nothing sent.
    assert!(update(&gui, Duration::from_millis(500)).is_none());
    assert_eq!(world.screen.pixels_read(), 320 * 200);

    world.screen.paint_area(area(100, 50, 20, 10), [200, 1, 2]);
    let (second, _) = update(&gui, WAIT).expect("an update");
    assert!(!second.key);
    assert_eq!(world.screen.pixels_read(), 320 * 200 + 20 * 10);
    let sent: u64 = second
        .rects
        .iter()
        .map(|rect| u64::from(rect.width) * u64::from(rect.height))
        .sum();
    assert!(sent < 320 * 200 / 4, "{sent} pixels sent for 200");
    assert_eq!(seen(&gui, 100, 50), [200, 1, 2]);
    assert_eq!(seen(&gui, 119, 59), [200, 1, 2]);
    assert_eq!(seen(&gui, 120, 59), seen(&gui, 0, 0));

    // A key frame is made of the picture that is held.
    let mut again = lossless(15);
    again.key = true;
    gui.watch(&again).unwrap();
    assert!(update(&gui, WAIT).expect("a key frame").0.key);
    assert_eq!(seen(&gui, 100, 50), [200, 1, 2]);
}

#[test]
fn of_a_desktop_that_does_not_tell_the_whole_is_read_and_compared() {
    let world = provided("stream-silent", false);
    let gui = Gui::open(&world.link, &GuiRequest::new([Want::View])).expect("the stream opens");
    gui.watch(&lossless(15)).unwrap();
    assert!(update(&gui, WAIT).expect("a key frame").0.key);
    world.screen.paint_area(area(100, 50, 20, 10), [200, 1, 2]);
    assert!(!update(&gui, WAIT).expect("an update").0.key);
    assert_eq!(seen(&gui, 100, 50), [200, 1, 2]);
    assert!(world.screen.pixels_read() >= 2 * 320 * 200);
}

#[test]
fn a_watch_of_a_part_reads_only_what_changed_inside_it() {
    let world = provided("stream-part", true);
    let gui = Gui::open(&world.link, &GuiRequest::new([Want::View])).expect("the stream opens");
    gui.watch(&Watch {
        region: Some(Rect::new(50, 40, 100, 80)),
        ..lossless(15)
    })
    .unwrap();
    assert!(update(&gui, WAIT).expect("a key frame").0.key);
    assert_eq!(world.screen.pixels_read(), 100 * 80);
    world.screen.paint_area(area(200, 150, 20, 20), [9, 9, 9]);
    assert!(update(&gui, Duration::from_millis(500)).is_none());
    assert_eq!(world.screen.pixels_read(), 100 * 80);
    // Half of it lies outside.
    world.screen.paint_area(area(40, 40, 20, 10), [200, 1, 2]);
    update(&gui, WAIT).expect("an update");
    assert_eq!(world.screen.pixels_read(), 100 * 80 + 10 * 10);
    assert_eq!(seen(&gui, 9, 9), [200, 1, 2]);
    assert_ne!(seen(&gui, 10, 9), [200, 1, 2]);
}

#[test]
fn a_desktop_that_tells_of_another_size_or_of_its_end_is_heard() {
    let world = provided("stream-ends", true);
    let gui = Gui::open(&world.link, &GuiRequest::new([Want::View])).expect("the stream opens");
    gui.watch(&lossless(15)).unwrap();
    update(&gui, WAIT).expect("a key frame");
    world.screen.resize(200, 120);
    let (next, _) = update(&gui, WAIT).expect("a key frame of the new size");
    assert!(next.key);
    assert_eq!((next.rects[0].width, next.rects[0].height), (200, 120));
    world.screen.end(Ending {
        why: vocab::ending::LOST.to_owned(),
        text: Some("the cable came off".to_owned()),
    });
    let until = Instant::now() + WAIT;
    let error = loop {
        assert!(Instant::now() < until, "the end was not told");
        match gui.next_event(Some(Duration::from_millis(500))) {
            Ok(_) | Err(Error::Timeout) => {}
            Err(error) => break error,
        }
    };
    assert!(
        format!("{error:?}").contains("the cable came off"),
        "{error:?}"
    );
}

fn viewer() -> Grant {
    Grant::allowing([Permission::Info, Permission::GuiView, Permission::GuiInput])
}

fn open(world: &World, want: &[Want]) -> Gui {
    Gui::open(&world.link, &GuiRequest::new(want.iter().copied())).expect("the stream opens")
}

/// Stops a thread that paints until told to, even when the test panics.
struct Painter {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Painter {
    /// Fills a 64 by 64 corner with a new colour every few milliseconds.
    fn start(desktop: &Arc<Painted>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let thread = thread::spawn({
            let (desktop, stop) = (desktop.clone(), stop.clone());
            move || {
                let mut count = 0_u32;
                while !stop.load(Ordering::SeqCst) {
                    count += 1;
                    desktop.paint_with(0, Rect::new(0, 0, 64, 64), |x, y| {
                        [count as u8, x as u8, (y + count) as u8]
                    });
                    thread::sleep(Duration::from_millis(5));
                }
            }
        });
        Self {
            stop,
            thread: Some(thread),
        }
    }
}

impl Drop for Painter {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn lossless(fps: u32) -> Watch {
    Watch {
        fps: Some(fps),
        encoding: Some(WatchEncoding::Lossless),
        ..Watch::default()
    }
}

/// The next update, skipping pointer frames; `None` when none comes within `within`.
fn update(gui: &Gui, within: Duration) -> Option<(UpdateHeader, u64)> {
    let until = Instant::now() + within;
    loop {
        let left = until.saturating_duration_since(Instant::now());
        match gui.next_event(Some(left)) {
            Ok(WatchEvent::Update(info)) => return Some((info.header, info.bytes)),
            Ok(WatchEvent::Cursor(_) | WatchEvent::Told(_)) => {}
            Err(Error::Timeout) => return None,
            Err(error) => panic!("the watch failed: {error:?}"),
        }
    }
}

/// Reads updates until the composed frame equals the desktop's display `display`, or panics after `WAIT`.
fn until_equal(gui: &Gui, desktop: &Painted, display: usize) -> Vec<(UpdateHeader, u64)> {
    let until = Instant::now() + WAIT;
    let mut seen = Vec::new();
    loop {
        if !seen.is_empty()
            && gui
                .screen()
                .is_some_and(|screen| screen.rgb == desktop.pixels(display).2)
        {
            return seen;
        }
        assert!(
            Instant::now() < until,
            "the frame never equalled the desktop"
        );
        if let Some(one) = update(gui, Duration::from_millis(500)) {
            seen.push(one);
        }
    }
}

#[test]
fn a_lossless_watch_of_a_moving_square_composes_to_the_desktops_frame() {
    let world = world(config(), viewer());
    let gui = open(&world, &[Want::View]);
    gui.watch(&lossless(15)).unwrap();
    let first = until_equal(&gui, &world.desktop, 0);
    let (header, _) = &first[0];
    assert!(header.key, "the first update is a key frame");
    assert_eq!((header.width, header.height), (320, 200));
    assert!(header.scale.to_bits() == 1.0_f64.to_bits());
    assert!(
        first[0]
            .0
            .rects
            .iter()
            .all(|part| matches!(part.encoding, RectEncoding::ZstdRgb | RectEncoding::RawRgb)),
        "lossless is never JPEG"
    );
    let full = 320 * 200 * 3;
    let mut moved_bytes = Vec::new();
    for step in 0..8_u32 {
        // Put the background back where the square was, then paint it a step on.
        if step > 0 {
            let old = 10 + (step - 1) * 20;
            world
                .desktop
                .paint_with(0, Rect::new(old, 80, 30, 30), |x, y| pattern(0, x, y));
        }
        world.desktop.paint(
            0,
            Rect::new(10 + step * 20, 80, 30, 30),
            [250, (step * 30) as u8, 9],
        );
        let seen = until_equal(&gui, &world.desktop, 0);
        for (header, bytes) in &seen {
            assert!(!header.key);
            let area: u64 = header
                .rects
                .iter()
                .map(|part| u64::from(part.width) * u64::from(part.height))
                .sum();
            // Only tiles near the square: far less than the frame.
            assert!(
                area <= 64 * 64 * 6,
                "{area} pixels in an update for a 30 pixel square"
            );
            moved_bytes.push(*bytes);
        }
    }
    let largest = moved_bytes.iter().max().copied().unwrap();
    assert!(
        largest < full / 4,
        "an update of a moving square took {largest} bytes of a frame of {full}"
    );
    // The last update's frame is the desktop's, exactly.
    assert_eq!(gui.screen().unwrap().rgb, world.desktop.pixels(0).2);
}

#[test]
fn never_more_than_frames_in_flight_are_unacknowledged_and_a_silent_client_gets_no_more() {
    let world = world(config(), viewer());
    let _painter = Painter::start(&world.desktop);
    let gui = open(&world, &[Want::View]);
    gui.set_auto_ack(false);
    gui.watch(&lossless(15)).unwrap();
    // Without an acknowledgement exactly the two updates in flight arrive, and then nothing, however long it waits.
    let mut unacknowledged = Vec::new();
    while let Some((header, _)) = update(&gui, Duration::from_millis(1200)) {
        unacknowledged.push(header.frame);
        assert!(unacknowledged.len() <= 2, "{unacknowledged:?}");
    }
    assert_eq!(unacknowledged, [1, 2]);
    // Each acknowledgement makes room for one more, never two.
    let mut most = 2;
    for next in 3..9 {
        let oldest = unacknowledged.remove(0);
        gui.ack(oldest).unwrap();
        let (header, _) = update(&gui, Duration::from_secs(10)).expect("room made an update");
        assert_eq!(header.frame, next);
        unacknowledged.push(header.frame);
        most = most.max(unacknowledged.len());
        assert!(update(&gui, Duration::from_millis(300)).is_none());
    }
    assert_eq!(most, 2);
    // The setting is the bound: one in flight means one.
    drop(gui);
    let single = self::world(
        GuiConfig {
            frames_in_flight: 1,
            ..config()
        },
        viewer(),
    );
    let _painter = Painter::start(&single.desktop);
    let gui = open(&single, &[Want::View]);
    gui.set_auto_ack(false);
    gui.watch(&lossless(15)).unwrap();
    assert!(update(&gui, Duration::from_secs(10)).is_some());
    assert!(update(&gui, Duration::from_millis(800)).is_none());
}

#[test]
fn removing_gui_view_ends_a_watch_within_the_recheck() {
    let world = world(config(), viewer());
    let _painter = Painter::start(&world.desktop);
    let gui = open(&world, &[Want::View]);
    gui.watch(&lossless(15)).unwrap();
    assert!(update(&gui, Duration::from_secs(10)).is_some());
    world
        .host
        .grants
        .set(world.client.id, Grant::allowing([Permission::Info]));
    let started = Instant::now();
    let ended = loop {
        match gui.next_event(Some(Duration::from_millis(200))) {
            Ok(_) | Err(Error::Timeout) => {}
            Err(error) => break error,
        }
        assert!(started.elapsed() < WAIT, "the watch was never ended");
    };
    assert!(
        matches!(ended, Error::Transport(Failure::Permission)),
        "{ended:?}"
    );
    assert!(started.elapsed() < RECHECK * 2 + Duration::from_secs(3));
}

#[test]
fn an_unchanged_screen_sends_nothing_and_a_key_request_sends_the_whole_frame() {
    let world = world(config(), viewer());
    let gui = open(&world, &[Want::View]);
    gui.watch(&lossless(15)).unwrap();
    let (first, _) = update(&gui, Duration::from_secs(10)).expect("a key frame");
    assert!(first.key);
    assert_eq!(first.rects.len(), 1);
    assert!(
        update(&gui, Duration::from_millis(700)).is_none(),
        "nothing changed"
    );
    let mut again = lossless(15);
    again.key = true;
    gui.watch(&again).unwrap();
    let (second, _) = update(&gui, Duration::from_secs(10)).expect("another key frame");
    assert!(second.key);
    assert_eq!(second.frame, first.frame + 1);
    let part = second.rects[0];
    assert_eq!((part.x, part.y, part.width, part.height), (0, 0, 320, 200));
    gui.unwatch().unwrap();
    // What was sent before the host heard may still arrive.
    thread::sleep(Duration::from_millis(300));
    while update(&gui, Duration::from_millis(300)).is_some() {}
    world.desktop.paint(0, Rect::new(5, 5, 10, 10), [1, 2, 3]);
    assert!(
        update(&gui, Duration::from_millis(700)).is_none(),
        "no update after unwatch"
    );
}

#[test]
fn a_jpeg_rectangle_is_resent_lossless_once_it_stays_unchanged() {
    let gui_config = GuiConfig {
        // Nothing compresses this well, so the host chooses JPEG; and a short wait before the exact copy.
        lossless_max_bpp: 0.000_1,
        refine_after: Span(Duration::from_millis(300)),
        ..config()
    };
    let world = world(gui_config, viewer());
    let gui = open(&world, &[Want::View]);
    gui.watch(&Watch {
        fps: Some(15),
        ..Watch::default()
    })
    .unwrap();
    let (first, _) = update(&gui, Duration::from_secs(10)).expect("a key frame");
    assert!(first.key);
    assert!(
        first
            .rects
            .iter()
            .all(|part| part.encoding == RectEncoding::Jpeg)
    );
    assert_ne!(
        gui.screen().unwrap().rgb,
        world.desktop.pixels(0).2,
        "a JPEG is not exact"
    );
    let seen = until_equal(&gui, &world.desktop, 0);
    let (refined, _) = &seen[0];
    assert!(!refined.key);
    assert!(
        refined
            .rects
            .iter()
            .all(|part| matches!(part.encoding, RectEncoding::ZstdRgb | RectEncoding::RawRgb))
    );
}

#[test]
fn a_watch_fits_the_frame_to_the_size_asked_and_reports_the_scale() {
    let world = world(config(), viewer());
    let gui = open(&world, &[Want::View]);
    gui.watch(&Watch {
        max_width: Some(160),
        encoding: Some(WatchEncoding::Lossless),
        ..Watch::default()
    })
    .unwrap();
    let (header, _) = update(&gui, Duration::from_secs(10)).expect("a key frame");
    assert_eq!((header.width, header.height), (160, 100));
    assert!((header.scale - 0.5).abs() < 1e-9);
    let screen = gui.screen().unwrap();
    assert_eq!((screen.width, screen.height), (160, 100));
}

#[test]
fn a_watch_that_does_not_send_the_pointer_does_not_ask_for_it() {
    let world = world(config(), viewer());
    let gui = open(&world, &[Want::View]);
    gui.watch(&lossless(15)).unwrap();
    let painter = Painter::start(&world.desktop);
    for _ in 0..3 {
        update(&gui, Duration::from_secs(10)).expect("an update");
    }
    drop(painter);
    assert_eq!(world.desktop.cursor_calls(), 0);
}

#[test]
fn the_pointer_alone_is_a_cursor_frame() {
    let world = world(config(), viewer());
    let gui = open(&world, &[Want::View, Want::Input]);
    gui.watch(&Watch {
        cursor: true,
        encoding: Some(WatchEncoding::Lossless),
        ..Watch::default()
    })
    .unwrap();
    let (first, _) = update(&gui, Duration::from_secs(10)).expect("a key frame");
    assert!(first.cursor.is_some());
    gui.input(
        &[InputEvent::Move {
            display: None,
            x: 100,
            y: 50,
        }],
        Some(WAIT),
    )
    .unwrap();
    let until = Instant::now() + WAIT;
    loop {
        match gui.next_event(Some(Duration::from_millis(500))) {
            Ok(WatchEvent::Cursor(cursor)) => {
                assert_eq!((cursor.x, cursor.y, cursor.visible), (100, 50, true));
                break;
            }
            Ok(WatchEvent::Told(_)) => {}
            Ok(WatchEvent::Update(info)) => {
                assert_eq!(
                    info.header.cursor.map(|point| (point.x, point.y)),
                    Some((100, 50))
                );
                break;
            }
            Err(Error::Timeout) => assert!(Instant::now() < until, "no cursor frame"),
            Err(error) => panic!("{error:?}"),
        }
    }
}

#[test]
fn a_watch_needs_gui_view_and_a_setting_that_means_nothing_is_refused() {
    let world = world(
        config(),
        Grant::allowing([Permission::Info, Permission::GuiInput]),
    );
    let gui = open(&world, &[Want::Input]);
    gui.watch(&lossless(5)).unwrap();
    let denied = gui.next_event(Some(WAIT)).unwrap_err();
    match denied {
        Error::Remote(body) => assert_eq!(body.code, ErrorCode::Denied),
        other => panic!("{other:?}"),
    }

    let world = self::world(config(), viewer());
    let gui = open(&world, &[Want::View]);
    for options in [
        Watch {
            fps: Some(0),
            ..Watch::default()
        },
        Watch {
            quality: Some(0),
            ..Watch::default()
        },
        Watch {
            max_rate: Some(0),
            ..Watch::default()
        },
        Watch {
            max_width: Some(0),
            ..Watch::default()
        },
    ] {
        gui.watch(&options).unwrap();
        match gui.next_event(Some(WAIT)) {
            Err(Error::Remote(body)) => assert_eq!(body.code, ErrorCode::BadRequest, "{options:?}"),
            other => panic!("{options:?}: {other:?}"),
        }
    }
    // A request for more than the host allows gets what it allows.
    gui.watch(&lossless(1000)).unwrap();
    assert!(update(&gui, Duration::from_secs(10)).is_some());
}

/// How many updates and bytes a watch of the painter's corner gets in `seconds`, and what its first update took.
fn corner_watch(rate: Option<u64>, seconds: u64) -> (u64, u64, u64) {
    let world = world(config(), viewer());
    let _painter = Painter::start(&world.desktop);
    let gui = open(&world, &[Want::View]);
    gui.watch(&Watch {
        fps: Some(15),
        region: Some(Rect::new(0, 0, 64, 64)),
        encoding: Some(WatchEncoding::Lossless),
        max_rate: rate,
        ..Watch::default()
    })
    .unwrap();
    let started = Instant::now();
    let (mut count, mut bytes, mut first) = (0, 0, 0);
    while started.elapsed() < Duration::from_secs(seconds) {
        if let Some((_, size)) = update(&gui, Duration::from_millis(300)) {
            if count == 0 {
                first = size;
            }
            count += 1;
            bytes += size;
        }
    }
    (count, bytes, first)
}

#[test]
fn the_byte_rate_cap_spaces_the_updates() {
    let cap = 8_000;
    let seconds = 6;
    let (free_count, free_bytes, _) = corner_watch(None, seconds);
    let (count, bytes, first) = corner_watch(Some(cap), seconds);
    eprintln!(
        "uncapped {free_count} updates {free_bytes} bytes; capped at {cap} B/s {count} updates {bytes} bytes"
    );
    assert!(count >= 2, "the cap stopped the watch");
    // The first update goes out unpaced; every later one waits for what the ones before cost.
    assert!(
        bytes - first <= cap * seconds * 5 / 4,
        "{} bytes in {seconds} s at a cap of {cap} B/s",
        bytes - first
    );
    assert!(
        free_bytes > bytes * 3,
        "uncapped {free_bytes} against capped {bytes}"
    );
}

// ---- a slow link ------------------------------------------------------------------------------------------------

/// A relay between a client and a host that passes at most `rate` bytes a second each way and delays each chunk by
/// `latency`, as a slow link does.
struct Throttle {
    address: SocketAddr,
    stop: Arc<AtomicBool>,
    connections: Arc<Mutex<Vec<TcpStream>>>,
    threads: Vec<JoinHandle<()>>,
}

impl Throttle {
    fn to(target: SocketAddr, rate: u64, latency: Duration) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
        listener.set_nonblocking(true).expect("non-blocking");
        let address = listener.local_addr().expect("an address");
        let stop = Arc::new(AtomicBool::new(false));
        let connections: Arc<Mutex<Vec<TcpStream>>> = Arc::default();
        let accept = thread::spawn({
            let (stop, connections) = (stop.clone(), connections.clone());
            move || {
                let mut pumps = Vec::new();
                while !stop.load(Ordering::SeqCst) {
                    let Ok((from, _)) = listener.accept() else {
                        thread::sleep(Duration::from_millis(5));
                        continue;
                    };
                    let _ = from.set_nonblocking(false);
                    let Ok(to) = TcpStream::connect(target) else {
                        continue;
                    };
                    let _ = (from.set_nodelay(true), to.set_nodelay(true));
                    for (source, sink) in [
                        (from.try_clone().unwrap(), to.try_clone().unwrap()),
                        (to.try_clone().unwrap(), from.try_clone().unwrap()),
                    ] {
                        pumps.extend(pump(source, sink, rate, latency));
                    }
                    let mut held = connections.lock().unwrap();
                    held.push(from);
                    held.push(to);
                }
                for handle in pumps {
                    let _ = handle.join();
                }
            }
        });
        Self {
            address,
            stop,
            connections,
            threads: vec![accept],
        }
    }
}

/// Moves bytes from `source` to `sink`: a reader stamps each chunk with its arrival and a writer sends it `latency` later,
/// no faster than `rate` bytes a second.
fn pump(
    mut source: TcpStream,
    mut sink: TcpStream,
    rate: u64,
    latency: Duration,
) -> Vec<JoinHandle<()>> {
    let (send, receive) = mpsc::channel::<(Instant, Vec<u8>)>();
    let reader = thread::spawn(move || {
        let mut buffer = [0_u8; 1024];
        while let Ok(count) = source.read(&mut buffer) {
            if count == 0
                || send
                    .send((Instant::now(), buffer[..count].to_vec()))
                    .is_err()
            {
                break;
            }
        }
    });
    let writer = thread::spawn(move || {
        let mut ready = Instant::now();
        while let Ok((arrived, chunk)) = receive.recv() {
            let now = Instant::now();
            let at = (arrived + latency).max(ready).max(now);
            thread::sleep(at - now);
            if sink.write_all(&chunk).is_err() {
                break;
            }
            ready = at + Duration::from_secs_f64(chunk.len() as f64 / rate as f64);
        }
        let _ = sink.shutdown(Shutdown::Both);
    });
    vec![reader, writer]
}

impl Drop for Throttle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        for connection in self.connections.lock().unwrap().drain(..) {
            let _ = connection.shutdown(Shutdown::Both);
        }
        for handle in self.threads.drain(..) {
            let _ = handle.join();
        }
    }
}

/// A host over loopback TCP with a painted desktop, and one granted peer.
struct TcpHost {
    desktop: Arc<Painted>,
    id: PeerId,
    address: SocketAddr,
    client: Identity,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl TcpHost {
    fn start(gui: GuiConfig) -> Self {
        let config = NodeConfig {
            link: LinkConfig {
                recheck: Span(Duration::from_millis(500)),
                ..LinkConfig::default()
            },
            gui,
            ..NodeConfig::default()
        };
        let identity = Identity::generate(Method::DEFAULT).expect("an identity");
        let id = identity.peer_id();
        let keys = Arc::new(MemoryKeys::new());
        let grants = Arc::new(MemoryGrants::new());
        let desktop = Arc::new(Painted::new());
        let node = Arc::new(
            Node::new(config.clone(), identity, keys.clone(), grants.clone())
                .expect("the node is built")
                .with_desktop(desktop.clone()),
        );
        let client = Identity::generate(Method::DEFAULT).expect("an identity");
        keys.accept(client.peer_id());
        grants.set(client.peer_id(), viewer());
        let entry = bohio::config::ListenConfig {
            endpoint: "tcp://127.0.0.1:0".to_owned(),
            ..bohio::config::ListenConfig::default()
        };
        let listening =
            listen::bind(&entry, &config.link.settings(), None).expect("the listener binds");
        let bound = listening.address().clone();
        let address = bound
            .to_string()
            .strip_prefix("tcp://")
            .expect("a tcp endpoint")
            .parse()
            .expect("an address");
        let stop = Arc::new(AtomicBool::new(false));
        let thread = thread::spawn({
            let stop = Arc::clone(&stop);
            move || {
                let _ = node.serve_listening(&listening, &stop);
            }
        });
        Self {
            desktop,
            id,
            address,
            client,
            stop,
            thread: Some(thread),
        }
    }

    fn connect(&self, through: SocketAddr) -> Connection {
        let proof = Proof::builder(self.client.clone())
            .responders(Trust::pinned([self.id]))
            .build()
            .expect("a proof");
        Connection::connect(
            &bohio_client::dial::Address::parse(&format!("tcp://{}", through)).expect("an address"),
            &Settings::default().opening(),
            &proof,
            &Settings::default(),
        )
        .expect("the link is up")
    }
}

impl Drop for TcpHost {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// What a watch of `seconds` measured.
#[derive(Debug, Default)]
struct Measured {
    updates: u64,
    bytes: u64,
    first_bytes: Vec<u64>,
    last_bytes: Vec<u64>,
    max_level: u32,
    last_level: u32,
    ack_ms: Vec<u64>,
    seconds: f64,
}

impl Measured {
    fn mean(bytes: &[u64]) -> f64 {
        bytes.iter().sum::<u64>() as f64 / bytes.len().max(1) as f64
    }

    fn describe(&self, label: &str) -> String {
        format!(
            "{label}: {:.1} updates/s, {:.0} bytes/update ({:.0} B/s), host ack delay {} ms, level {} (max {})",
            self.updates as f64 / self.seconds,
            self.bytes as f64 / self.updates.max(1) as f64,
            self.bytes as f64 / self.seconds,
            self.ack_ms.last().copied().unwrap_or(0),
            self.last_level,
            self.max_level,
        )
    }
}

/// Drives a watch of the noisy moving block for `seconds` through `address`.
fn measure(host: &TcpHost, address: SocketAddr, options: &Watch, seconds: u64) -> Measured {
    let connection = host.connect(address);
    let gui = Gui::open(&connection, &GuiRequest::new([Want::View])).expect("the stream opens");
    let painting = Arc::new(AtomicBool::new(true));
    let painter = thread::spawn({
        let (desktop, painting) = (host.desktop.clone(), painting.clone());
        move || {
            let mut step = 0_u32;
            while painting.load(Ordering::SeqCst) {
                step += 1;
                // A block of noise a photograph's worth of detail, moving.
                let left = (step * 3) % 150;
                desktop.paint_with(0, Rect::new(left, 20, 160, 120), |x, y| {
                    let hash =
                        (x + 1).wrapping_mul(2_654_435_761) ^ (y + step).wrapping_mul(40_503);
                    [hash as u8, (hash >> 8) as u8, (hash >> 16) as u8]
                });
                thread::sleep(Duration::from_millis(20));
            }
        }
    });
    gui.watch(options).unwrap();
    let mut measured = Measured::default();
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(seconds) {
        match gui.next_event(Some(Duration::from_millis(500))) {
            Ok(WatchEvent::Update(info)) => {
                measured.updates += 1;
                measured.bytes += info.bytes;
                if measured.first_bytes.len() < 3 {
                    measured.first_bytes.push(info.bytes);
                }
                measured.last_bytes.push(info.bytes);
                if measured.last_bytes.len() > 4 {
                    measured.last_bytes.remove(0);
                }
                measured.max_level = measured.max_level.max(info.header.level);
                measured.last_level = info.header.level;
                if let Some(ms) = info.header.ack_ms {
                    measured.ack_ms.push(ms);
                }
            }
            Ok(WatchEvent::Cursor(_) | WatchEvent::Told(_)) | Err(Error::Timeout) => {}
            Err(error) => panic!("the watch failed: {error:?}"),
        }
    }
    measured.seconds = started.elapsed().as_secs_f64();
    painting.store(false, Ordering::SeqCst);
    painter.join().unwrap();
    gui.close();
    measured
}

#[test]
fn a_slow_link_steps_the_ladder_down_and_a_fast_one_does_not() {
    // Local sanity check, not a measurement: the link is a relay on this machine.
    let host = TcpHost::start(GuiConfig {
        // A late acknowledgement is judged against the requested rate: 4 updates a second, 250 ms apart.
        ..config()
    });
    let options = Watch {
        fps: Some(4),
        encoding: Some(WatchEncoding::Jpeg),
        ..Watch::default()
    };
    // Control: the host reached directly.
    let fast = measure(&host, host.address, &options, 6);
    eprintln!("{}", fast.describe("direct"));
    // A link of 60 kB/s with 40 ms each way.
    let slow_link = Throttle::to(host.address, 60_000, Duration::from_millis(40));
    let slow = measure(&host, slow_link.address, &options, 14);
    eprintln!("{}", slow.describe("60 kB/s + 80 ms rtt"));
    eprintln!(
        "bytes per update, first three {:?}, last four {:?}",
        slow.first_bytes, slow.last_bytes
    );
    assert_eq!(fast.max_level, 0, "an unhindered link keeps full quality");
    assert!(fast.updates >= 10, "{fast:?}");
    assert!(
        slow.max_level >= 1,
        "the slow link never stepped down: {slow:?}"
    );
    assert!(
        Measured::mean(&slow.last_bytes) < Measured::mean(&slow.first_bytes),
        "updates did not get cheaper: {slow:?}"
    );
    // The host's own average of how late acknowledgements were stays bounded: two updates in flight, no queue.
    let worst = slow.ack_ms.iter().max().copied().unwrap_or(0);
    assert!(worst < 10_000, "{slow:?}");
}

#[test]
fn a_display_that_changes_size_between_state_polls_reshapes_the_watch() {
    // The state is polled far less often than the watch captures, so the capture finds the new size first.
    let gui_config = GuiConfig {
        state_interval: Span(Duration::from_secs(600)),
        ..config()
    };
    let world = world(gui_config, viewer());
    let gui = open(&world, &[Want::View]);
    gui.watch(&lossless(15)).unwrap();
    let (first, _) = update(&gui, Duration::from_secs(10)).expect("a key frame");
    assert!(first.key);
    world.desktop.resize(0, 200, 120);
    let (second, _) = update(&gui, Duration::from_secs(10)).expect("a key frame of the new size");
    assert!(second.key);
    let part = second.rects[0];
    assert_eq!((part.x, part.y, part.width, part.height), (0, 0, 200, 120));
    gui.unwatch().unwrap();
}

#[test]
fn input_does_not_wait_for_a_screen_that_stays_still() {
    let world = world(config(), viewer());
    let gui = Arc::new(open(&world, &[Want::View, Want::Input]));
    gui.watch(&lossless(15)).unwrap();
    until_equal(&gui, &world.desktop, 0);
    let watching = thread::spawn({
        let gui = gui.clone();
        move || gui.next_event(Some(Duration::from_secs(8)))
    });
    thread::sleep(Duration::from_millis(200));
    let started = Instant::now();
    let applied = gui.input(
        &[InputEvent::Move {
            display: None,
            x: 5,
            y: 5,
        }],
        Some(Duration::from_secs(5)),
    );
    let took = started.elapsed();
    // Whatever the answer was, the watch ends before the test does.
    world.desktop.paint(0, Rect::new(0, 0, 8, 8), [1, 2, 3]);
    let event = watching.join().unwrap();
    assert_eq!(applied, Ok(1), "after {took:?}");
    assert!(took < Duration::from_secs(2), "the input took {took:?}");
    assert!(matches!(event, Ok(WatchEvent::Update(_))), "{event:?}");
}

#[test]
fn a_viewer_that_repaints_only_what_it_is_told_keeps_up_while_input_is_sent() {
    let world = world(config(), viewer());
    let gui = Arc::new(open(&world, &[Want::View, Want::Input]));
    gui.watch(&lossless(60)).unwrap();
    let first = until_equal(&gui, &world.desktop, 0);
    assert!(first[0].0.key);
    let mut shown = gui.screen().unwrap().rgb;
    let typing = thread::spawn({
        let gui = gui.clone();
        move || {
            for step in 0..300 {
                let event = InputEvent::Move {
                    display: None,
                    x: step,
                    y: 7,
                };
                gui.input(&[event], Some(WAIT))
                    .expect("the input is applied");
            }
        }
    });
    let painting = thread::spawn({
        let desktop = world.desktop.clone();
        move || {
            for step in 0..40_u32 {
                // Each square is painted once, so an update that is not told is never made up for.
                let at = Rect::new((step % 10) * 32, (step / 10) * 48, 32, 48);
                desktop.paint(0, at, [step as u8, 200, 7]);
                thread::sleep(Duration::from_millis(10));
            }
        }
    });
    let until = Instant::now() + Duration::from_secs(10);
    while shown != world.desktop.pixels(0).2 || !typing.is_finished() || !painting.is_finished() {
        assert!(
            Instant::now() < until,
            "what the viewer shows never equalled the desktop"
        );
        let Some((header, _)) = update(&gui, Duration::from_millis(100)) else {
            continue;
        };
        let row = header.width as usize * 3;
        let screen = gui.screen().unwrap().rgb;
        for part in &header.rects {
            for y in part.y..part.y + part.height {
                let start = y as usize * row + part.x as usize * 3;
                let end = start + part.width as usize * 3;
                shown[start..end].copy_from_slice(&screen[start..end]);
            }
        }
    }
    typing.join().unwrap();
    painting.join().unwrap();
}

#[test]
fn an_answer_that_comes_after_its_caller_left_is_nobody_elses() {
    let world = world(config(), viewer());
    let gui = open(&world, &[Want::View, Want::Input]);
    let slow = [InputEvent::Wait { ms: 300 }];
    assert_eq!(
        gui.input(&slow, Some(Duration::from_millis(50))),
        Err(Error::Timeout)
    );
    // A refusal that comes late is not the watch's either.
    let nowhere = [InputEvent::Key {
        key: "no such key".to_owned(),
        action: KeyAction::Click,
    }];
    let _ = gui.input(&nowhere, Some(Duration::ZERO));
    let two = [
        InputEvent::Move {
            display: None,
            x: 1,
            y: 1,
        },
        InputEvent::Move {
            display: None,
            x: 2,
            y: 2,
        },
    ];
    assert_eq!(gui.input(&two, Some(WAIT)), Ok(2));
    gui.watch(&lossless(15)).unwrap();
    until_equal(&gui, &world.desktop, 0);
    let copy = gui.screen().unwrap();
    assert_eq!(
        gui.read_screen(|width, height, rgb| (width, height, rgb == copy.rgb)),
        Some((320, 200, true))
    );
}

fn everything() -> Grant {
    Grant::allowing([
        Permission::Info,
        Permission::GuiView,
        Permission::GuiClipboard,
        Permission::GuiSound,
    ])
}

#[test]
fn a_clipboard_goes_both_ways_in_every_format_it_has() {
    const HTML: &str = vocab::clipboard::HTML;
    const PNG: &str = vocab::clipboard::PNG;
    let world = provided_to("stream-clipboard", true, everything());
    let request = GuiRequest::new([Want::View, Want::Clipboard]);
    let gui = Gui::open(&world.link, &request).expect("the stream opens");
    // Larger than a frame, so it comes in pieces.
    let picture: Vec<u8> = (0..300_000_u32).map(|at| (at % 251) as u8).collect();
    world.screen.copy_items(
        vec![
            ClipboardItem::new(HTML, b"<b>hi</b>".to_vec()),
            ClipboardItem::new(PNG, picture.clone()),
        ],
        true,
    );
    let holds = gui.clipboard_formats(Some(WAIT)).unwrap();
    assert!(holds.private);
    let sizes: Vec<_> = holds
        .formats
        .iter()
        .map(|held| (held.format.as_str(), held.size))
        .collect();
    assert_eq!(sizes, [(HTML, Some(9)), (PNG, Some(300_000))]);
    let content = gui.clipboard_content(&[PNG, HTML], Some(WAIT)).unwrap();
    assert_eq!(content.revision, holds.revision);
    assert_eq!(content.items.len(), 2);
    let of = |format: &str| {
        let item = content.items.iter().find(|(name, _)| name == format);
        item.map(|(_, data)| data.as_slice())
    };
    assert_eq!(of(HTML), Some(&b"<b>hi</b>"[..]));
    assert!(of(PNG) == Some(&picture[..]), "the picture is another");

    let back: Vec<u8> = picture.iter().rev().copied().collect();
    let taken = gui
        .put_clipboard(&[(HTML, b""), (PNG, &back)], Some(WAIT))
        .unwrap();
    assert_eq!(taken, [HTML, PNG]);
    let content = gui.clipboard_content(&[PNG], Some(WAIT)).unwrap();
    assert!(content.items[0].1 == back, "the picture is another");

    // More than the host takes is refused, its bytes are left alone, and the stream goes on.
    let huge = vec![0; GuiConfig::default().clipboard_max_content + 1];
    let refused = gui.put_clipboard(&[(PNG, &huge)], Some(WAIT)).unwrap_err();
    assert!(
        matches!(&refused, Error::Remote(body) if body.code == ErrorCode::BadRequest),
        "{refused:?}"
    );
    assert_eq!(gui.clipboard_formats(Some(WAIT)).unwrap().formats.len(), 2);
}

/// What the watch tells next beside the picture.
fn told(gui: &Gui) -> ToldInfo {
    let until = Instant::now() + WAIT;
    loop {
        assert!(Instant::now() < until, "nothing was told");
        match gui.next_event(Some(Duration::from_millis(500))) {
            Ok(WatchEvent::Told(told)) => return told,
            Ok(_) | Err(Error::Timeout) => {}
            Err(error) => panic!("{error:?}"),
        }
    }
}

#[test]
fn what_happens_beside_the_picture_is_told_to_a_watch_that_asks() {
    let world = provided_to("stream-told", true, everything());
    let gui = Gui::open(&world.link, &GuiRequest::new([Want::View, Want::Clipboard]))
        .expect("the stream opens");
    assert!(gui.serves(NEWS) && gui.serves(REFRESH));
    let blind = Gui::open(&world.link, &GuiRequest::new([Want::View])).expect("the stream opens");
    let asks = Watch {
        tell: true,
        ..lossless(15)
    };
    gui.watch(&asks).unwrap();
    blind.watch(&lossless(15)).unwrap();
    // First how the pointer looks, which this desktop does not know.
    let first = told(&gui).pointer.expect("the pointer");
    assert!(!first.shape.known && first.rgba.is_empty());

    let mut model = PointerModel::default();
    (model.width, model.height, model.hot_x, model.hot_y) = (100, 90, 3, 4);
    let rgba: Vec<u8> = (0..100 * 90 * 4_u32).map(|at| (at % 251) as u8).collect();
    world.screen.set_pointer(model, rgba.clone());
    let seen = told(&gui).pointer.expect("the pointer");
    assert_eq!((seen.shape.width, seen.shape.height), (100, 90));
    assert_eq!((seen.shape.hot_x, seen.shape.hot_y), (3, 4));
    assert!(seen.shape.known && seen.rgba == rgba);

    world.screen.ring();
    assert!(told(&gui).bell);
    world.screen.copy("something");
    assert!(told(&gui).clipboard);
    world.screen.say(Notice {
        severity: vocab::severity::WARNING.to_owned(),
        code: "not_encrypted".to_owned(),
        text: "anybody on the way can read this".to_owned(),
    });
    let notice = told(&gui).notices.remove(0);
    assert_eq!(notice.code, "not_encrypted");
    assert_eq!(notice.text, "anybody on the way can read this");

    // Who did not ask is told nothing.
    loop {
        match blind.next_event(Some(Duration::from_millis(300))) {
            Ok(WatchEvent::Told(told)) => panic!("{told:?}"),
            Ok(_) => {}
            Err(Error::Timeout) => break,
            Err(error) => panic!("{error:?}"),
        }
    }
}

#[test]
fn a_display_gets_another_size_and_everything_comes_again_when_it_is_asked_for() {
    let world = provided("stream-resize", true);
    let request = GuiRequest::new([Want::View, Want::Input]);
    let gui = Gui::open(&world.link, &request).expect("the stream opens");
    assert!(gui.serves(RESIZE));
    gui.watch(&lossless(15)).unwrap();
    assert!(update(&gui, WAIT).expect("a key frame").0.key);
    gui.resize(None, 200, 120, Some(WAIT)).unwrap();
    let (next, _) = update(&gui, WAIT).expect("a key frame of the new size");
    assert!(next.key);
    assert_eq!((next.width, next.height), (200, 120));
    assert!(gui.resize(None, 0, 120, Some(WAIT)).is_err());

    while update(&gui, Duration::from_millis(300)).is_some() {}
    gui.refresh(Some(WAIT)).unwrap();
    assert!(update(&gui, WAIT).expect("the whole frame").0.key);

    let viewer = Gui::open(&world.link, &GuiRequest::new([Want::View])).expect("the stream opens");
    assert!(!viewer.serves(RESIZE));
    assert!(viewer.resize(None, 300, 200, Some(WAIT)).is_err());
}

#[test]
fn what_the_desktop_plays_is_heard_while_it_is_wanted_and_allowed() {
    let world = provided_to("stream-sound", true, everything());
    let silent = Gui::open(&world.link, &GuiRequest::new([Want::View])).expect("the stream opens");
    assert!(silent.listen(&[], Some(WAIT)).is_err());
    let request = GuiRequest::new([Want::View, Want::Sound]);
    let gui = Gui::open(&world.link, &request).expect("the stream opens");
    assert_eq!(world.screen.listeners(), 0);
    let info = Control::open(&world.link)
        .unwrap()
        .info(Some(WAIT))
        .unwrap();
    assert!(info.gui.sound && info.gui.clipboard_formats);

    let begins = gui.listen(&[], Some(WAIT)).unwrap();
    assert_eq!(begins.codec, vocab::sound::PCM_S16LE);
    assert_eq!((begins.rate, begins.channels), (48_000, 2));
    assert_eq!(world.screen.listeners(), 1);
    world.screen.play(&[[1, -2]; 480]);
    let SoundEvent::Piece(piece) = gui.next_sound(Some(WAIT)).unwrap() else {
        panic!("no sound");
    };
    assert_eq!((piece.frames, piece.dropped), (480, 0));
    assert_eq!(piece.data[..4], [1, 0, 0xfe, 0xff]);
    assert_eq!(piece.data.len(), 480 * 4);

    // Requests are answered while it plays.
    gui.watch(&lossless(15)).unwrap();
    assert!(update(&gui, WAIT).is_some());

    gui.hush(Some(WAIT)).unwrap();
    assert_eq!(world.screen.listeners(), 0);
    world.screen.play(&[[3, 3]; 480]);
    assert_eq!(
        gui.next_sound(Some(Duration::from_millis(200))),
        Err(Error::Timeout)
    );

    // A grant that no longer allows it ends the stream, and with it the listening.
    gui.listen(&[], Some(WAIT)).unwrap();
    world.host.grants.set(world.client.id, viewer());
    let until = Instant::now() + WAIT;
    while world.screen.listeners() > 0 {
        assert!(Instant::now() < until, "somebody still listens");
        thread::sleep(Duration::from_millis(20));
    }
    assert!(Gui::open(&world.link, &request).is_err());
}

/// A coded picture of `length` bytes that no two times share.
fn coded(at_us: u64, key: bool, length: u32) -> VideoPacket {
    let mut state = (at_us as u32) | 1;
    let data = (0..length)
        .map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 24) as u8
        })
        .collect();
    VideoPacket {
        at_us,
        key,
        data: Bytes(data),
    }
}

fn packet(gui: &Gui) -> (bohio_proto::gui::VideoPacket, Vec<u8>) {
    match gui.next_video(Some(WAIT)) {
        Ok(VideoEvent::Packet(packet, bytes)) => (packet, bytes),
        other => panic!("no packet: {other:?}"),
    }
}

#[test]
fn the_video_of_a_source_arrives_byte_for_byte_with_its_times() {
    const H264: &str = vocab::video::H264;
    let world = provided_to("stream-video", true, everything());
    let gui = Gui::open(&world.link, &GuiRequest::new([Want::View])).expect("the stream opens");
    let info = Control::open(&world.link)
        .unwrap()
        .info(Some(WAIT))
        .unwrap();
    assert!(info.gui.video);
    let refused = gui.view(None, &["av1"], Some(WAIT));
    assert!(matches!(&refused, Err(Error::Remote(body)) if body.code == ErrorCode::Unsupported));
    assert!(gui.want_key(Some(WAIT)).is_err());

    let begins = gui.view(None, &["av1", H264], Some(WAIT)).unwrap();
    assert_eq!(
        (&*begins.codec, begins.width, begins.height),
        (H264, 320, 200)
    );
    assert_eq!(begins.framing.as_deref(), Some(vocab::video::ANNEX_B));
    // The first is larger than a frame, one is empty.
    let sent = [
        coded(0, true, 700_000),
        coded(16_667, false, 900),
        coded(33_333, false, 0),
    ];
    for one in &sent {
        world.screen.film(one);
    }
    for (number, one) in (1..).zip(&sent) {
        let (header, bytes) = packet(&gui);
        assert_eq!((header.packet, header.dropped), (number, 0));
        assert_eq!((header.at_us, header.key), (one.at_us, one.key));
        assert!(bytes == one.data.0, "packet {number} arrived changed");
    }

    // Requests are answered while it plays, and a watch goes on beside it.
    gui.want_key(Some(WAIT)).unwrap();
    assert_eq!(world.screen.viewers(), (1, 1));
    gui.watch(&lossless(15)).unwrap();
    assert!(update(&gui, WAIT).is_some());

    let mut turned = VideoFormat::new(H264, 200, 320);
    turned.setup = Some(Bytes(vec![1, 2, 3]));
    world.screen.film_as(&turned);
    world.screen.film(&coded(50_000, true, 10));
    let Ok(VideoEvent::Begins(begins)) = gui.next_video(Some(WAIT)) else {
        panic!("the format did not change");
    };
    assert_eq!((begins.width, begins.height), (200, 320));
    assert_eq!(begins.setup, [1, 2, 3]);
    assert!(packet(&gui).0.key);

    gui.stop_viewing(Some(WAIT)).unwrap();
    assert_eq!(world.screen.viewers().0, 0);
    gui.view(None, &[H264], Some(WAIT)).unwrap();
    world.screen.film(&coded(0, true, 5));
    assert_eq!(packet(&gui).0.packet, 5);
    world.screen.end(Ending {
        why: "closed".to_owned(),
        text: None,
    });
    assert_eq!(
        gui.next_video(Some(WAIT)),
        Ok(VideoEvent::Over(Some("closed".to_owned())))
    );
}

#[test]
fn a_viewer_that_falls_behind_goes_on_at_a_key() {
    let world = provided_to("stream-video-slow", true, everything());
    let gui = Gui::open(&world.link, &GuiRequest::new([Want::View])).expect("the stream opens");
    gui.view(None, &[vocab::video::H264], Some(WAIT)).unwrap();
    world.screen.film(&coded(0, true, 10));
    // Nobody takes it, so after a second the host reads no more and the source lets go of what waits.
    thread::sleep(Duration::from_millis(1500));
    for at in 1..=20 {
        world.screen.film(&coded(at, false, 10));
    }
    let mut last = packet(&gui).0;
    assert!(last.key);
    thread::sleep(Duration::from_millis(300));
    world.screen.film(&coded(100, true, 10));
    let until = Instant::now() + WAIT;
    while last.at_us != 100 {
        assert!(Instant::now() < until, "the key did not come");
        let next = packet(&gui).0;
        assert!(next.key || next.packet == last.packet + 1);
        last = next;
    }
    assert!(last.key && last.dropped > 0, "{last:?}");
    assert!(world.screen.viewers().1 > 0, "nobody asked for a key");
}
