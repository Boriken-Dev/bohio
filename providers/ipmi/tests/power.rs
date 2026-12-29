//! The server's power through a controller in this process.

mod support;

use bohio_api::contract::{self, ContractSettings};
use bohio_api::guatiao::Status;
use bohio_api::{PowerSource, vocab};
use bohio_ipmi::{Ipmi, Privilege};

use support::{Behaviour, Bmc, Faults};

#[test]
fn the_power_source_holds_to_the_kinds_contract() {
    let bmc = Bmc::start(Behaviour::default());
    let settings = ContractSettings {
        power_actions: &[
            vocab::power::ON,
            vocab::power::OFF,
            vocab::power::ON,
            vocab::power::SOFT_OFF,
            vocab::power::CYCLE,
            vocab::power::RESET,
        ],
        ..ContractSettings::default()
    };
    // The suite takes the actions in the order of the vocabulary, so a cycle comes after the power was taken off.
    bmc.set_powered(true);
    let source = bmc.source();
    contract::power(&Cycled(&source, &bmc), &settings);
    assert_eq!(bmc.sessions(), 0, "each call leaves its session");
}

/// A source over a system that is powered again before a cycle or a reset, which need it on.
struct Cycled<'a>(&'a Ipmi, &'a Bmc);

impl PowerSource for Cycled<'_> {
    fn describe(
        &self,
    ) -> Result<bohio_api::model::SourceInfo, bohio_api::guatiao::library::ProviderError> {
        PowerSource::describe(self.0)
    }

    fn state(
        &self,
    ) -> Result<bohio_api::model::PowerState, bohio_api::guatiao::library::ProviderError> {
        self.0.state()
    }

    fn act(
        &self,
        action: &str,
    ) -> Result<bohio_api::model::PowerState, bohio_api::guatiao::library::ProviderError> {
        if [vocab::power::CYCLE, vocab::power::RESET].contains(&action) {
            self.1.set_powered(true);
        }
        self.0.act(action)
    }
}

#[test]
fn each_action_is_the_chassis_order_the_specification_names() {
    let bmc = Bmc::start(Behaviour::default());
    let source = bmc.source();
    let answered = |action: &str| {
        let state = source.act(action).unwrap();
        (state.state, state.done)
    };
    assert_eq!(answered("off"), ("off".to_owned(), true));
    assert_eq!(source.state().unwrap().state, "off");
    assert_eq!(answered("on"), ("on".to_owned(), true));
    assert_eq!(answered("reset"), ("on".to_owned(), true));
    assert_eq!(answered("cycle"), ("on".to_owned(), true));
    assert_eq!(answered("soft_off"), ("off".to_owned(), true));
    assert_eq!(bmc.seen().orders, [0, 1, 3, 2, 5]);
    assert_eq!(answered("status"), ("off".to_owned(), true));
    assert!(!bmc.powered());
    assert_eq!((bmc.seen().signed_in, bmc.seen().closed), (7, 7));
}

#[test]
fn what_the_system_cannot_do_now_is_an_error() {
    let bmc = Bmc::start(Behaviour::default());
    bmc.set_powered(false);
    let why = bmc.source().act(vocab::power::RESET).unwrap_err();
    assert!(why.message().contains("0xd5"), "{}", why.message());
    assert_eq!(bmc.sessions(), 0);
}

#[test]
fn a_word_that_is_no_action_and_one_that_is_not_taken_differ() {
    let bmc = Bmc::start(Behaviour::default());
    let source = bmc.source();
    assert_eq!(
        source.act("explode").unwrap_err().status,
        Status::GUATIAO_ERR_BAD_VALUE
    );
    assert_eq!(
        source.act(vocab::power::NMI).unwrap_err().status,
        Status::GUATIAO_ERR_UNSUPPORTED
    );
    assert_eq!(bmc.seen().signed_in, 0);
}

#[test]
fn reading_takes_a_users_privilege_and_switching_more() {
    let bmc = Bmc::start(Behaviour::default());
    let mut config = bmc.config();
    config.privilege = Privilege::User;
    let source = Ipmi::try_from(config).unwrap();
    assert_eq!(source.state().unwrap().state, "on");
    let why = source.act(vocab::power::OFF).unwrap_err();
    assert_eq!(why.status, Status::GUATIAO_ERR_REFUSED);
    assert!(why.message().contains("privilege"), "{}", why.message());
    assert!(bmc.powered());
    assert_eq!(bmc.sessions(), 0);
}

#[test]
fn a_power_source_asks_nobody_and_needs_both_settings() {
    let bmc = Bmc::start(Behaviour::default());
    let mut config = bmc.config();
    config.password = None;
    let why = Ipmi::try_from(config).unwrap().state().unwrap_err();
    assert_eq!(why.status, Status::GUATIAO_ERR_BAD_VALUE);
    assert_eq!(bmc.seen().signed_in, 0);
}

#[test]
fn the_power_is_read_and_switched_over_a_link_that_loses_packets() {
    let bmc = Bmc::over(
        Behaviour::default(),
        Faults {
            lost: 20,
            twice: 15,
            late: 15,
        },
    );
    let source = bmc.source();
    for _ in 0..3 {
        assert_eq!(source.act(vocab::power::OFF).unwrap().state, "off");
        assert_eq!(source.state().unwrap().state, "off");
        assert_eq!(source.act(vocab::power::ON).unwrap().state, "on");
    }
    assert!(bmc.seen().lost > 0);
}
