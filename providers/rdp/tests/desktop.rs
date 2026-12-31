//! The provider against a machine in the test's own process.

mod machine;

use std::net::{Ipv4Addr, TcpListener};
use std::time::{Duration, Instant};

use bohio_api::contract::{ContractSettings, desktop};
use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::guatiao::{Secret, Status};
use bohio_api::model::{DesktopNews, DesktopOpen, InputModel, RectModel};
use bohio_api::sign_in::SharedPassword;
use bohio_api::testing::{FakeAnswer, FakeAsker};
use bohio_api::vocab::{self, desktop as word, ending, input, pixels};
use bohio_api::{Asker, DesktopSession, DesktopSource, Interval, SoundWanted};
use bohio_rdp::{Rdp, RdpConfig};
use ironrdp_egfx::server::GraphicsPipelineServer;
use ironrdp_pdu::geometry::ExclusiveRectangle;
use ironrdp_server::{DisplayUpdate, RGBAPointer};

use machine::{GROUND, Machine, Options, PASSWORD, USER, WAIT, paint};

type Session = Object<dyn DesktopSession>;

const RED: [u8; 4] = [10, 20, 220, 255];

fn settings(machine: &Machine) -> RdpConfig {
    let mut config = RdpConfig::at("127.0.0.1");
    config.port = machine.port;
    config.user = Some(USER.to_owned());
    config.password = Some(Secret::new(PASSWORD.to_owned()));
    config.fingerprint = Some(machine.fingerprint.clone());
    (config.width, config.height) = (640, 480);
    config
}

fn source(config: RdpConfig) -> Rdp {
    Rdp::try_from(config).expect("settings")
}

fn open(config: RdpConfig) -> Session {
    source(config).open().expect("a session")
}

fn asked(config: RdpConfig, asker: Object<dyn Asker>) -> Result<Session, ProviderError> {
    source(config).open_with(DesktopOpen::default(), asker)
}

fn failed(result: Result<Session, ProviderError>) -> ProviderError {
    match result {
        Ok(_) => panic!("a session was opened"),
        Err(why) => why,
    }
}

/// Reads news until `enough` of one of them.
fn news(session: &Session, enough: impl Fn(&DesktopNews) -> bool) -> DesktopNews {
    let until = Instant::now() + WAIT;
    loop {
        let news = session.news(200).expect("news");
        if enough(&news) {
            return news;
        }
        assert!(Instant::now() < until, "the news never came");
        assert!(news.ended.is_none(), "it ended: {:?}", news.ended);
    }
}

fn until(what: &str, mut holds: impl FnMut() -> bool) {
    let until = Instant::now() + WAIT;
    while !holds() {
        assert!(Instant::now() < until, "{what} never came");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The pixel at `x`, `y`: blue, green, red and opacity.
fn pixel(session: &Session, x: u64, y: u64) -> [u8; 4] {
    let region = RectModel {
        x,
        y,
        width: 1,
        height: 1,
    };
    let mut pixel = [0; 4];
    session
        .read_pixels("main", Some(region), pixels::BGRA8, 4, &mut pixel)
        .expect("a pixel");
    pixel
}

fn event(kind: &str, set: impl FnOnce(&mut InputModel)) -> InputModel {
    let mut event = InputModel {
        kind: kind.to_owned(),
        ..InputModel::default()
    };
    set(&mut event);
    event
}

fn connections(machine: &Machine) -> usize {
    let lines = machine.log().lines();
    lines.iter().filter(|line| *line == "connection").count()
}

#[test]
fn a_right_password_signs_in_and_what_changes_is_told() {
    let machine = Machine::new();
    let session = open(settings(&machine));
    let state = session.state().unwrap();
    let display = &state.displays[0];
    assert_eq!(
        (display.id.as_str(), display.width, display.height),
        ("main", 640, 480)
    );
    let first = news(&session, |news| !news.changed.is_empty());
    assert_eq!(first.changed[0].area.width, 640);
    until("the first picture", || pixel(&session, 639, 479) == GROUND);

    session.news(0).unwrap();
    machine.show(paint(32, 64, 16, 8, RED));
    let changed = news(&session, |news| !news.changed.is_empty());
    let area = &changed.changed[0].area;
    assert_eq!(
        (area.x, area.y, area.width, area.height),
        (32, 64, 16, 8),
        "{:?}",
        changed.changed
    );
    assert_eq!(pixel(&session, 32, 64), RED);
    assert_eq!(pixel(&session, 47, 71), RED);
    assert_eq!(pixel(&session, 48, 71), GROUND);

    let mut rgb = vec![0; 640 * 480 * 3];
    let header = session.capture("main", None, &mut rgb).unwrap();
    assert_eq!((header.width, header.height), (640, 480));
    assert_eq!(rgb[(64 * 640 + 32) * 3..][..3], [RED[2], RED[1], RED[0]]);
    assert_eq!(connections(&machine), 1);
}

#[test]
fn the_codec_it_offers_is_decoded() {
    let machine = Machine::with(Options {
        codec: true,
        ..Options::default()
    });
    let session = open(settings(&machine));
    let near = |colour: [u8; 4]| {
        let ground = colour.iter().zip(GROUND);
        ground.into_iter().all(|(a, b)| a.abs_diff(b) <= 8)
    };
    until("the first picture", || near(pixel(&session, 100, 100)));
}

fn with_graphics() -> Machine {
    Machine::with(Options {
        graphics: true,
        ..Options::default()
    })
}

/// Fills a rectangle of the surface in a frame of its own.
fn fill(
    server: &mut GraphicsPipelineServer,
    surface: u16,
    (left, top, width, height): (u16, u16, u16, u16),
    colour: [u8; 4],
) {
    let bytes = colour.repeat(usize::from(width) * usize::from(height));
    let region = ExclusiveRectangle {
        left,
        top,
        right: left + width,
        bottom: top + height,
    };
    server
        .try_send_uncompressed_region(surface, &bytes, region, 0)
        .expect("a frame");
}

/// A desktop of this size, all of one colour: what a server draws first, and again for another size.
fn set_up(machine: &Machine, width: u16, height: u16, colour: [u8; 4]) -> u16 {
    let mut surface = 0;
    machine.draw(|server| {
        server.resize(width, height);
        surface = server.create_surface(width, height).expect("a surface");
        assert!(server.map_surface_to_output(surface, 0, 0));
        fill(server, surface, (0, 0, width, height), colour);
    });
    surface
}

#[test]
fn what_is_drawn_through_the_graphics_pipeline_is_the_picture() {
    let machine = with_graphics();
    let session = open(settings(&machine));
    machine.log().has("graphics ready");
    let lines = machine.log().lines();
    let offered: Vec<_> = lines
        .iter()
        .filter(|line| line.starts_with("graphics offered"))
        .collect();
    assert!(!offered.is_empty());
    for each in offered {
        let v8 = each.contains("(V8");
        assert!(!each.contains("AVC420_ENABLED"), "{each}");
        assert!(v8 || each.contains("AVC_DISABLED"), "{each}");
    }
    until("the first picture", || pixel(&session, 639, 479) == GROUND);

    // The whole desktop in one message of more than a megabyte.
    let surface = set_up(&machine, 640, 480, RED);
    until("the drawn picture", || pixel(&session, 639, 479) == RED);

    // The picture is there a moment before the news of it, which is still to come.
    until("the small change by itself", || {
        machine.draw(|server| fill(server, surface, (32, 64, 16, 8), GROUND));
        let news = session.news(200).unwrap();
        let areas = news.changed.iter().map(|each| &each.area);
        areas
            .map(|a| (a.x, a.y, a.width, a.height))
            .eq([(32, 64, 16, 8)])
    });
    assert_eq!(pixel(&session, 47, 71), GROUND);
    assert_eq!(pixel(&session, 48, 71), RED);
    machine.log().has("graphics acknowledged 1");

    set_up(&machine, 800, 600, GROUND);
    until("the other size", || {
        session.state().unwrap().displays[0].width == 800
    });
    until("its picture", || pixel(&session, 799, 599) == GROUND);
    assert_eq!(connections(&machine), 1);
}

#[test]
fn without_the_setting_the_picture_comes_the_old_way() {
    let machine = with_graphics();
    let mut config = settings(&machine);
    config.graphics = false;
    let session = open(config);
    until("the first picture", || pixel(&session, 639, 479) == GROUND);
    machine.show(paint(32, 64, 16, 8, RED));
    until("the change", || pixel(&session, 32, 64) == RED);
    let lines = machine.log().lines();
    assert!(
        !lines.iter().any(|line| line.starts_with("graphics")),
        "{lines:?}"
    );
}

#[test]
fn a_wrong_password_is_told_as_such_and_not_tried_again() {
    let machine = Machine::new();
    let mut config = settings(&machine);
    config.password = Some(Secret::new("wrong".to_owned()));
    let why = failed(source(config).open());
    assert_eq!(why.status, Status::GUATIAO_ERR_REFUSED, "{why}");
    let why = why.to_string();
    assert!(why.contains("password"), "{why}");
    assert!(!why.contains("wrong\""), "{why}");
    machine.log().has("ended");
    assert_eq!(connections(&machine), 1);
}

#[test]
fn a_shared_password_that_was_refused_is_not_sent_again() {
    let machine = Machine::new();
    let shared = SharedPassword::new(Some(Secret::new("wrong".to_owned())));
    let source = Rdp::with_password(settings(&machine), shared.clone()).expect("settings");
    let why = failed(source.open());
    assert_eq!(why.status, Status::GUATIAO_ERR_REFUSED, "{why}");
    assert!(shared.refusal().is_some(), "{why}");
    machine.log().has("ended");
    let again = failed(source.open());
    assert!(again.to_string().contains("not sent again"), "{again}");
    assert_eq!(connections(&machine), 1);
}

#[test]
fn another_password_is_asked_for_after_a_wrong_one() {
    let machine = Machine::new();
    let mut config = settings(&machine);
    config.password = Some(Secret::new("wrong".to_owned()));
    let (asker, questions) = FakeAsker::answering("me", |_| {
        FakeAnswer::Fills(vec![
            ("username", USER.to_owned()),
            ("password", PASSWORD.to_owned()),
        ])
    });
    let _session = asked(config, asker).expect("a session");
    let asked = questions.asked();
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(asked[0].kind, vocab::ask::PASSWORD);
    assert_eq!(connections(&machine), 2);
}

#[test]
fn three_wrong_passwords_end_it() {
    let machine = Machine::new();
    let mut config = settings(&machine);
    config.password = None;
    let (asker, questions) = FakeAsker::answering("me", |_| {
        FakeAnswer::Fills(vec![
            ("username", USER.to_owned()),
            ("password", "still wrong".to_owned()),
        ])
    });
    let why = failed(asked(config, asker));
    assert_eq!(why.status, Status::GUATIAO_ERR_REFUSED, "{why}");
    assert!(!why.to_string().contains("still wrong"), "{why}");
    assert_eq!(questions.asked().len(), 3);
}

#[test]
fn a_certificate_nobody_knows_is_refused_before_any_password() {
    let machine = Machine::new();
    let mut config = settings(&machine);
    config.fingerprint = None;
    let why = failed(source(config.clone()).open());
    assert_eq!(why.status, Status::GUATIAO_ERR_REFUSED, "{why}");
    assert!(why.to_string().contains(&machine.fingerprint), "{why}");

    config.password = None;
    let (asker, questions) =
        FakeAsker::answering("me", |_| FakeAnswer::Ends(vocab::ask::CANCELLED));
    let why = failed(asked(config, asker));
    assert_eq!(why.status, Status::GUATIAO_ERR_REFUSED, "{why}");
    assert_eq!(questions.kinds(), [vocab::ask::IDENTITY]);
}

#[test]
fn a_certificate_somebody_trusts_opens_and_the_password_is_asked_then() {
    let machine = Machine::new();
    let mut config = settings(&machine);
    (config.fingerprint, config.password) = (None, None);
    let (asker, questions) = FakeAsker::answering("me", |question| {
        if question.kind == vocab::ask::IDENTITY {
            FakeAnswer::Trusts
        } else {
            FakeAnswer::Fills(vec![("password", PASSWORD.to_owned())])
        }
    });
    let _session = asked(config, asker).expect("a session");
    assert_eq!(
        questions.kinds(),
        [vocab::ask::IDENTITY, vocab::ask::PASSWORD]
    );
    let shown = questions.asked()[0].identity.clone().expect("an identity");
    assert_eq!(shown.fingerprint, machine.fingerprint);
}

#[test]
fn a_machine_with_another_certificate_than_pinned_gets_no_password() {
    let machine = Machine::new();
    let mut config = settings(&machine);
    config.fingerprint = Some(format!("sha256:{}", "0".repeat(64)));
    let (asker, questions) = FakeAsker::answering("me", |_| FakeAnswer::Trusts);
    let why = failed(asked(config, asker));
    assert_eq!(why.status, Status::GUATIAO_ERR_REFUSED, "{why}");
    assert!(why.to_string().contains("known"), "{why}");
    assert!(questions.asked().is_empty());
}

#[test]
fn without_a_check_nothing_is_asked() {
    let machine = Machine::new();
    let mut config = settings(&machine);
    config.fingerprint = None;
    config.tls = "insecure".to_owned();
    open(config);
}

#[test]
fn keys_and_the_pointer_reach_the_machine() {
    let machine = Machine::new();
    let session = open(settings(&machine));
    let key = |name: &str| {
        let name = name.to_owned();
        event(input::KEY, |e| e.key = Some(name))
    };
    let events = vec![
        event(input::KEY, |e| e.scan_code = Some(0xE048)),
        key("a"),
        event(input::TEXT, |e| e.text = Some("é".to_owned())),
        event(input::MOVE, |e| (e.x, e.y) = (Some(10), Some(20))),
        event(input::BUTTON, |e| e.button = Some("right".to_owned())),
        event(input::BUTTON, |e| e.button = Some("back".to_owned())),
        event(input::SCROLL, |e| (e.dy, e.dx) = (1, -1)),
        event(input::KEY, |e| {
            (e.scan_code, e.action) = (Some(0x2A), Some("press".to_owned()));
        }),
    ];
    let count = events.len() as u64;
    assert_eq!(session.input(events).unwrap(), count);
    let shift = "key Pressed { code: 42, extended: false, extended1: false }";
    let lines = machine
        .log()
        .until(|lines| lines.iter().any(|l| l == shift));
    let got: Vec<&str> = lines
        .iter()
        .map(String::as_str)
        .filter(|line| line.starts_with("key") || line.starts_with("mouse"))
        .filter(|line| !line.contains("Synchronize"))
        .collect();
    assert_eq!(
        got,
        [
            "key Pressed { code: 72, extended: true, extended1: false }",
            "key Released { code: 72, extended: true, extended1: false }",
            "key Pressed { code: 30, extended: false, extended1: false }",
            "key Released { code: 30, extended: false, extended1: false }",
            "key UnicodePressed(233)",
            "key UnicodeReleased(233)",
            "mouse Move { x: 10, y: 20 }",
            "mouse Button { x: 10, y: 20, button: Right, pressed: true }",
            "mouse Button { x: 10, y: 20, button: Right, pressed: false }",
            "mouse Button { x: 10, y: 20, button: X1, pressed: true }",
            "mouse Button { x: 10, y: 20, button: X1, pressed: false }",
            "mouse VerticalScroll { value: -120 }",
            "mouse HorizontalScroll { value: -120 }",
            shift,
        ]
    );

    // Whatever is down when the session ends is let go of.
    drop(session);
    machine
        .log()
        .has("key Released { code: 42, extended: false");
}

#[test]
fn a_long_text_goes_in_portions_and_arrives_whole() {
    let machine = Machine::new();
    let session = open(settings(&machine));
    let text: String = ('\u{100}'..'\u{180}').cycle().take(1000).collect();
    let typed = event(input::TEXT, |e| e.text = Some(text.clone()));
    let started = Instant::now();
    session.input(vec![typed]).unwrap();
    let arrived = |lines: &[String]| -> Vec<u16> {
        let codes = lines
            .iter()
            .filter_map(|line| line.strip_prefix("key UnicodePressed("));
        codes
            .filter_map(|code| code.strip_suffix(')')?.parse().ok())
            .collect()
    };
    let lines = machine.log().until(|lines| arrived(lines).len() >= 1000);
    // 2000 events, 32 at once and 10 ms apart.
    assert!(started.elapsed() > Duration::from_millis(500));
    assert_eq!(arrived(&lines), text.encode_utf16().collect::<Vec<_>>());
}

#[test]
fn a_session_that_only_watches_takes_nothing() {
    let machine = Machine::new();
    let mut request = DesktopOpen::default();
    request.view_only = true;
    (request.width, request.height) = (Some(801), Some(601));
    let session = source(settings(&machine))
        .open_with(request, Asker::into_object(bohio_api::ask::Nobody))
        .unwrap();
    let state = session.state().unwrap();
    assert!(state.lacks.iter().any(|lack| lack == word::INPUT));
    assert_eq!(
        (state.displays[0].width, state.displays[0].height),
        (800, 601)
    );
    let why = session.input(vec![event(input::MOVE, |_| {})]).unwrap_err();
    assert_eq!(why.status, Status::GUATIAO_ERR_UNSUPPORTED);
    let why = session.set_clipboard_text("no").unwrap_err();
    assert_eq!(why.status, Status::GUATIAO_ERR_UNSUPPORTED);
}

#[test]
fn text_crosses_the_clipboard_both_ways_when_it_is_wanted() {
    let machine = Machine::new();
    let session = open(settings(&machine));
    machine.log().has("clipboard offered");

    machine.copy("first line\r\nsecond");
    news(&session, |news| news.clipboard);
    assert!(
        !machine
            .log()
            .lines()
            .iter()
            .any(|line| line.starts_with("clipboard wanted"))
    );
    assert_eq!(session.clipboard_text().unwrap(), "first line\nsecond");
    machine.log().has("clipboard wanted 13");

    session.set_clipboard_text("from\nhere").unwrap();
    machine.log().has("clipboard offered [13]");
    assert_eq!(session.clipboard_text().unwrap(), "from\nhere");
    machine.paste();
    assert_eq!(
        machine.log().has("clipboard data"),
        "clipboard data \"from\\r\\nhere\""
    );
}

fn sound_is_heard(dynamic: bool) {
    let machine = Machine::with(Options {
        sound_over_dynamic: dynamic,
        ..Options::default()
    });
    let mut config = settings(&machine);
    config.sound = true;
    let session = open(config);
    let listener = session.sound(SoundWanted::default()).unwrap();
    let format = listener.format().unwrap();
    assert_eq!((format.rate, format.channels), (44_100, 2));
    machine.log().has("sound started");

    let samples: Vec<u8> = (0..=255).cycle().take(4096).collect();
    let mut heard = Vec::new();
    until("the sound", || {
        // The channel may not be open at the first try.
        machine.play(samples.clone());
        for packet in listener.read(100).unwrap().packets {
            heard.extend(packet.data.0);
        }
        heard.len() >= samples.len()
    });
    assert_eq!(heard[..samples.len()], samples);
    assert!(
        !session
            .state()
            .unwrap()
            .lacks
            .iter()
            .any(|l| l == word::SOUND)
    );
}

#[test]
fn sound_is_heard_over_the_static_channel() {
    sound_is_heard(false);
}

#[test]
fn sound_is_heard_over_the_dynamic_channel() {
    sound_is_heard(true);
}

#[test]
fn sound_that_was_not_asked_for_is_not_there() {
    let machine = Machine::new();
    let session = open(settings(&machine));
    assert!(
        session
            .state()
            .unwrap()
            .lacks
            .iter()
            .any(|l| l == word::SOUND)
    );
    let why = session.sound(SoundWanted::default()).err().unwrap();
    assert_eq!(why.status, Status::GUATIAO_ERR_UNSUPPORTED);
}

#[test]
fn another_size_is_asked_for_once_the_machine_takes_it() {
    let machine = Machine::new();
    let session = open(settings(&machine));
    assert_eq!(session.resize("main", 640, 480).unwrap(), word::DONE);
    until("the display control channel", || {
        !session
            .state()
            .unwrap()
            .lacks
            .iter()
            .any(|l| l == word::RESIZE)
    });
    session.news(0).unwrap();
    assert_eq!(session.resize("main", 801, 601).unwrap(), word::LATER);
    machine.log().has("layout 800x601");
    news(&session, |news| {
        news.changed
            .iter()
            .any(|each| each.area.width == 800 && each.area.height == 601)
    });
    let state = session.state().unwrap();
    assert_eq!(
        (state.displays[0].width, state.displays[0].height),
        (800, 601)
    );
    assert_eq!(pixel(&session, 799, 600), GROUND);
}

#[test]
fn the_pointers_picture_is_told_apart_from_the_screen() {
    let machine = Machine::new();
    let session = open(settings(&machine));
    assert!(session.pointer_picture(&mut []).unwrap().is_none());

    // The test server puts these on the wire as they are: blue first, the lowest row first.
    let row = |pixel: [u8; 4]| pixel.repeat(2);
    let sent = [row([1, 2, 3, 255]), row([4, 5, 6, 255])].concat();
    let picture = [row([6, 5, 4, 255]), row([3, 2, 1, 255])].concat();
    machine.show(DisplayUpdate::RGBAPointer(RGBAPointer {
        cache_index: 0,
        width: 2,
        height: 2,
        hot_x: 1,
        hot_y: 1,
        data: sent,
    }));
    news(&session, |news| news.pointer);
    let mut room = [0; 16];
    let model = session.pointer_picture(&mut room).unwrap().unwrap();
    assert_eq!(
        (model.width, model.height, model.hot_x, model.hot_y),
        (2, 2, 1, 1)
    );
    assert_eq!(room.to_vec(), picture);

    machine.show(DisplayUpdate::HidePointer);
    news(&session, |news| news.pointer);
    assert_eq!(session.pointer_picture(&mut []).unwrap().unwrap().width, 0);

    machine.show(DisplayUpdate::DefaultPointer);
    news(&session, |news| news.pointer);
    assert!(session.pointer_picture(&mut []).unwrap().is_none());
}

#[test]
fn a_machine_that_goes_away_ends_the_session() {
    let machine = Machine::new();
    let session = open(settings(&machine));
    machine.cut();
    let until = Instant::now() + WAIT;
    let ended = loop {
        if let Some(ended) = session.news(200).unwrap().ended {
            break ended;
        }
        assert!(Instant::now() < until, "the end never came");
    };
    assert_eq!(ended.why, ending::LOST, "{ended:?}");
    until_gone(&session);
}

fn until_gone(session: &Session) {
    until("the refusal of input", || {
        session.input(vec![event(input::MOVE, |_| {})]).is_err()
    });
}

#[test]
fn closing_does_not_wait_for_a_machine_that_stalls() {
    let machine = Machine::new();
    let session = open(settings(&machine));
    machine.stall(Duration::from_secs(20));
    std::thread::sleep(Duration::from_millis(200));
    // More than the connection holds, so that a write stands.
    let text = "x".repeat(60_000);
    for _ in 0..40 {
        let typed = vec![event(input::TEXT, |e| e.text = Some(text.clone()))];
        if session.input(typed).is_err() {
            break;
        }
    }
    let started = Instant::now();
    drop(session);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn a_machine_that_never_answers_is_given_up_on() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let mut config = RdpConfig::at("127.0.0.1");
    config.port = listener.local_addr().unwrap().port();
    config.user = Some(USER.to_owned());
    config.password = Some(Secret::new(PASSWORD.to_owned()));
    config.connect_timeout = Interval::from_secs(1);
    let started = Instant::now();
    let why = failed(source(config).open());
    assert!(why.to_string().contains("in time"), "{why}");
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[test]
fn it_is_a_desktop_as_the_contract_has_it() {
    let machine = Machine::new();
    desktop(&source(settings(&machine)), &ContractSettings::default());
}

#[test]
fn the_domain_may_come_with_the_name_or_apart() {
    let machine = Machine::new();
    let ways = [
        ("ATTIC\\ana", None),
        ("ana@attic.example", None),
        ("ana", Some("ATTIC")),
        ("ATTIC\\ana", Some("ELSEWHERE")),
    ];
    for (user, domain) in ways {
        let mut config = settings(&machine);
        config.user = Some(user.to_owned());
        config.domain = domain.map(str::to_owned);
        let opened = source(config).open();
        assert!(opened.is_ok(), "{user} with {domain:?}: {:?}", opened.err());
    }
}

#[test]
fn kerberos_to_an_address_goes_on_with_ntlm_and_says_so() {
    let machine = Machine::new();
    let mut config = settings(&machine);
    config.auth = "kerberos".to_owned();
    // Nothing is sent there: a ticket is for a name.
    config.kdc = Some("127.0.0.1:1".to_owned());
    let session = open(config);
    let told = news(&session, |news| !news.notices.is_empty());
    assert_eq!(told.notices[0].code, "kerberos_to_address");
}

/// Writes the picture of `session` to `file` as a PPM and answers how many of its pixels are not black.
fn picture(session: &Session, file: Option<&str>) -> usize {
    let state = session.state().unwrap();
    let (width, height) = (state.displays[0].width, state.displays[0].height);
    let mut pixels = vec![0; usize::try_from(width * height * 3).unwrap()];
    session.capture("main", None, &mut pixels).unwrap();
    if let Some(file) = file {
        let mut all = format!("P6 {width} {height} 255\n").into_bytes();
        all.extend(&pixels);
        std::fs::write(file, all).unwrap();
    }
    let pixels = pixels.as_chunks::<3>().0;
    pixels.iter().filter(|pixel| **pixel != [0; 3]).count()
}

/// Reads news for `time`, telling what is not a change of the picture, and answers how many of those there were.
fn follow(session: &Session, time: Duration) -> usize {
    let until = Instant::now() + time;
    let mut changes = 0;
    while Instant::now() < until {
        let news = session.news(200).unwrap();
        changes += news.changed.len();
        for notice in &news.notices {
            println!("told: {} {}", notice.code, notice.text);
        }
        assert!(news.ended.is_none(), "it ended: {:?}", news.ended);
    }
    changes
}

/// Runs `command` from Windows' own box for that. `typed` is asked to look before it is run.
fn run(session: &Session, command: &str, typed: impl FnOnce()) {
    let key = |code: u64, action: &str| {
        let action = action.to_owned();
        event(input::KEY, |e| {
            (e.scan_code, e.action) = (Some(code), Some(action));
        })
    };
    let (windows, r, enter) = (0xE05B, 0x13, 0x1C);
    let keys = vec![
        key(windows, "press"),
        key(r, "click"),
        key(windows, "release"),
    ];
    session.input(keys).unwrap();
    // A session that is new takes its time to show the box.
    follow(session, Duration::from_secs(10));
    let text = event(input::TEXT, |e| e.text = Some(command.to_owned()));
    session.input(vec![text]).unwrap();
    follow(session, Duration::from_secs(3));
    typed();
    session.input(vec![key(enter, "click")]).unwrap();
}

/// A look at a real machine, `RDP_HOST`, as `RDP_USER` of `RDP_DOMAIN` with `RDP_PASSWORD`, which is tried once. Its
/// pictures go to files that begin with `RDP_PICTURE`, as PPMs. With `RDP_TRY` it also types, copies, listens and asks for
/// another size, and signs out.
#[test]
#[ignore = "it needs a machine"]
fn a_real_machine_shows_its_desktop() {
    let from = |name: &str| std::env::var(name).ok().filter(|text| !text.is_empty());
    let mut config = RdpConfig::at(&from("RDP_HOST").expect("RDP_HOST names it"));
    config.user = from("RDP_USER");
    config.domain = from("RDP_DOMAIN");
    config.password = from("RDP_PASSWORD").map(Secret::new);
    config.sound = true;
    config.graphics = from("RDP_GRAPHICS").is_none_or(|word| word != "off");
    (config.width, config.height) = (1280, 800);
    // Another password is never given: an account can be locked after a few.
    let (asker, questions) = FakeAsker::answering("ana", |question| {
        if question.identity.is_some() {
            FakeAnswer::Trusts
        } else {
            FakeAnswer::Fills(Vec::new())
        }
    });
    let began = Instant::now();
    let session = asked(config, asker);
    for question in questions.asked() {
        println!("asked: {} {:?}", question.title, question.detail);
    }
    let session = session.unwrap_or_else(|why| panic!("no session: {why}"));
    println!("open after {:?}", began.elapsed());
    let shot = |name: &str| {
        let file = from("RDP_PICTURE").map(|begin| format!("{begin}{name}.ppm"));
        println!("{name}: {} pixels lit", picture(&session, file.as_deref()));
    };
    println!("{} changes", follow(&session, Duration::from_secs(25)));
    shot("first");
    println!("lacks: {:?}", session.state().unwrap().lacks);
    if from("RDP_TRY").is_none() {
        return;
    }

    let listener = session.sound(SoundWanted::default()).unwrap();
    println!("sound: {:?}", listener.format().unwrap());
    let text = "caf\u{e9} \u{4e00}\nnext";
    session.set_clipboard_text(text).unwrap();
    run(
        &session,
        "powershell -NoProfile -Command \"Set-Clipboard ('seen ' + (Get-Clipboard -Raw)); \
         (New-Object Media.SoundPlayer 'C:\\Windows\\Media\\tada.wav').PlaySync()\"",
        || shot("box"),
    );
    let (mut heard, mut loudest, mut copied) = (0, 0, false);
    let until = Instant::now() + Duration::from_secs(30);
    while Instant::now() < until {
        for packet in listener.read(50).unwrap().packets {
            heard += packet.data.0.len();
            let samples = packet.data.0.as_chunks::<2>().0;
            let highest = samples
                .iter()
                .map(|one| i16::from_le_bytes(*one).unsigned_abs());
            loudest = loudest.max(highest.max().unwrap_or(0));
        }
        copied |= session.news(50).unwrap().clipboard;
    }
    shot("run");
    println!("sound: {heard} bytes, the loudest sample {loudest}");
    println!("clipboard: told {copied}, {:?}", session.clipboard_text());

    // What was typed comes back over the clipboard, so that not one character is missing.
    let long: String = (0..60)
        .map(|n| format!("{n} quick caf\u{e9}s, (\"x\")\n"))
        .collect();
    run(&session, "notepad", || ());
    follow(&session, Duration::from_secs(10));
    let text = event(input::TEXT, |e| e.text = Some(long.clone()));
    session.input(vec![text]).unwrap();
    follow(&session, Duration::from_secs(8));
    let key = |code: u64, action: &str| {
        let action = action.to_owned();
        event(input::KEY, |e| {
            (e.scan_code, e.action) = (Some(code), Some(action));
        })
    };
    let (control, a, c) = (0x1D, 0x1E, 0x2E);
    let copy = vec![
        key(control, "press"),
        key(a, "click"),
        key(c, "click"),
        key(control, "release"),
    ];
    session.input(copy).unwrap();
    follow(&session, Duration::from_secs(4));
    shot("written");
    let back = session.clipboard_text().unwrap();
    println!("typed {} and got {} characters", long.len(), back.len());
    let same = back.trim_end() == long.trim_end();
    println!("the text is the same: {same}");

    println!("resize: {:?}", session.resize("main", 1000, 700));
    follow(&session, Duration::from_secs(8));
    let state = session.state().unwrap();
    println!(
        "now {} by {}",
        state.displays[0].width, state.displays[0].height
    );
    shot("resized");
    run(
        &session,
        "cmd /c taskkill /f /im notepad.exe & logoff",
        || (),
    );
    let until = Instant::now() + Duration::from_secs(30);
    while Instant::now() < until {
        if let Some(ended) = session.news(200).unwrap().ended {
            println!("ended: {ended:?}");
            return;
        }
    }
    panic!("it did not sign out");
}
