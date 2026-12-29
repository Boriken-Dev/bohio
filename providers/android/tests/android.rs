//! The providers against a phone in the test's own process.

mod phone;

use std::sync::Arc;

use bohio_android::{AdbPhones, AdbPhonesConfig, AdbShell, AdbShellConfig, Android, AndroidConfig};
use bohio_api::ask::Nobody;
use bohio_api::contract::{self, ContractSettings};
use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::model::{InputModel, RectModel, TerminalOpen};
use bohio_api::sound::SoundWanted;
use bohio_api::video::VideoWanted;
use bohio_api::{Asker, DiscoverySource, SearchWanted};
use bohio_api::{DesktopSession, DesktopSource, Interval, Terminal, TerminalSource};
use tempfile::TempDir;

use phone::{Manner, Phone, SERIAL, WAIT, packet, size};

const WAIT_MS: u64 = WAIT.as_millis() as u64;

fn shell(phone: &Phone) -> Result<Object<dyn Terminal>, ProviderError> {
    let source = AdbShell::try_from(AdbShellConfig {
        serial: Some(SERIAL.to_owned()),
        adb: None,
        adb_server: phone.server(),
        connect_timeout: Interval::from_secs(10),
    })?;
    source.open(TerminalOpen::default())
}

/// The phone's screen, and the folder that holds scrcpy's server.
fn screen(phone: &Phone) -> (TempDir, Result<Object<dyn DesktopSession>, ProviderError>) {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("scrcpy-server");
    std::fs::write(&file, b"PK the server").unwrap();
    let source = Android::try_from(AndroidConfig {
        serial: Some(SERIAL.to_owned()),
        adb: None,
        adb_server: phone.server(),
        connect_timeout: Interval::from_secs(10),
        server_file: Some(file.to_str().unwrap().to_owned()),
        server_version: None,
        max_size: Some(1280),
        max_fps: None,
        bit_rate: None,
        stay_awake: false,
    })
    .unwrap();
    let session = source.open();
    (folder, session)
}

fn opened(manner: Manner) -> (Arc<Phone>, TempDir, Object<dyn DesktopSession>) {
    let phone = Phone::new(manner);
    let (folder, session) = screen(&phone);
    (phone, folder, session.unwrap())
}

fn read(shell: &Object<dyn Terminal>, wanted: &[u8]) {
    let mut all: Vec<u8> = Vec::new();
    while all.len() < wanted.len() {
        let mut piece = [0; 64];
        let count = shell.read(&mut piece, WAIT_MS).unwrap();
        assert!(count > 0, "it ended after {all:?}");
        all.extend(&piece[..usize::try_from(count).unwrap()]);
    }
    assert_eq!(all, wanted);
}

#[test]
fn a_shell_is_typed_in_and_sized_and_ends_with_its_code() {
    let phone = Phone::new(Manner::default());
    let shell = shell(&phone).unwrap();
    shell.write(b"ls\r").unwrap();
    read(&shell, b"ls\r");
    assert_eq!(shell.read(&mut [0; 8], 0).unwrap(), 0);
    shell.resize(120, 40).unwrap();
    // It was told its size when it opened, and then the new one: rows first.
    let sizes = b"\x05\x0a\0\0\x0024x80,0x0\0\x05\x0b\0\0\x0040x120,0x0\0";
    phone.until(|seen| (seen.shell == sizes).then_some(()));
    shell.write(b"x").unwrap();
    read(&shell, b"x");
    assert_eq!(shell.read(&mut [0; 8], WAIT_MS).unwrap(), -1);
    assert_eq!(shell.exit().unwrap().unwrap().code, Some(3));
    assert_eq!(shell.ending().unwrap(), None);
    let services = phone.until(|seen| Some(seen.services.clone()));
    assert_eq!(
        services,
        ["host:transport:R5CX", "shell,v2,TERM=xterm-256color,pty:"]
    );
}

#[test]
fn an_old_phone_has_a_shell_without_sizes() {
    let phone = Phone::new(Manner {
        is_old: true,
        ..Manner::default()
    });
    let shell = shell(&phone).unwrap();
    shell.write(b"ls\r").unwrap();
    read(&shell, b"ls\r");
    assert!(shell.resize(1, 1).is_err());
}

#[test]
fn a_phone_that_does_not_trust_this_machine_says_what_to_do() {
    let phone = Phone::new(Manner {
        refuses: Some("device unauthorized.\nThis adb server's $ADB_VENDOR_KEYS is not set"),
        ..Manner::default()
    });
    let why = shell(&phone).err().unwrap().to_string();
    assert!(
        why.contains("R5CX: it does not trust this machine yet"),
        "{why}"
    );
    let why = screen(&phone).1.err().unwrap().to_string();
    assert!(why.contains("allow USB debugging"), "{why}");
}

#[test]
fn the_screen_is_described_and_captured_in_parts() {
    let (phone, _folder, session) = opened(Manner::default());
    let state = session.state().unwrap();
    assert_eq!(state.name.as_deref(), Some("Pixel"));
    let display = &state.displays[0];
    assert_eq!((display.width, display.height, display.scale), (3, 2, 2.0));
    let part = RectModel {
        x: 1,
        y: 1,
        width: 2,
        height: 1,
    };
    let size = session.frame_size("0", Some(part)).unwrap();
    assert_eq!((size.width, size.height), (2, 1));
    let mut picture = [0; 6];
    session.capture("0", Some(part), &mut picture).unwrap();
    assert_eq!(picture, [17, 18, 19, 21, 22, 23]);
    assert!(session.frame_size("1", None).is_err());
    phone.until(|seen| (seen.file == b"PK the server").then_some(()));
}

#[test]
fn what_is_typed_and_pointed_arrives_in_order() {
    let (phone, _folder, session) = opened(Manner::default());
    let event = |kind: &str| InputModel {
        kind: kind.to_owned(),
        ..InputModel::default()
    };
    let events = vec![
        InputModel {
            x: Some(2),
            y: Some(99),
            ..event("button")
        },
        InputModel {
            button: Some("right".to_owned()),
            ..event("button")
        },
        InputModel {
            key: Some("control".to_owned()),
            action: Some("press".to_owned()),
            ..event("key")
        },
        InputModel {
            key: Some("c".to_owned()),
            ..event("key")
        },
        InputModel {
            key: Some("control".to_owned()),
            action: Some("release".to_owned()),
            ..event("key")
        },
        InputModel {
            key: Some("ñ".to_owned()),
            ..event("key")
        },
        InputModel {
            text: Some("a\n".to_owned()),
            ..event("text")
        },
    ];
    assert_eq!(session.input(events).unwrap(), 7);
    let touch = |action, pressure: u8, held| {
        let mut touch = vec![2, action, 255, 255, 255, 255, 255, 255, 255, 255];
        // Below the screen is its last row.
        touch.extend([0, 0, 0, 2, 0, 0, 0, 1, 0, 3, 0, 2]);
        touch.extend([pressure, pressure, 0, 0, 0, 1, 0, 0, 0, held]);
        touch
    };
    let key = |up, code, meta| vec![0, up, 0, 0, 0, code, 0, 0, 0, 0, 0, 0, meta, 0];
    let wanted = [
        touch(0, 255, 1),
        touch(1, 0, 0),
        vec![4, 0, 4, 1],
        key(0, 113, 0x30),
        key(0, 31, 0x30),
        key(1, 31, 0x30),
        key(1, 113, 0),
        vec![1, 0, 0, 0, 2, 0xc3, 0xb1],
        vec![1, 0, 0, 0, 1, b'a'],
        key(0, 66, 0),
        key(1, 66, 0),
    ]
    .concat();
    let sent = phone.until(|seen| {
        let sent = seen.control.get("session")?;
        (sent.len() >= wanted.len()).then(|| sent.clone())
    });
    assert_eq!(sent, wanted);
}

#[test]
fn the_clipboard_goes_both_ways() {
    let (phone, _folder, session) = opened(Manner::default());
    assert_eq!(session.clipboard_text().unwrap(), "from before");
    session.set_clipboard_text("hé").unwrap();
    let wanted = b"\x09\0\0\0\0\0\0\0\0\0\0\0\0\x03h\xc3\xa9";
    phone.until(|seen| (seen.control.get("session")? == wanted).then_some(()));
    assert_eq!(session.clipboard_text().unwrap(), "hé");
    phone.copy("on the phone");
    let told = (0..100).any(|_| session.news(WAIT_MS).unwrap().clipboard);
    assert!(told);
    assert_eq!(session.clipboard_text().unwrap(), "on the phone");
}

#[test]
fn the_first_news_names_the_whole_screen_and_a_lost_phone_ends_it() {
    let (phone, _folder, session) = opened(Manner::default());
    let news = session.news(WAIT_MS).unwrap();
    assert_eq!(news.changed[0].area.width, 3);
    // Whether something changes is seen by a video nobody looks at.
    phone.film(&packet(5, &[1]));
    phone.leave();
    let ended = (0..100).find_map(|_| session.news(WAIT_MS).unwrap().ended);
    assert_eq!(ended.unwrap().why, "lost");
    let click = InputModel {
        kind: "button".to_owned(),
        ..InputModel::default()
    };
    assert!(session.input(vec![click]).is_err());
}

#[test]
fn the_video_is_handed_on_with_its_setup_before_each_key() {
    let (phone, _folder, session) = opened(Manner::default());
    let none = session.video(VideoWanted::of(None, &["mpeg2"]));
    assert!(none.is_err());
    let video = session
        .video(VideoWanted::of(None, &["mpeg2", "h264"]))
        .unwrap();
    let format = video.format().unwrap();
    assert_eq!(
        (format.codec.as_str(), format.width, format.height),
        ("h264", 1080, 2340)
    );
    assert_eq!(format.framing.as_deref(), Some("annexb"));
    let first = video.read(WAIT_MS).unwrap();
    assert!(first.packets[0].key && first.format.is_none());
    assert_eq!(first.packets[0].data.0, [0, 0, 1, 0x67, 0, 0, 1, 0x65]);
    video.want_key().unwrap();
    // One is on its way.
    video.want_key().unwrap();
    phone.until(|seen| (seen.control.get("video")? == &[17]).then_some(()));
    phone.film(&size(2340, 1080));
    phone.film(&packet(1 << 62, &[7]));
    phone.film(&packet((1 << 61) | 1500, &[8]));
    let turned = video.read(WAIT_MS).unwrap();
    assert_eq!(turned.format.unwrap().width, 2340);
    assert_eq!(
        (turned.packets[0].at_us, &turned.packets[0].data.0),
        (500, &vec![7, 8])
    );
    let options = phone.until(|seen| {
        let is_video = |service: &&String| service.contains("video=true");
        seen.services.iter().find(is_video).cloned()
    });
    assert!(options.contains("video_codec=h264") && options.contains("max_size=1280"));
    drop(session);
    assert_eq!(video.read(WAIT_MS).unwrap().ended.unwrap().why, "closed");
    drop(video);
    phone
        .until(|seen| (!Phone::runs(seen, "video") && !Phone::runs(seen, "session")).then_some(()));
}

#[test]
fn the_sound_is_handed_on_with_its_times() {
    let (phone, _folder, session) = opened(Manner::default());
    let sound = session.sound(SoundWanted::of(&["flac"])).unwrap();
    let format = sound.format().unwrap();
    assert_eq!(
        (format.codec.as_str(), format.rate, format.channels),
        ("pcm_s16le", 48_000, 2)
    );
    let mut packets = Vec::new();
    while packets.len() < 2 {
        packets.extend(sound.read(WAIT_MS).unwrap().packets);
    }
    let times: Vec<_> = packets
        .iter()
        .map(|packet| (packet.at_us, packet.frames))
        .collect();
    assert_eq!(times, [(0, 2), (41, 1)]);
    drop(sound);
    phone.until(|seen| (!Phone::runs(seen, "audio")).then_some(()));
}

#[test]
fn a_phone_without_sound_says_so() {
    let (_phone, _folder, session) = opened(Manner {
        is_mute: true,
        ..Manner::default()
    });
    let why = session.sound(SoundWanted::default()).err().unwrap();
    assert!(
        why.to_string()
            .contains("Android has that from version 11 on")
    );
}

#[test]
fn another_version_of_the_server_is_called_by_its_own() {
    let (phone, _folder, session) = opened(Manner {
        version: "5.2",
        ..Manner::default()
    });
    assert!(session.state().is_ok());
    let versions = phone.until(|seen| {
        let version = |service: &String| {
            let (_, rest) = service.split_once("scrcpy.Server ")?;
            Some(rest.split(' ').next()?.to_owned())
        };
        Some(seen.services.iter().filter_map(version).collect::<Vec<_>>())
    });
    assert_eq!(versions, ["4.0", "5.2"]);
}

fn phones(phone: &Phone) -> AdbPhones {
    AdbPhones::try_from(AdbPhonesConfig {
        adb: None,
        adb_server: phone.server(),
        connect_timeout: Interval::from_secs(10),
    })
    .unwrap()
}

#[test]
fn the_phones_there_are_are_found() {
    let phone = Phone::new(Manner {
        lists: vec!["R5CX device usb:1 model:Pixel_9\nOTHER offline\n"],
        ..Manner::default()
    });
    let source = phones(&phone);
    contract::discovery(&source, &ContractSettings::default());
    let search = source
        .search(SearchWanted::default(), Nobody.into_object())
        .unwrap();
    let mut found = Vec::new();
    loop {
        let news = search.next(WAIT_MS).unwrap();
        found.extend(news.found);
        if news.ended.is_some() {
            break;
        }
    }
    found.sort_by(|a, b| a.id.cmp(&b.id));
    assert_eq!(found.len(), 2);
    assert!(found[0].ways.is_empty() && found[0].advice.is_some());
    assert_eq!(
        (found[1].name.as_str(), found[1].ways.len()),
        ("Pixel 9", 2)
    );
}

#[test]
fn a_phone_that_is_unplugged_is_gone_and_a_search_let_go_of_ends() {
    let phone = Phone::new(Manner {
        lists: vec!["R5CX device\n", ""],
        ..Manner::default()
    });
    let search = phones(&phone)
        .search(SearchWanted::watching(), Nobody.into_object())
        .unwrap();
    let gone = (0..10).find_map(|_| {
        let news = search.next(WAIT_MS).unwrap();
        assert_eq!(news.ended, None);
        (!news.gone.is_empty()).then_some(news.gone)
    });
    assert_eq!(gone.unwrap(), ["R5CX"]);
    drop(search);
    let ended = |service: &String| service == "nobody tracks";
    phone.until(|seen| seen.services.iter().any(ended).then_some(()));
}
