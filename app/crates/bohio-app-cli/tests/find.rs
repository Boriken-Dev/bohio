//! A search with a kept source, against a stand-in for adb's server on loopback.

mod support;

use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;

use bohio_app_collection::{Record, Source};

use support::*;

const PHONE: &str = "R5CT\tdevice product:tab model:Galaxy_Tab device:tab transport_id:1\n";

/// adb's server, asked once for its phones, and the source that asks it.
fn phones(home: &Home, times: usize) {
    let server = TcpListener::bind("127.0.0.1:0").expect("a port");
    let mut source = Source::default();
    source.id = "s-phones".to_owned();
    source.name = "The phones".to_owned();
    source.provider = "adb-phones".to_owned();
    let place = server.local_addr().expect("bound").to_string();
    source
        .options
        .insert("adb_server".to_owned(), place.as_str().into());
    home.keep(Record::Source(source));
    thread::spawn(move || {
        for _ in 0..times {
            let (mut asker, _) = server.accept().expect("an asker");
            let mut length = [0; 4];
            asker.read_exact(&mut length).expect("a length");
            let length = std::str::from_utf8(&length).expect("text");
            let mut service = vec![0; usize::from_str_radix(length, 16).expect("hex")];
            asker.read_exact(&mut service).expect("a service");
            assert_eq!(service, b"host:devices-l");
            write!(asker, "OKAY{:04x}{PHONE}", PHONE.len()).expect("said");
        }
    });
}

#[test]
fn what_a_kept_source_finds_is_told_once() {
    let home = Home::new();
    phones(&home, 2);
    let said = run(&home, &["find", "The phones"], None, typed(""));
    assert_eq!(said.status, 0, "{said:?}");
    let phone = said
        .out
        .lines()
        .find(|line| line.contains("adb://R5CT"))
        .expect("the phone");
    assert!(phone.contains("Galaxy"), "{said:?}");

    let json = run(
        &home,
        &["find", "s-phones", "--format", "json"],
        None,
        typed(""),
    );
    assert_eq!(json.status, 0, "{json:?}");
    for words in ["\"machines\"", "\"id\": \"R5CT\"", "adb+shell://R5CT"] {
        assert!(json.out.contains(words), "{words}: {json:?}");
    }
}

#[test]
fn a_source_that_is_not_kept_makes_nothing() {
    let home = Home::new();
    let said = run(&home, &["find", "nothing"], None, typed(""));
    assert_eq!(said.status, 2, "{said:?}");
    assert!(home.is_empty());
}
