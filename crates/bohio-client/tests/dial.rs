//! Which addresses a link takes, and which ways to open them go together.

use bohio_client::connect::can_carry;
use bohio_client::dial::{Address, Carrier, MIN_MTU, Mtu, OpenError, Unsuited, open, suits};
use bohio_client::link::Settings;

fn address(text: &str) -> Address {
    Address::parse(text).unwrap_or_else(|error| panic!("{text}: {error}"))
}

#[test]
fn an_address_from_elsewhere_opens_no_device_and_starts_no_program() {
    for (text, carrier) in [
        ("stdio://bohio-no-such-program", Carrier::Stdio),
        ("serial://bohio-no-such-port", Carrier::Serial),
    ] {
        let refused = open(&address(text), &Settings::default().opening()).err();
        assert_eq!(refused, Some(OpenError::NotTaken(carrier)));
        // The user's own words may name one.
        let tried = open(&address(text), &Settings::default().opening_all()).err();
        assert!(matches!(tried, Some(OpenError::Failed(_))), "{tried:?}");
    }
}

#[test]
fn only_webtransport_takes_a_fallback_and_only_a_web_socket_is_one() {
    let mut opening = Settings::default().opening();
    let web = address("webtransport://127.0.0.1:4433/bohio");
    // One on another host is the caller's choice, encrypted or not.
    for fallback in [
        "ws://127.0.0.1:7621",
        "ws://192.0.2.7:7621",
        "wss://other.example",
    ] {
        opening.fallback = Some(address(fallback));
        assert_eq!(suits(&web, &opening), Ok(()), "{fallback}");
        let socket = address("ws://127.0.0.1:7621");
        assert_eq!(suits(&socket, &opening), Err(Unsuited::Fallback));
    }
    opening.fallback = Some(address("tcp://127.0.0.1:7620"));
    assert_eq!(suits(&web, &opening), Err(Unsuited::Fallback));
}

#[test]
fn packet_sizes_are_for_webtransport_and_what_quic_can_start_from() {
    let mut opening = Settings::default().opening();
    let web = address("webtransport://127.0.0.1:4433");
    let socket = address("ws://127.0.0.1:7621");
    assert_eq!(suits(&socket, &opening), Ok(()));
    let mut mtu = Mtu::default();
    mtu.upper_bound = 1300;
    mtu.discovery = false;
    opening.mtu = mtu;
    assert_eq!(suits(&web, &opening), Ok(()));
    assert_eq!(suits(&socket, &opening), Err(Unsuited::Mtu));
    opening.mtu.initial = MIN_MTU - 1;
    let text = suits(&web, &opening).unwrap_err().to_string();
    assert!(text.contains("1199") && text.contains("1200"), "{text}");
}

#[test]
fn a_host_carries_what_it_can_open_as_a_stream() {
    for (text, carried) in [
        ("tcp://node.example:7620", true),
        ("pipe://bohio-host", true),
        ("stdio://bohio serve --stdio", true),
        ("ws://node.example", false),
        ("webtransport://node.example:4433", false),
        ("serial://COM3", false),
    ] {
        assert_eq!(can_carry(&address(text)), carried, "{text}");
    }
}
