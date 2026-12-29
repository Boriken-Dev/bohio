//! The two providers against a real phone. It changes the phone's clipboard, and presses and types nothing.
//!
//! `PHONE_SERIAL`, `PHONE_ADB_SERVER` (when it is not the usual one) and `SCRCPY_SERVER` (the file) say which. With
//! `PHONE_VIDEO=1` its encoders are tried too.

use bohio_android::{AdbShell, AdbShellConfig, Android, AndroidConfig};
use bohio_api::model::{ProgramSpec, TerminalOpen};
use bohio_api::sound::SoundWanted;
use bohio_api::video::VideoWanted;
use bohio_api::{DesktopSource, Interval, TerminalSource};

fn said(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

fn adb_server() -> String {
    said("PHONE_ADB_SERVER").unwrap_or_else(|| "127.0.0.1:5037".to_owned())
}

#[test]
#[ignore = "it needs a phone"]
fn a_program_runs_in_its_shell() {
    let source = AdbShell::try_from(AdbShellConfig {
        serial: said("PHONE_SERIAL"),
        adb: None,
        adb_server: adb_server(),
        connect_timeout: Interval::from_secs(15),
    })
    .unwrap();
    let request = TerminalOpen {
        program: Some(ProgramSpec {
            argv: ["sh", "-c", "stty size; echo \"it's $TERM\"; exit 7"]
                .map(str::to_owned)
                .to_vec(),
            ..ProgramSpec::default()
        }),
        cols: 101,
        rows: 37,
        ..TerminalOpen::default()
    };
    let shell = source.open(request).unwrap();
    let mut printed = Vec::new();
    loop {
        let mut piece = [0; 256];
        let count = shell.read(&mut piece, 10_000).unwrap();
        assert_ne!(count, 0, "it prints nothing more and does not end");
        let Ok(count) = usize::try_from(count) else {
            break;
        };
        printed.extend(&piece[..count]);
    }
    let printed = String::from_utf8_lossy(&printed);
    println!("{printed}");
    assert!(printed.contains("it's xterm-256color"), "{printed}");
    assert_eq!(shell.exit().unwrap().unwrap().code, Some(7));
}

#[test]
#[ignore = "it needs a phone"]
fn its_screen_is_shown() {
    let source = Android::try_from(AndroidConfig {
        serial: said("PHONE_SERIAL"),
        adb: None,
        adb_server: adb_server(),
        connect_timeout: Interval::from_secs(15),
        server_file: said("SCRCPY_SERVER"),
        server_version: None,
        max_size: None,
        max_fps: None,
        bit_rate: None,
        stay_awake: false,
    })
    .unwrap();
    let session = source.open().unwrap();
    let state = session.state().unwrap();
    println!("{state:?}");
    let size = session.frame_size("0", None).unwrap();
    let mut picture = vec![0; usize::try_from(size.len()).unwrap()];
    let begun = std::time::Instant::now();
    session.capture("0", None, &mut picture).unwrap();
    println!("a picture of {size:?} took {:?}", begun.elapsed());
    assert!(picture.iter().any(|byte| *byte != picture[0]));

    session.set_clipboard_text("from here, ñ").unwrap();
    // Another one asks the phone itself.
    let other = source.open().unwrap();
    assert_eq!(other.clipboard_text().unwrap(), "from here, ñ");
    assert!(!session.news(0).unwrap().changed.is_empty());

    match session.sound(SoundWanted::of(&["opus"])) {
        Ok(sound) => println!("sound: {:?}", sound.format()),
        Err(why) => println!("sound: {why}"),
    }
    if said("PHONE_VIDEO").is_some() {
        for codec in ["h264", "hevc", "av1"] {
            match session.video(VideoWanted::of(None, &[codec])) {
                Ok(video) => {
                    let first = video.read(10_000).unwrap();
                    println!(
                        "{:?}, first {} bytes",
                        video.format().unwrap(),
                        first.packets[0].data.0.len()
                    );
                    assert!(first.packets[0].key);
                    video.want_key().unwrap();
                    let mut seen = video.read(10_000).unwrap();
                    while !seen.packets.iter().any(|packet| packet.key) {
                        assert_eq!(seen.ended, None);
                        seen = video.read(10_000).unwrap();
                    }
                }
                Err(why) => println!("{codec}: {why}"),
            }
        }
    }
}
