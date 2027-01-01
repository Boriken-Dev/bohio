//! The four providers against a cluster in the test's own process.

mod fake;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::guatiao::{Alloc, FromValue, Map, Secret, Status, TryAsRef, Value};
use bohio_api::model::{Ending, InputModel, Notice, TerminalOpen};
use bohio_api::testing::{FakeAnswer, FakeAsker, Questions};
use bohio_api::{
    Asker, DesktopSource, DiscoverySource, Found, Interval, PowerSource, Search, SearchWanted,
    Terminal, TerminalSource, ask, contract,
};
use bohio_proxmox::{
    Cluster, Discovery, DiscoveryConfig, Power, PowerConfig, Screen, ScreenConfig, Serial,
    SerialConfig,
};
use fake::{
    ACCOUNT, Beta, CODE, Fake, HEIGHT, Heard, ITS_PASSWORD, Manner, PASSWORD, SECRET, USER, WAIT,
    WIDTH, cluster,
};

fn nobody() -> Object<dyn Asker> {
    Asker::into_object(ask::Nobody)
}

/// Somebody who trusts the certificate and fills in these tokens, one after the other.
fn person(secrets: &'static [&'static str]) -> (Object<dyn Asker>, Arc<Questions>) {
    let left = std::sync::Mutex::new(secrets.iter());
    FakeAsker::answering("ana", move |question| {
        if question.identity.is_some() {
            return FakeAnswer::Trusts;
        }
        let secret = left.lock().unwrap().next().expect("one answer more");
        FakeAnswer::Fills(vec![
            ("username", USER.to_owned()),
            ("password", (*secret).to_owned()),
        ])
    })
}

/// Every word of an error that somebody may read.
fn words(error: &ProviderError) -> String {
    format!("{error} {error:?}")
}

fn refusal<T>(outcome: Result<T, ProviderError>) -> (Status, String) {
    match outcome {
        Ok(_) => panic!("it was not refused"),
        Err(why) => {
            let said = words(&why);
            assert!(!said.contains(SECRET), "{said}");
            assert!(!said.contains(PASSWORD), "{said}");
            assert!(!said.contains("PVEVNC"), "{said}");
            (why.status, why.message().to_string())
        }
    }
}

// Discovery.

fn discovery(cluster: Cluster) -> Discovery {
    let mut config = DiscoveryConfig::new(cluster);
    config.watch_every = Interval::from_millis(100);
    Discovery::try_from(config).unwrap()
}

/// What a search has told, put together.
#[derive(Default)]
struct Seen {
    found: BTreeMap<String, Found>,
    gone: Vec<String>,
    notices: Vec<Notice>,
    ended: Option<Ending>,
}

impl Seen {
    /// Takes in what `search` tells until `enough`.
    #[track_caller]
    fn until(&mut self, search: &Object<dyn Search>, enough: impl Fn(&Self) -> bool) {
        let end = Instant::now() + WAIT;
        while !enough(self) {
            assert!(
                Instant::now() < end,
                "the search did not get there; found {:?}, notices {:?}, ended {:?}",
                self.found.keys(),
                self.notices,
                self.ended
            );
            let news = search.next(100).unwrap();
            for id in news.gone {
                self.found.remove(&id);
                self.gone.push(id);
            }
            for found in news.found {
                self.found.insert(found.id.clone(), found);
            }
            self.notices.extend(news.notices);
            if news.ended.is_some() {
                self.ended = news.ended;
            }
        }
    }

    fn ways(&self, id: &str) -> Vec<&str> {
        self.found[id]
            .ways
            .iter()
            .map(|way| way.address.as_str())
            .collect()
    }
}

/// Everything one search tells, to its end.
fn searched(source: &Discovery, asker: Object<dyn Asker>) -> Seen {
    let search = source.search(SearchWanted::default(), asker).unwrap();
    let mut seen = Seen::default();
    seen.until(&search, |seen| seen.ended.is_some());
    seen
}

#[track_caller]
fn ended(seen: &Seen, why: &str) -> String {
    let ending = seen.ended.as_ref().unwrap();
    let text = ending.text.clone().unwrap_or_default();
    assert_eq!(ending.why, why, "{text}");
    assert!(!text.contains(SECRET), "{text}");
    text
}

#[test]
fn every_machine_of_every_node_is_a_row() {
    let fake = Fake::start(Manner {
        beta: Beta::Answers,
        ..Manner::default()
    });
    let seen = searched(&discovery(cluster(&fake)), nobody());
    ended(&seen, "exited");
    assert_eq!(
        seen.found.keys().collect::<Vec<_>>(),
        ["vm/100", "vm/101", "vm/102", "vm/200", "vm/300"]
    );
    let web = &seen.found["vm/100"];
    assert_eq!(web.name, "web");
    assert_eq!(web.group.as_deref(), Some("alpha"));
    assert_eq!(web.detail.as_deref(), Some("qemu 100"));
    assert_eq!(web.state.as_deref(), Some("running"));
    assert_eq!(web.tags, ["prod", "web"]);
    let at = format!("127.0.0.1:{}", fake.port);
    assert_eq!(
        seen.ways("vm/100"),
        [
            format!("vnc+pve://{at}/alpha/100"),
            format!("serial+pve://{at}/alpha/100"),
        ]
    );
    let shows: Vec<_> = web.ways.iter().map(|way| way.shows.as_deref()).collect();
    assert_eq!(shows, [Some("desktop"), Some("terminal")]);
    // Stopped: a row and nothing to open.
    assert_eq!(seen.found["vm/101"].state.as_deref(), Some("stopped"));
    assert!(seen.ways("vm/101").is_empty());
    // A port that waits for a restart is not there yet.
    assert_eq!(seen.ways("vm/102"), [format!("vnc+pve://{at}/alpha/102")]);
    assert_eq!(
        seen.found["vm/200"].detail.as_deref(),
        Some("container 200")
    );
    assert_eq!(
        seen.ways("vm/200"),
        [format!("serial+pve://{at}/alpha/200")]
    );
    assert_eq!(seen.found["vm/300"].group.as_deref(), Some("beta"));
    let told = format!("{:?}", seen.found);
    assert!(!told.contains(SECRET) && !told.contains("PVEVNC"), "{told}");
    assert_eq!(fake.asked("proxy"), 0, "a search fetches no ticket");
    // A stopped machine is not asked what it has.
    assert_eq!(fake.asked("/qemu/101/pending"), 0);
}

#[test]
fn a_node_that_does_not_answer_is_a_row_and_a_notice() {
    for (beta, state) in [(Beta::Silent, "unknown"), (Beta::Offline, "offline")] {
        let fake = Fake::start(Manner {
            beta,
            ..Manner::default()
        });
        let mut cluster = cluster(&fake);
        cluster.connect_timeout = Interval::from_secs(1);
        let seen = searched(&discovery(cluster), nobody());
        ended(&seen, "exited");
        let node = &seen.found["node/beta"];
        assert_eq!(node.state.as_deref(), Some(state));
        assert!(node.ways.is_empty());
        assert_eq!(seen.ways("vm/100").len(), 2, "the other node is listed");
        assert!(
            seen.notices
                .iter()
                .any(|notice| notice.code == "node_silent" && notice.text.contains("beta")),
            "{:?}",
            seen.notices
        );
    }
}

#[test]
fn a_watch_tells_what_changes() {
    let fake = Fake::start(Manner {
        beta: Beta::Answers,
        ..Manner::default()
    });
    let mut cluster = cluster(&fake);
    cluster.connect_timeout = Interval::from_secs(1);
    let search = discovery(cluster)
        .search(SearchWanted::watching(), nobody())
        .unwrap();
    let mut seen = Seen::default();
    seen.until(&search, |seen| seen.found.contains_key("vm/300"));

    // Its node falls silent: what was told of the machine is no longer so.
    fake.change(|manner| manner.beta = Beta::Offline);
    seen.until(&search, |seen| {
        seen.found.contains_key("node/beta")
            && seen.found["vm/300"].state.as_deref() == Some("unknown")
    });
    assert!(seen.found["vm/300"].ways.is_empty());

    fake.change(|manner| manner.beta = Beta::Answers);
    seen.until(&search, |seen| {
        !seen.found.contains_key("node/beta")
            && seen.found["vm/300"].state.as_deref() == Some("stopped")
    });

    fake.change(|manner| manner.beta = Beta::Gone);
    seen.until(&search, |seen| !seen.found.contains_key("vm/300"));
    assert!(seen.gone.iter().any(|id| id == "vm/300"));
    assert!(seen.ended.is_none(), "a watch goes on");
}

#[test]
fn a_certificate_nobody_knows_is_asked_about_before_anything_is_sent() {
    let fake = Fake::start(Manner {
        beta: Beta::Gone,
        ..Manner::default()
    });
    let mut unknown = cluster(&fake);
    unknown.fingerprint = None;
    let source = discovery(unknown.clone());

    let seen = searched(&source, nobody());
    let text = ended(&seen, "refused");
    assert!(text.contains(&fake.fingerprint), "{text}");
    assert!(fake.requests().is_empty(), "{:?}", fake.requests());

    let (asker, questions) = person(&[]);
    let seen = searched(&source, asker);
    ended(&seen, "exited");
    let asked = questions.asked();
    assert_eq!(asked.len(), 1);
    let identity = asked[0].identity.as_ref().unwrap();
    assert_eq!(identity.fingerprint, fake.fingerprint);

    let mut other = cluster(&fake);
    other.fingerprint = Some(format!("sha256:{}", "0".repeat(64)));
    let before = fake.requests().len();
    let (asker, questions) = person(&[]);
    let text = ended(&searched(&discovery(other), asker), "refused");
    assert!(text.contains("is not the machine it is known as"), "{text}");
    assert!(questions.asked().is_empty());
    assert_eq!(fake.requests().len(), before);
}

#[test]
fn the_clusters_own_authority_is_enough() {
    let fake = Fake::start(Manner {
        beta: Beta::Gone,
        ..Manner::default()
    });
    let file = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("authority-{}.pem", fake.port));
    std::fs::write(&file, &fake.authority).unwrap();
    let mut settings = cluster(&fake);
    settings.fingerprint = None;
    settings.tls = "ca".to_owned();
    settings.ca_file = Some(file.to_str().unwrap().to_owned());
    let source = discovery(settings);
    std::fs::remove_file(&file).unwrap();
    let (asker, questions) = person(&[]);
    ended(&searched(&source, asker), "exited");
    assert!(questions.asked().is_empty());
}

#[test]
fn a_token_the_settings_lack_is_asked_for() {
    let fake = Fake::start(Manner {
        beta: Beta::Gone,
        ..Manner::default()
    });
    let mut bare = cluster(&fake);
    bare.user = None;
    bare.secret = None;
    let source = discovery(bare);

    let (asker, questions) = person(&["wrong-one", SECRET]);
    let seen = searched(&source, asker);
    ended(&seen, "exited");
    assert!(seen.found.contains_key("vm/100"));
    let asked = questions.asked();
    assert_eq!(asked.len(), 2);
    assert!(!asked[0].again && asked[1].again);
    // The token's name is no secret; its value is.
    fn map(value: Option<&Value>) -> &Map {
        value.unwrap().try_as_ref().unwrap()
    }
    let fields = map(map(asked[0].schema.as_ref()).get("properties"));
    assert!(map(fields.get("username")).get("x-sensitive").is_none());
    assert!(map(fields.get("password")).get("x-sensitive").is_some());

    let (asker, questions) = person(&["no", "no", "no"]);
    let text = ended(&searched(&source, asker), "refused");
    assert!(text.contains("refused the API token"), "{text}");
    assert_eq!(questions.asked().len(), 3);

    let text = ended(&searched(&source, nobody()), "refused");
    assert!(text.contains("wants a user name and a password"), "{text}");
}

#[test]
fn an_account_signs_in_with_its_password_and_its_second_factor() {
    let fake = Fake::start(Manner {
        beta: Beta::Gone,
        ..Manner::default()
    });
    let mut settings = cluster(&fake);
    // Without a realm it is one of the system's own.
    settings.user = Some("ana".to_owned());
    settings.secret = Some(Secret::new(ITS_PASSWORD.to_owned()));
    let seen = searched(&discovery(settings.clone()), nobody());
    ended(&seen, "exited");
    assert!(seen.found.contains_key("vm/100"));

    fake.change(|manner| manner.second_factor = true);
    let text = ended(&searched(&discovery(settings.clone()), nobody()), "refused");
    assert!(text.contains("second factor"), "{text}");
    let codes = std::sync::Mutex::new(["000000", CODE].iter());
    let (asker, questions) = FakeAsker::answering("ana", move |_| {
        let code = codes.lock().unwrap().next().expect("one code more");
        FakeAnswer::Fills(vec![("code", (*code).to_owned())])
    });
    let seen = searched(&discovery(settings.clone()), asker);
    ended(&seen, "exited");
    assert!(seen.found.contains_key("vm/100"));
    let asked = questions.asked();
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[0].kind, "prompts");

    settings.user = Some(ACCOUNT.to_owned());
    settings.secret = Some(Secret::new("not-it".to_owned()));
    let text = ended(&searched(&discovery(settings), nobody()), "refused");
    assert!(
        text.contains("refused the user name or the password"),
        "{text}"
    );
    assert!(!text.contains("not-it"), "{text}");
}

#[test]
fn a_wrong_token_of_the_settings_is_not_asked_about() {
    let fake = Fake::start(Manner::default());
    let mut wrong = cluster(&fake);
    wrong.secret = Some(Secret::new("not-it".to_owned()));
    let (asker, questions) = person(&[]);
    let text = ended(&searched(&discovery(wrong), asker), "refused");
    assert!(text.contains("refused the API token"), "{text}");
    assert!(!text.contains("not-it"), "{text}");
    assert!(questions.asked().is_empty());
}

#[test]
fn a_token_that_sees_nothing_is_told_the_right_it_lacks() {
    let fake = Fake::start(Manner {
        blind: true,
        ..Manner::default()
    });
    let text = ended(&searched(&discovery(cluster(&fake)), nobody()), "refused");
    assert!(text.contains("VM.Audit"), "{text}");

    let fake = Fake::start(Manner {
        beta: Beta::Gone,
        forbidden: Some("/nodes/alpha/"),
        ..Manner::default()
    });
    let seen = searched(&discovery(cluster(&fake)), nobody());
    ended(&seen, "exited");
    assert!(
        seen.notices
            .iter()
            .any(|notice| notice.text.contains("VM.Audit")),
        "{:?}",
        seen.notices
    );
}

#[test]
fn answers_are_bounded_in_time_and_size_and_stay_on_their_host() {
    for (manner, why, said) in [
        (
            Manner {
                slow: Some("GET /nodes"),
                ..Manner::default()
            },
            "lost",
            "in time",
        ),
        (
            Manner {
                endless: Some("GET /nodes"),
                ..Manner::default()
            },
            "lost",
            "too large",
        ),
        (
            Manner {
                moved: Some("GET /nodes"),
                ..Manner::default()
            },
            "refused",
            "elsewhere",
        ),
    ] {
        let fake = Fake::start(manner);
        let mut settings = cluster(&fake);
        settings.connect_timeout = Interval::from_secs(2);
        let started = Instant::now();
        let text = ended(&searched(&discovery(settings), nobody()), why);
        assert!(text.contains(said), "{text}");
        assert!(started.elapsed() < Duration::from_secs(15));
    }
}

#[test]
fn a_search_that_is_given_a_time_ends_with_it() {
    let fake = Fake::start(Manner::default());
    let search = discovery(cluster(&fake))
        .search(SearchWanted::watching().lasting(1500), nobody())
        .unwrap();
    let mut seen = Seen::default();
    seen.until(&search, |seen| seen.ended.is_some());
    ended(&seen, "exited");
    assert!(seen.found.contains_key("vm/100"));
}

// The terminal.

fn serial(fake: &Fake, vmid: u32) -> Serial {
    Serial::try_from(SerialConfig::new(cluster(fake), "alpha", vmid)).unwrap()
}

#[track_caller]
fn reads(terminal: &Object<dyn Terminal>, wanted: &str) {
    let end = Instant::now() + WAIT;
    let mut got = Vec::new();
    while !String::from_utf8_lossy(&got).contains(wanted) {
        assert!(Instant::now() < end, "never read {wanted}: {got:?}");
        let mut buffer = [0; 256];
        let count = terminal.read(&mut buffer, 100).unwrap();
        assert!(count >= 0, "it ended before {wanted}: {got:?}");
        got.extend_from_slice(&buffer[..count as usize]);
    }
}

#[test]
fn a_serial_port_is_read_written_and_sized() {
    let fake = Fake::start(Manner::default());
    let terminal = serial(&fake, 100)
        .open(TerminalOpen {
            cols: 100,
            rows: 30,
            ..TerminalOpen::default()
        })
        .unwrap();
    let hello = fake.hears(|heard| matches!(heard, Heard::Hello(_)));
    let Heard::Hello(hello) = hello else {
        unreachable!()
    };
    assert!(hello.starts_with(&format!("{USER}:PVEVNC:100-")) && hello.ends_with('\n'));
    fake.hears(|heard| *heard == Heard::Size(100, 30));
    reads(&terminal, "login: ");

    // The length of a frame counts bytes, not letters.
    let typed = "señor\n".as_bytes();
    assert_eq!(terminal.write(typed).unwrap(), typed.len() as u64);
    fake.hears(|heard| *heard == Heard::Input(typed.to_vec()));
    reads(&terminal, "señor");

    terminal.resize(132, 43).unwrap();
    fake.hears(|heard| *heard == Heard::Size(132, 43));
    assert_eq!(
        refusal(terminal.resize(0, 0)).0,
        Status::GUATIAO_ERR_BAD_VALUE
    );

    // More than a frame holds arrives whole.
    let long = vec![b'x'; 10_000];
    terminal.write(&long).unwrap();
    let mut arrived = 0;
    while arrived < long.len() {
        let Heard::Input(data) = fake.hears(|heard| matches!(heard, Heard::Input(_))) else {
            unreachable!()
        };
        arrived += data.len();
    }
    assert_eq!(arrived, long.len());

    assert!(terminal.ending().unwrap().is_none());
    for unsupported in [
        refusal(terminal.signal("INT").map(drop)),
        refusal(terminal.send_break(100)),
        refusal(terminal.line().map(drop)),
    ] {
        assert_eq!(unsupported.0, Status::GUATIAO_ERR_UNSUPPORTED);
    }
    terminal.kill().unwrap();
    assert_eq!(terminal.ending().unwrap().unwrap().why, "closed");
    fake.hears(|heard| *heard == Heard::Closed);
}

#[test]
fn a_terminal_gives_signs_of_life_and_says_when_it_is_hung_up() {
    let fake = Fake::start(Manner::default());
    let mut config = SerialConfig::new(cluster(&fake), "alpha", 200);
    config.keepalive = Interval::from_millis(100);
    let terminal = Serial::try_from(config)
        .unwrap()
        .open(TerminalOpen::default())
        .unwrap();
    fake.hears(|heard| *heard == Heard::Alive);
    fake.hears(|heard| *heard == Heard::Alive);
    terminal.write(b"hang up\n").unwrap();
    let end = Instant::now() + WAIT;
    let mut buffer = [0; 256];
    while terminal.read(&mut buffer, 100).unwrap() >= 0 {
        assert!(Instant::now() < end, "it never ended");
    }
    let ending = terminal.ending().unwrap().unwrap();
    assert_eq!(ending.why, "lost");
    assert!(ending.text.unwrap().contains("closed the terminal"));
    assert_eq!(refusal(terminal.write(b"x")).0, Status::GUATIAO_ERR_GONE);
}

#[test]
fn every_opening_fetches_a_ticket_of_its_own() {
    let fake = Fake::start(Manner::default());
    let source = serial(&fake, 100);
    // The node takes each ticket once, so a second use of one would fail.
    let first = source.open(TerminalOpen::default()).unwrap();
    let second = source.open(TerminalOpen::default()).unwrap();
    reads(&first, "login: ");
    reads(&second, "login: ");
    assert_eq!(fake.asked("POST /nodes/alpha/qemu/100/termproxy"), 2);
}

#[test]
fn a_terminal_that_cannot_be_says_why() {
    let fake = Fake::start(Manner::default());
    let open = |vmid| serial(&fake, vmid).open(TerminalOpen::default()).map(drop);
    let (status, said) = refusal(open(101));
    assert_eq!(status, Status::GUATIAO_ERR_GONE);
    assert!(said.contains("not running"), "{said}");
    let (status, said) = refusal(open(102));
    assert_eq!(status, Status::GUATIAO_ERR_UNSUPPORTED);
    assert!(said.contains("serial0"), "{said}");
    let (status, said) = refusal(open(999));
    assert_eq!(status, Status::GUATIAO_ERR_REFUSED);
    assert!(said.contains("VM.Audit"), "{said}");
    assert_eq!(fake.asked("termproxy"), 0);

    fake.change(|manner| manner.forbidden = Some("termproxy"));
    let (status, said) = refusal(open(100));
    assert_eq!(status, Status::GUATIAO_ERR_REFUSED);
    assert!(said.contains("VM.Console"), "{said}");

    fake.change(|manner| {
        manner.forbidden = None;
        manner.no_hello = true;
    });
    let (status, said) = refusal(open(100));
    assert_eq!(status, Status::GUATIAO_ERR_REFUSED);
    assert!(said.contains("refused its ticket"), "{said}");

    let program = TerminalOpen {
        program: Some(Default::default()),
        ..TerminalOpen::default()
    };
    let (status, _) = refusal(serial(&fake, 100).open(program).map(drop));
    assert_eq!(status, Status::GUATIAO_ERR_BAD_VALUE);
}

// The screen.

fn screen(fake: &Fake, vmid: u32) -> Screen {
    Screen::try_from(ScreenConfig::new(cluster(fake), "alpha", vmid)).unwrap()
}

#[test]
fn a_screen_is_shown_and_typed_at() {
    let fake = Fake::start(Manner::default());
    let session = screen(&fake, 100).open().unwrap();
    let state = session.state().unwrap();
    let display = &state.displays[0];
    let header = session.frame_size(&display.id, None).unwrap();
    assert_eq!(
        (header.width, header.height),
        (u64::from(WIDTH), u64::from(HEIGHT))
    );
    let mut frame = vec![0; header.len() as usize];
    session.capture(&display.id, None, &mut frame).unwrap();
    // Red, green and blue of each pixel.
    assert_eq!(frame[..3], [255, 0, 0]);
    assert_eq!(frame[frame.len() - 3..], [255, 255, 255]);
    let notices = session.news(0).unwrap().notices;
    assert!(
        notices.iter().all(|notice| notice.code != "not_encrypted"),
        "{notices:?}"
    );
    session
        .input(vec![InputModel {
            kind: "move".to_owned(),
            x: Some(2),
            y: Some(1),
            ..InputModel::default()
        }])
        .unwrap();
    fake.hears(|heard| *heard == Heard::Pointer(vec![0, 0, 2, 0, 1]));
    assert_eq!(fake.asked("POST /nodes/alpha/qemu/100/vncproxy"), 1);
}

#[test]
fn a_screen_that_cannot_be_says_why() {
    let fake = Fake::start(Manner::default());
    let open = |vmid| screen(&fake, vmid).open().map(drop);
    let (status, said) = refusal(open(200));
    assert_eq!(status, Status::GUATIAO_ERR_UNSUPPORTED);
    assert!(said.contains("container"), "{said}");
    assert_eq!(refusal(open(101)).0, Status::GUATIAO_ERR_GONE);
    fake.change(|manner| manner.forbidden = Some("vncproxy"));
    let (status, said) = refusal(open(100));
    assert_eq!(status, Status::GUATIAO_ERR_REFUSED);
    assert!(said.contains("VM.Console"), "{said}");
}

// Power.

fn power(fake: &Fake, vmid: u32) -> Power {
    let mut config = PowerConfig::new(cluster(fake), "alpha", vmid);
    config.task_timeout = Interval::from_millis(500);
    Power::try_from(config).unwrap()
}

#[test]
fn power_is_read_and_changed_by_tasks_that_are_waited_for() {
    let fake = Fake::start(Manner::default());
    for (vmid, kind) in [(100, "qemu"), (200, "lxc")] {
        let source = power(&fake, vmid);
        assert_eq!(source.state().unwrap().state, "on");
        for (action, verb, state) in [
            ("off", "stop", "off"),
            ("on", "start", "on"),
            ("soft_off", "shutdown", "off"),
            ("cycle", "reboot", "on"),
        ] {
            let after = source.act(action).unwrap();
            assert_eq!(
                (after.state.as_str(), after.done),
                (state, true),
                "{action}"
            );
            assert_eq!(fake.stopped(vmid), state == "off", "{action}");
            assert_eq!(
                fake.asked(&format!("POST /nodes/alpha/{kind}/{vmid}/status/{verb}")),
                1,
                "{action}"
            );
        }
        // What is so already takes no task.
        assert!(source.act("on").unwrap().done);
        assert_eq!(
            fake.asked(&format!("POST /nodes/alpha/{kind}/{vmid}/status/start")),
            1
        );
    }
    assert!(power(&fake, 100).act("reset").unwrap().done);
    let (status, said) = refusal(power(&fake, 200).act("reset"));
    assert_eq!(status, Status::GUATIAO_ERR_UNSUPPORTED);
    assert!(said.contains("cycle"), "{said}");
    assert!(
        power(&fake, 100)
            .describe()
            .unwrap()
            .offers
            .contains(&"reset".to_owned())
    );
    let container = power(&fake, 200).describe().unwrap();
    assert!(container.lacks("reset") && container.lacks("nmi"));

    let before = fake.requests().len();
    assert_eq!(
        refusal(power(&fake, 100).act("nmi")).0,
        Status::GUATIAO_ERR_UNSUPPORTED
    );
    assert_eq!(
        refusal(power(&fake, 100).act("explode")).0,
        Status::GUATIAO_ERR_BAD_VALUE
    );
    assert_eq!(fake.requests().len(), before);
}

#[test]
fn a_task_that_fails_or_does_not_end_is_told() {
    let fake = Fake::start(Manner {
        task_exit: Some("VM is locked (backup)"),
        ..Manner::default()
    });
    let (_, said) = refusal(power(&fake, 100).act("off"));
    assert!(said.contains("VM is locked (backup)"), "{said}");

    fake.change(|manner| {
        manner.task_exit = None;
        manner.task_never_ends = true;
    });
    let started = Instant::now();
    let after = power(&fake, 100).act("off").unwrap();
    assert_eq!((after.state.as_str(), after.done), ("on", false));
    assert!(started.elapsed() < Duration::from_secs(10));

    fake.change(|manner| manner.forbidden = Some("status/stop"));
    let (status, said) = refusal(power(&fake, 100).act("off"));
    assert_eq!(status, Status::GUATIAO_ERR_REFUSED);
    assert!(said.contains("VM.PowerMgmt"), "{said}");
}

#[test]
fn power_asks_nobody_so_it_needs_to_know_the_node() {
    let fake = Fake::start(Manner::default());
    let mut settings = cluster(&fake);
    settings.fingerprint = None;
    let source = Power::try_from(PowerConfig::new(settings, "alpha", 100)).unwrap();
    let (status, said) = refusal(source.state());
    assert_eq!(status, Status::GUATIAO_ERR_REFUSED);
    assert!(said.contains(&fake.fingerprint), "{said}");
    let about = source.describe().unwrap();
    assert!(!about.available);
    assert!(fake.requests().is_empty());
}

// Settings.

#[test]
fn settings_are_read_from_values_and_checked() {
    let read = |text: &str| {
        let value = guatiao_serde::text::json::from_str(
            text,
            Alloc::rust(),
            guatiao_serde::Presentation::new(),
        )
        .unwrap();
        ScreenConfig::from_value(&value).unwrap()
    };
    let config = read(
        r#"{"host":"pve.lan","node":"alpha","vmid":100,"user":"tester@pve!made-up","secret":"abc-123"}"#,
    );
    assert_eq!(config.cluster.host, "pve.lan");
    assert_eq!(config.cluster.port, 8006);
    assert_eq!(config.cluster.tls, "system");
    assert!(!format!("{config:?}").contains("abc-123"));
    assert!(Screen::try_from(config.clone()).is_ok());

    let mut six = config.clone();
    six.cluster.host = "[::1]".to_owned();
    assert!(Screen::try_from(six).is_ok());

    let wrong: [fn(&mut ScreenConfig); 10] = [
        |c| c.cluster.host = String::new(),
        |c| c.cluster.host = "pve.lan:8006".to_owned(),
        // Anything that would send the token to another host.
        |c| c.cluster.host = "pve.lan@elsewhere".to_owned(),
        |c| c.cluster.port = 0,
        |c| c.cluster.tls = "maybe".to_owned(),
        |c| c.cluster.user = Some("root!made-up".to_owned()),
        |c| c.cluster.secret = Some(Secret::new("a\r\nb".to_owned())),
        |c| c.cluster.fingerprint = Some("sha256:12".to_owned()),
        |c| c.node = "../alpha".to_owned(),
        |c| c.vmid = 0,
    ];
    for (index, change) in wrong.iter().enumerate() {
        let mut broken = config.clone();
        change(&mut broken);
        let (status, said) = refusal(Screen::try_from(broken).map(drop));
        assert_eq!(status, Status::GUATIAO_ERR_BAD_VALUE, "{index}: {said}");
    }
}

// The contracts of the four kinds.

#[test]
fn the_discovery_contract() {
    let fake = Fake::start(Manner {
        beta: Beta::Answers,
        ..Manner::default()
    });
    contract::discovery(
        &discovery(cluster(&fake)),
        &contract::ContractSettings::default(),
    );
}

#[test]
fn the_desktop_contract() {
    let fake = Fake::start(Manner::default());
    contract::desktop(&screen(&fake, 100), &contract::ContractSettings::default());
}

#[test]
fn the_terminal_contract() {
    let fake = Fake::start(Manner::default());
    for vmid in [100, 200] {
        contract::terminal(
            &serial(&fake, vmid),
            TerminalOpen::default(),
            &contract::ContractSettings {
                terminal_output: Some(b"login: "),
                ..Default::default()
            },
        );
    }
}

#[test]
fn the_power_contract() {
    let fake = Fake::start(Manner::default());
    contract::power(
        &power(&fake, 100),
        &contract::ContractSettings {
            power_actions: &["on", "off", "soft_off", "cycle", "reset"],
            ..Default::default()
        },
    );
    contract::power(
        &power(&fake, 200),
        &contract::ContractSettings {
            power_actions: &["on", "off", "soft_off", "cycle"],
            ..Default::default()
        },
    );
}
