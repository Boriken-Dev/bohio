//! Signing in: what is accepted, what is refused and in which words, and what is asked.

mod support;

use std::net::UdpSocket;
use std::sync::Arc;

use bohio_api::guatiao::Status;
use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::model::TerminalOpen;
use bohio_api::testing::{FakeAnswer, FakeAsker, Questions};
use bohio_api::{Asker, Terminal, TerminalSource, vocab};
use bohio_ipmi::{Ipmi, IpmiConfig, Privilege};

use support::{Behaviour, Bmc, PASSWORD, USER, expect};

fn open(config: IpmiConfig) -> Result<Object<dyn Terminal>, ProviderError> {
    let source = Ipmi::try_from(config)?;
    TerminalSource::open(&source, TerminalOpen::default())
}

fn refusal(config: IpmiConfig) -> ProviderError {
    open(config).expect_err("refused")
}

/// The refusal of a controller that behaves so, with settings that are right.
fn refused_by(behaviour: Behaviour) -> (ProviderError, Bmc) {
    let bmc = Bmc::start(behaviour);
    let why = refusal(bmc.config());
    (why, bmc)
}

fn says(why: &ProviderError, status: Status, words: &str) {
    assert_eq!(why.status, status, "{}", why.message());
    assert!(why.message().contains(words), "{}", why.message());
    assert!(!why.message().contains(PASSWORD), "{}", why.message());
}

#[test]
fn an_address_where_nothing_answers_says_so() {
    // A port with something behind it that stays silent.
    let silent = UdpSocket::bind("127.0.0.1:0").unwrap();
    let mut config = IpmiConfig::new("127.0.0.1");
    config.port = silent.local_addr().unwrap().port();
    config.user = Some(USER.to_owned());
    config.password = Some(PASSWORD.to_owned());
    config.timeout = bohio_api::Interval::from_millis(100);
    config.retries = 2;
    says(
        &refusal(config.clone()),
        Status::GUATIAO_ERR_GONE,
        "nothing answers",
    );
    drop(silent);
    // And one with nothing behind it, which the machine may say outright.
    says(
        &refusal(config),
        Status::GUATIAO_ERR_GONE,
        "nothing answers",
    );
}

#[test]
fn a_controller_with_ipmi_over_lan_off_is_told_from_one_that_is_not_there() {
    let bmc = Bmc::start(Behaviour {
        lan: false,
        ..Behaviour::default()
    });
    let mut config = bmc.config();
    config.retries = 2;
    says(
        &refusal(config),
        Status::GUATIAO_ERR_UNSUPPORTED,
        "not to IPMI over LAN",
    );
}

#[test]
fn a_controller_without_ipmi_2_is_told() {
    let (why, _bmc) = refused_by(Behaviour {
        ipmi2: false,
        ..Behaviour::default()
    });
    says(&why, Status::GUATIAO_ERR_UNSUPPORTED, "no IPMI 2.0");
}

#[test]
fn a_controller_with_a_bmc_key_is_told() {
    let (why, _bmc) = refused_by(Behaviour {
        key_set: true,
        ..Behaviour::default()
    });
    says(&why, Status::GUATIAO_ERR_UNSUPPORTED, "BMC key");
}

#[test]
fn a_wrong_password_and_a_wrong_account_are_told() {
    let bmc = Bmc::start(Behaviour::default());
    let mut config = bmc.config();
    config.password = Some("not-the-password".to_owned());
    let why = refusal(config);
    says(&why, Status::GUATIAO_ERR_REFUSED, "password is wrong");
    assert!(!why.message().contains("not-the-password"));
    let mut config = bmc.config();
    config.user = Some("nobody".to_owned());
    says(
        &refusal(config),
        Status::GUATIAO_ERR_REFUSED,
        "no such account",
    );
    assert_eq!(bmc.seen().signed_in, 0);
}

#[test]
fn a_privilege_above_the_accounts_is_too_low_and_its_session_is_left() {
    let bmc = Bmc::start(Behaviour {
        limit: 2,
        ..Behaviour::default()
    });
    says(
        &refusal(bmc.config()),
        Status::GUATIAO_ERR_REFUSED,
        "privilege is too low",
    );
    assert_eq!(bmc.seen().closed, 1);
    // A user's privilege signs in, and may not have the console.
    let mut config = bmc.config();
    config.privilege = Privilege::User;
    says(
        &refusal(config),
        Status::GUATIAO_ERR_REFUSED,
        "privilege is too low",
    );
    assert_eq!(bmc.sessions(), 0);
}

#[test]
fn a_console_that_is_switched_off_is_told() {
    let (why, bmc) = refused_by(Behaviour {
        console_off: true,
        ..Behaviour::default()
    });
    says(&why, Status::GUATIAO_ERR_REFUSED, "switched off");
    assert_eq!(bmc.sessions(), 0);
}

#[test]
fn a_console_held_by_somebody_else_is_not_taken_over() {
    let (why, bmc) = refused_by(Behaviour {
        console_held: true,
        ..Behaviour::default()
    });
    says(&why, Status::GUATIAO_ERR_BUSY, "in use");
    assert_eq!((bmc.seen().deactivated, bmc.seen().activated), (0, 0));
    assert_eq!(bmc.sessions(), 0);
}

#[test]
fn a_controller_with_no_session_free_is_told() {
    let (why, _bmc) = refused_by(Behaviour {
        sessions_full: true,
        ..Behaviour::default()
    });
    says(&why, Status::GUATIAO_ERR_BUSY, "no session free");
}

#[test]
fn suite_17_is_preferred_and_3_taken_where_17_is_not_offered() {
    for (offered, used) in [(vec![3, 17], 17), (vec![17], 17), (vec![3], 3)] {
        let bmc = Bmc::start(Behaviour {
            suites: offered,
            ..Behaviour::default()
        });
        let console = open(bmc.config()).unwrap();
        expect(&*console, b"login: ");
        assert_eq!(bmc.seen().suite, used);
        assert_eq!(bmc.seen().spoiled, 0);
    }
}

#[test]
fn a_suite_that_is_named_is_that_one_or_none() {
    let bmc = Bmc::start(Behaviour {
        suites: vec![3],
        ..Behaviour::default()
    });
    let mut config = bmc.config();
    config.cipher_suite = Some(17);
    says(
        &refusal(config),
        Status::GUATIAO_ERR_UNSUPPORTED,
        "cipher suite 17",
    );
    assert_eq!(bmc.seen().signed_in, 0);
    let mut config = bmc.config();
    config.cipher_suite = Some(3);
    open(config).unwrap();
    assert_eq!(bmc.seen().suite, 3);
}

#[test]
fn a_controller_with_neither_suite_is_told() {
    let (why, _bmc) = refused_by(Behaviour {
        suites: Vec::new(),
        ..Behaviour::default()
    });
    says(
        &why,
        Status::GUATIAO_ERR_UNSUPPORTED,
        "neither cipher suite",
    );
}

#[test]
fn a_suite_that_does_not_sign_and_encrypt_is_never_used() {
    for number in [0, 1, 2, 6, 15] {
        let mut config = IpmiConfig::new("127.0.0.1");
        config.cipher_suite = Some(number);
        let why = Ipmi::try_from(config).err().expect("refused");
        says(&why, Status::GUATIAO_ERR_BAD_VALUE, "only 3 and 17");
    }
    // Nor when the controller proposes it.
    let (why, bmc) = refused_by(Behaviour {
        weak: true,
        ..Behaviour::default()
    });
    says(
        &why,
        Status::GUATIAO_ERR_REFUSED,
        "less than the cipher suite",
    );
    assert_eq!(bmc.seen().signed_in, 0);
}

#[test]
fn a_controller_that_does_not_prove_it_has_the_key_is_not_believed() {
    let (why, bmc) = refused_by(Behaviour {
        forged_proof: true,
        ..Behaviour::default()
    });
    says(&why, Status::GUATIAO_ERR_REFUSED, "did not show");
    assert_eq!(bmc.seen().activated, 0);
}

#[test]
fn a_password_or_name_longer_than_ipmi_takes_is_refused_and_not_cut() {
    let mut config = IpmiConfig::new("127.0.0.1");
    config.password = Some("x".repeat(20));
    Ipmi::try_from(config.clone()).unwrap();
    config.password = Some("y".repeat(21));
    let why = Ipmi::try_from(config.clone()).err().expect("refused");
    says(&why, Status::GUATIAO_ERR_BAD_VALUE, "20 bytes at most");
    assert!(!why.message().contains("yyy"));
    config.password = None;
    config.user = Some("u".repeat(17));
    let why = Ipmi::try_from(config).err().expect("refused");
    says(&why, Status::GUATIAO_ERR_BAD_VALUE, "16 bytes at most");
}

#[test]
fn settings_that_mean_nothing_are_refused() {
    let change: [fn(&mut IpmiConfig); 6] = [
        |config| config.host = String::new(),
        |config| config.port = 0,
        |config| config.retries = 0,
        |config| config.retries = 21,
        |config| config.timeout = bohio_api::Interval::from_millis(5),
        |config| config.keepalive = bohio_api::Interval::from_secs(600),
    ];
    for change in change {
        let mut config = IpmiConfig::new("127.0.0.1");
        change(&mut config);
        let why = Ipmi::try_from(config).err().expect("refused");
        assert_eq!(why.status, Status::GUATIAO_ERR_BAD_VALUE);
    }
}

#[test]
fn settings_shown_for_a_look_keep_the_password_back() {
    let mut config = IpmiConfig::new("bmc.example");
    config.password = Some(PASSWORD.to_owned());
    let shown = format!("{config:?}");
    assert!(
        shown.contains("bmc.example") && !shown.contains(PASSWORD),
        "{shown}"
    );
}

fn asker(
    answer: impl Fn() -> FakeAnswer + Send + Sync + 'static,
) -> (Object<dyn Asker>, Arc<Questions>) {
    FakeAsker::answering("someone", move |_| answer())
}

fn fills(user: &str, password: &str) -> FakeAnswer {
    FakeAnswer::Fills(vec![
        ("username", user.to_owned()),
        ("password", password.to_owned()),
    ])
}

#[test]
fn what_the_settings_lack_is_asked_for() {
    let bmc = Bmc::start(Behaviour::default());
    let mut config = bmc.config();
    config.user = None;
    config.password = None;
    let source = Ipmi::try_from(config).unwrap();
    let (asker, questions) = asker(|| fills(USER, PASSWORD));
    let console = source.open_asking(TerminalOpen::default(), asker).unwrap();
    expect(&*console, b"login: ");
    assert_eq!(questions.asked().len(), 1);
    assert_eq!(questions.kinds(), [vocab::ask::PASSWORD]);
}

#[test]
fn an_answer_that_is_turned_down_is_asked_for_again_and_not_for_ever() {
    let bmc = Bmc::start(Behaviour::default());
    let mut config = bmc.config();
    config.password = None;
    let source = Ipmi::try_from(config).unwrap();
    let (asker, questions) = asker(|| fills(USER, "not-the-password"));
    let why = source
        .open_asking(TerminalOpen::default(), asker)
        .expect_err("refused");
    says(&why, Status::GUATIAO_ERR_REFUSED, "password is wrong");
    assert_eq!(questions.asked().len(), 3);
}

#[test]
fn a_question_with_no_answer_refuses_the_opening() {
    let bmc = Bmc::start(Behaviour::default());
    let mut config = bmc.config();
    config.password = None;
    // Opened without an asker, and with one that says no.
    says(
        &refusal(config.clone()),
        Status::GUATIAO_ERR_REFUSED,
        "none was given",
    );
    let source = Ipmi::try_from(config).unwrap();
    let (asker, _) = asker(|| FakeAnswer::Ends(vocab::ask::DECLINED));
    let why = source
        .open_asking(TerminalOpen::default(), asker)
        .expect_err("refused");
    says(&why, Status::GUATIAO_ERR_REFUSED, "none was given");
    assert_eq!(bmc.seen().signed_in, 0);
}

#[test]
fn an_answered_password_that_is_too_long_is_refused_and_not_cut() {
    let bmc = Bmc::start(Behaviour::default());
    let mut config = bmc.config();
    config.password = None;
    let source = Ipmi::try_from(config).unwrap();
    let (asker, _) = asker(|| fills(USER, &"z".repeat(30)));
    let why = source
        .open_asking(TerminalOpen::default(), asker)
        .expect_err("refused");
    says(&why, Status::GUATIAO_ERR_BAD_VALUE, "20 bytes at most");
    assert!(!why.message().contains("zzz"));
}
