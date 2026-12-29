//! The serial console against a controller in this process.

mod support;

use std::time::{Duration, Instant};

use bohio_api::contract::{self, ContractSettings};
use bohio_api::guatiao::Status;
use bohio_api::model::TerminalOpen;
use bohio_api::{TerminalSource, vocab};

use support::{Behaviour, Bmc, Faults, expect, until};

/// Text that shows a character lost, repeated or moved.
fn numbered(lines: usize) -> Vec<u8> {
    (0..lines)
        .flat_map(|line| format!("line {line:05} of the test\r\n").into_bytes())
        .collect()
}

#[test]
fn the_terminal_holds_to_the_kinds_contract() {
    let bmc = Bmc::start(Behaviour::default());
    let settings = ContractSettings {
        terminal_output: Some(b"echo bohio"),
        ..ContractSettings::default()
    };
    contract::terminal(&bmc.source(), TerminalOpen::default(), &settings);
}

#[test]
fn what_the_server_prints_is_read_and_what_is_typed_reaches_it() {
    let bmc = Bmc::start(Behaviour::default());
    let console = bmc.console();
    expect(&*console, b"login: ");
    assert_eq!(console.write(b"root\r").unwrap(), 5);
    expect(&*console, b"root\r");
    assert_eq!(bmc.seen().typed, b"root\r");
    assert_eq!(bmc.seen().suite, 17);
    assert_eq!(bmc.seen().privilege, 3);
    assert_eq!(
        bmc.seen().spoiled,
        0,
        "every packet was as the specification says"
    );
    let described = TerminalSource::describe(&bmc.source()).unwrap();
    assert!(
        described
            .offers
            .iter()
            .any(|word| word == vocab::terminal::BREAK)
    );
    assert!(described.lacks(vocab::terminal::RESIZE));
    assert_eq!(
        console.resize(80, 24).unwrap_err().status,
        Status::GUATIAO_ERR_UNSUPPORTED
    );
}

#[test]
fn much_goes_through_both_ways_in_order_and_once() {
    let bmc = Bmc::start(Behaviour {
        echo: false,
        greeting: b"",
        largest: 260,
        chunk: 200,
        ..Behaviour::default()
    });
    let console = bmc.console();
    let typed = numbered(2000);
    assert_eq!(console.write(&typed).unwrap(), typed.len() as u64);
    until("all that was typed", || {
        bmc.seen().typed.len() >= typed.len()
    });
    assert_eq!(bmc.seen().typed, typed);
    let printed = numbered(2000);
    bmc.print(&printed);
    let seen = expect(&*console, b"line 01999 of the test\r\n");
    assert_eq!(seen, printed);
}

#[test]
fn a_link_that_loses_repeats_and_reorders_changes_nothing_of_either_way() {
    for faults in [
        Faults {
            lost: 20,
            ..Faults::default()
        },
        Faults {
            twice: 50,
            ..Faults::default()
        },
        Faults {
            late: 30,
            ..Faults::default()
        },
        Faults {
            lost: 10,
            twice: 15,
            late: 15,
        },
    ] {
        let bmc = Bmc::over(
            Behaviour {
                echo: false,
                greeting: b"",
                ..Behaviour::default()
            },
            faults,
        );
        let console = bmc.console();
        let typed = numbered(30);
        console.write(&typed).unwrap();
        let printed = numbered(30);
        bmc.print(&printed);
        let seen = expect(&*console, b"line 00029 of the test\r\n");
        until("all that was typed", || {
            bmc.seen().typed.len() >= typed.len()
        });
        // Whatever comes late has time to do harm.
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(seen, printed);
        let mut after = [0; 64];
        assert_eq!(console.read(&mut after, 0).unwrap(), 0, "printed once");
        assert_eq!(bmc.seen().typed, typed);
        let happened = bmc.seen();
        assert!(
            (faults.lost == 0 || happened.lost > 0)
                && (faults.twice == 0 || happened.twice > 0)
                && (faults.late == 0 || happened.late > 0),
            "the link did what it was to do: {happened:?}"
        );
    }
}

#[test]
fn what_the_controller_takes_in_part_is_sent_on() {
    let bmc = Bmc::start(Behaviour {
        takes: Some(3),
        echo: false,
        greeting: b"",
        ..Behaviour::default()
    });
    let console = bmc.console();
    let typed = numbered(3);
    console.write(&typed).unwrap();
    until("all that was typed", || {
        bmc.seen().typed.len() >= typed.len()
    });
    assert_eq!(bmc.seen().typed, typed);
}

#[test]
fn what_the_controller_refuses_for_a_while_is_sent_again() {
    let bmc = Bmc::start(Behaviour {
        refusals: 3,
        echo: false,
        greeting: b"",
        ..Behaviour::default()
    });
    let console = bmc.console();
    console.write(b"reboot\r").unwrap();
    until("what was typed", || bmc.seen().typed.len() >= 7);
    assert_eq!(bmc.seen().typed, b"reboot\r");
    assert!(console.notices().unwrap().is_empty());
}

#[test]
fn what_the_controller_never_takes_is_given_up_and_told() {
    let bmc = Bmc::start(Behaviour {
        refusals: u32::MAX,
        ..Behaviour::default()
    });
    let console = bmc.console();
    expect(&*console, b"login: ");
    console.write(b"root\r").unwrap();
    let mut told = Vec::new();
    until("the notice", || {
        told.extend(console.notices().unwrap());
        !told.is_empty()
    });
    assert_eq!(told[0].code, "input_lost");
    assert_eq!(told[0].severity, vocab::severity::WARNING);
    assert!(bmc.seen().typed.is_empty());
    // The console goes on.
    bmc.print(b"still here");
    expect(&*console, b"still here");
}

#[test]
fn a_break_reaches_the_line_behind_what_was_typed() {
    let bmc = Bmc::start(Behaviour::default());
    let console = bmc.console();
    console.write(b"~").unwrap();
    console.send_break(250).unwrap();
    assert_eq!(bmc.seen().breaks, 1);
    assert_eq!(bmc.seen().typed, b"~");
}

#[test]
fn a_quiet_console_is_kept_by_asking_the_controller_something() {
    let bmc = Bmc::start(Behaviour {
        idle_limit: Some(Duration::from_millis(1200)),
        ..Behaviour::default()
    });
    let console = bmc.console();
    expect(&*console, b"login: ");
    std::thread::sleep(Duration::from_millis(3000));
    assert!(bmc.seen().questions >= 3, "{:?}", bmc.seen());
    bmc.print(b"after a while");
    expect(&*console, b"after a while");
}

#[test]
fn a_controller_that_goes_away_ends_the_console_with_the_reason() {
    let bmc = Bmc::start(Behaviour::default());
    let console = bmc.console();
    expect(&*console, b"login: ");
    bmc.print(b"last words");
    expect(&*console, b"last words");
    assert_eq!(console.ending().unwrap(), None);
    bmc.vanish();
    let mut buffer = [0; 64];
    let started = Instant::now();
    let why = loop {
        match console.read(&mut buffer, 100) {
            Ok(0) => assert!(started.elapsed() < Duration::from_secs(10), "not noticed"),
            Ok(count) => panic!("read {count}"),
            Err(why) => break why,
        }
    };
    assert_eq!(why.status, Status::GUATIAO_ERR_GONE);
    assert!(
        why.message().contains("stopped answering"),
        "{}",
        why.message()
    );
    assert_eq!(console.read(&mut buffer, 100).unwrap(), -1, "said once");
    let ending = console.ending().unwrap().expect("why it ended");
    assert_eq!(ending.why, vocab::ending::LOST);
    assert!(console.write(b"x").is_err());
    let closing = Instant::now();
    console.kill().unwrap();
    assert!(
        closing.elapsed() < Duration::from_secs(2),
        "{:?}",
        closing.elapsed()
    );
}

#[test]
fn what_is_typed_at_a_controller_that_went_away_ends_the_console_too() {
    let bmc = Bmc::start(Behaviour::default());
    let mut config = bmc.config();
    // Nothing but the typed characters can find it out.
    config.keepalive = bohio_api::Interval::from_secs(50);
    let source = bohio_ipmi::Ipmi::try_from(config).unwrap();
    let console = TerminalSource::open(&source, TerminalOpen::default()).unwrap();
    expect(&*console, b"login: ");
    bmc.vanish();
    console.write(b"hello").unwrap();
    let mut buffer = [0; 64];
    until("the end", || console.read(&mut buffer, 50).is_err());
}

#[test]
fn closing_ends_the_console_and_the_session_on_the_controller() {
    let bmc = Bmc::start(Behaviour::default());
    let console = bmc.console();
    expect(&*console, b"login: ");
    console.kill().unwrap();
    assert_eq!(bmc.seen().deactivated, 1);
    assert_eq!(bmc.seen().closed, 1);
    assert_eq!(bmc.sessions(), 0);
    assert!(!bmc.console_taken());
    let mut buffer = [0; 64];
    assert_eq!(console.read(&mut buffer, 100).unwrap(), -1);
    assert!(console.write(b"x").is_err());
    console.kill().unwrap();
    drop(console);
    assert_eq!(bmc.seen().closed, 1, "once");
}

#[test]
fn a_console_that_is_let_go_of_is_closed_too() {
    let bmc = Bmc::start(Behaviour::default());
    drop(bmc.console());
    assert_eq!(bmc.seen().deactivated, 1);
    assert_eq!(bmc.seen().closed, 1);
    assert_eq!(bmc.sessions(), 0);
}

#[test]
fn closing_waits_a_bounded_time_for_a_controller_that_went_away_unnoticed() {
    let bmc = Bmc::start(Behaviour::default());
    let console = bmc.console();
    bmc.vanish();
    let closing = Instant::now();
    console.kill().unwrap();
    assert!(
        closing.elapsed() < Duration::from_secs(3),
        "{:?}",
        closing.elapsed()
    );
}

#[test]
fn a_console_the_controller_takes_away_ends_and_is_not_ended_for_whoever_has_it() {
    let bmc = Bmc::start(Behaviour::default());
    let console = bmc.console();
    expect(&*console, b"login: ");
    bmc.take_console_away();
    let mut buffer = [0; 64];
    let why = loop {
        match console.read(&mut buffer, 100) {
            Ok(count) => assert!(count >= 0),
            Err(why) => break why,
        }
    };
    assert!(
        why.message().contains("closed the console"),
        "{}",
        why.message()
    );
    let ending = console.ending().unwrap().expect("why it ended");
    assert_eq!(ending.why, vocab::ending::CLOSED);
    console.kill().unwrap();
    assert_eq!(bmc.seen().deactivated, 0);
    assert_eq!(bmc.seen().closed, 1);
}

#[test]
fn a_console_somebody_else_has_is_said_to_be_in_use_and_left_to_them() {
    let bmc = Bmc::start(Behaviour::default());
    let first = bmc.console();
    expect(&*first, b"login: ");
    let why = TerminalSource::open(&bmc.source(), TerminalOpen::default())
        .expect_err("the second is refused");
    assert_eq!(why.status, Status::GUATIAO_ERR_BUSY);
    assert!(why.message().contains("in use"), "{}", why.message());
    assert_eq!(bmc.seen().deactivated, 0);
    assert_eq!(bmc.sessions(), 1, "the refused one left");
    bmc.print(b"still the first's");
    expect(&*first, b"still the first's");
}

#[test]
fn a_console_opened_whose_answer_was_lost_is_not_taken_for_somebody_elses() {
    let bmc = Bmc::start(Behaviour {
        lose_activation: true,
        ..Behaviour::default()
    });
    let console = bmc.console();
    expect(&*console, b"login: ");
    assert_eq!(bmc.seen().activated, 2);
    assert_eq!(bmc.sessions(), 1, "the first session was ended");
}

#[test]
fn a_console_starts_no_program() {
    let bmc = Bmc::start(Behaviour::default());
    let request = TerminalOpen {
        program: Some(Default::default()),
        ..TerminalOpen::default()
    };
    let why = TerminalSource::open(&bmc.source(), request).expect_err("refused");
    assert_eq!(why.status, Status::GUATIAO_ERR_BAD_VALUE);
}
