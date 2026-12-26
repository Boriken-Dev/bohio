//! The provider on a pseudo-terminal, whose master sees the settings of the line. It has no Break condition to see.
#![cfg(target_os = "linux")]
#![forbid(unsafe_code)]

use std::io::{Read as _, Write as _};
use std::os::fd::OwnedFd;
use std::path::PathBuf;

use bohio_api::contract::{ContractSettings, terminal};
use bohio_api::model::{LineModel, TerminalOpen};
use bohio_api::{Interval, TerminalSource as _};
use bohio_provider_serial::{Serial, SerialConfig};
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
use rustix::termios::{ControlModes, tcgetattr};

/// A line's far end, and a source on its near one.
fn line() -> (OwnedFd, Serial) {
    let master = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).expect("a master");
    grantpt(&master).expect("granted");
    unlockpt(&master).expect("unlocked");
    let slave = ptsname(&master, Vec::new()).expect("a name");
    let path = PathBuf::from(slave.to_str().expect("a path"));
    let config = SerialConfig {
        path: path.to_str().expect("a path").to_owned(),
        baud_rate: 115_200,
        data_bits: 8,
        parity: "none".to_owned(),
        stop_bits: 1,
        flow_control: "none".to_owned(),
        dtr: None,
        rts: None,
        reopen_after: Interval::from_secs(1),
        write_stall: Interval::from_secs(5),
        queue_bytes: 65_536,
    };
    (master, Serial::try_from(config).expect("a source"))
}

#[test]
fn the_contract_holds() {
    let (_master, source) = line();
    terminal(
        &source,
        TerminalOpen::default(),
        &ContractSettings::default(),
    );
}

#[test]
fn another_speed_is_the_far_ends_and_the_bytes_go_on() {
    let (master, source) = line();
    let console = source.open(TerminalOpen::default()).expect("a console");
    let now = console
        .set_line(LineModel {
            baud_rate: Some(9_600),
            stop_bits: Some(2),
            ..LineModel::default()
        })
        .expect("another speed");
    assert_eq!((now.baud_rate, now.stop_bits), (Some(9_600), Some(2)));
    assert_eq!(now.parity.as_deref(), Some("none"));
    let seen = tcgetattr(&master).expect("the line's settings");
    assert_eq!(seen.output_speed(), 9_600);
    assert!(seen.control_modes.contains(ControlModes::CSTOPB));

    let refused = console
        .set_line(LineModel {
            baud_rate: Some(0),
            ..LineModel::default()
        })
        .unwrap_err();
    assert!(refused.message().contains("baud_rate"), "{refused:?}");
    assert_eq!(console.line().expect("the line").baud_rate, Some(9_600));

    let mut far = std::fs::File::from(master);
    console.write(b"login\r").expect("typed");
    let mut got = [0_u8; 6];
    far.read_exact(&mut got).expect("read");
    assert_eq!(&got, b"login\r");
    far.write_all(b"ok").expect("answered");
    let mut answer = [0_u8; 8];
    assert_eq!(console.read(&mut answer, 5_000).expect("output"), 2);
}
