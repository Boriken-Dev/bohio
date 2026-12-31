// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Against a real Windows machine, one source for all of it:
//!
//! ```text
//! BOHIO_NT_ADDRESS=host BOHIO_NT_USER=name BOHIO_NT_PASSWORD=... BOHIO_NT_SHARE=name [BOHIO_NT_DOMAIN=...] \
//!     cargo test -p bohio-nt --test real_server one_source -- --ignored
//! ```
//!
//! The desktop's certificate is trusted whatever it is. `a_restart_is_seen_and_the_machine_comes_back` RESTARTS the machine, and
//! only when `BOHIO_NT_RESTART=yes` is set too; it needs no share.

use std::time::{Duration, Instant};

use bohio_api::contract::ContractSettings;
use bohio_api::exec::STDOUT;
use bohio_api::guatiao::{Map, Secret, Value};
use bohio_api::model::{DesktopOpen, ExecStart, TerminalOpen};
use bohio_api::testing::{FakeAnswer, FakeAsker};
use bohio_api::{DesktopSource, ExecSource, FilesSource, PowerSource, vocab};
use bohio_nt::{Nt, NtSettings, Table};

/// How long anything on the machine is waited for.
const LONG: Duration = Duration::from_secs(60);

fn variable(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("set {name} to run this test"))
}

fn source() -> Nt {
    let mut settings = NtSettings::new(&variable("BOHIO_NT_ADDRESS"), &variable("BOHIO_NT_USER"));
    settings.domain = std::env::var("BOHIO_NT_DOMAIN").ok();
    settings.password = Some(Secret::new(variable("BOHIO_NT_PASSWORD")));
    if let Ok(name) = std::env::var("BOHIO_NT_SHARE") {
        let mut share = Map::new();
        share.set("share", Value::from(name.as_str()));
        settings.smb = Some(Table::new(share));
    }
    Nt::try_from(settings).expect("the settings are accepted")
}

/// Every part is used from the one source, in turn.
#[test]
#[ignore = "needs a real Windows machine: see the file's head"]
fn one_source_serves_a_command_the_prompt_files_and_the_desktop() {
    let source = source();
    bohio_api::contract::exec(
        &source,
        &ExecStart {
            argv: ["cmd.exe", "/c", "echo bohio"].map(str::to_owned).to_vec(),
            ..ExecStart::default()
        },
        &ContractSettings::default(),
    );
    bohio_api::contract::terminal(
        &source,
        TerminalOpen::default(),
        &ContractSettings {
            // Only the machine can have put the two halves together.
            terminal_input: b"'bo' + 'hio'\r",
            terminal_output: Some(b"\nbohio"),
            terminal_output_wait: LONG,
            ..ContractSettings::default()
        },
    );
    files(&source);
    desktop(&source);
}

/// How long the machine has been up, in milliseconds, as a program there says.
fn up(source: &Nt) -> i64 {
    let script = "[Console]::Out.Write([Environment]::TickCount -band 0x7fffffff)";
    let argv = ["powershell.exe", "-NoProfile", "-Command", script];
    let process = source
        .start(ExecStart {
            argv: argv.map(str::to_owned).to_vec(),
            ..ExecStart::default()
        })
        .expect("the program starts");
    let mut said = Vec::new();
    let mut buffer = [0; 256];
    while let Ok(count) = usize::try_from(process.read(STDOUT, &mut buffer, 1000).expect("output"))
    {
        said.extend_from_slice(&buffer[..count]);
    }
    let said = String::from_utf8(said).expect("text");
    said.trim().parse().expect("a number")
}

#[test]
#[ignore = "restarts a real Windows machine: see the file's head"]
fn a_restart_is_seen_and_the_machine_comes_back() {
    assert_eq!(variable("BOHIO_NT_RESTART"), "yes");
    let source = source();
    let state = source.state().expect("its state");
    assert_eq!(
        (state.state.as_str(), state.done),
        (vocab::power_state::ON, true)
    );
    let before = up(&source);

    let began = Instant::now();
    let told = source
        .act(vocab::power::RESET)
        .expect("the restart is taken");
    println!(
        "told after {:?}: {} {}",
        began.elapsed(),
        told.state,
        told.done
    );
    assert!(!told.done);

    let wait = |what: &str, on: bool, longest: Duration| {
        while source.state().is_ok() != on {
            assert!(began.elapsed() < longest, "{what} was not seen");
            std::thread::sleep(Duration::from_secs(1));
        }
        println!("{what} after {:?}", began.elapsed());
    };
    wait("gone", false, Duration::from_secs(180));
    wait("back", true, Duration::from_secs(900));
    let after = up(&source);
    println!("up for {before} ms before and {after} ms after");
    assert!(after < before);
}

fn files(source: &Nt) {
    let top = source.open_dir("/").expect("the share opens");
    let name = format!("bohio-contract-{}", std::process::id());
    top.create_dir(&name, None, false).expect("the folder");
    let suite = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        bohio_api::contract::files(source, &format!("/{name}"), &ContractSettings::default());
    }));
    let removed = top.remove_dir_all(&name);
    if let Err(failed) = suite {
        std::panic::resume_unwind(failed);
    }
    removed.expect("the folder is removed");
}

fn desktop(source: &Nt) {
    let (asker, _) = FakeAsker::answering("ana", |question| {
        if question.identity.is_some() {
            FakeAnswer::Trusts
        } else {
            FakeAnswer::Fills(Vec::new())
        }
    });
    let session = source
        .open_with(DesktopOpen::default(), asker)
        .expect("the desktop opens");
    let display = session.state().expect("its state").displays[0].id.clone();
    let started = Instant::now();
    loop {
        let size = session.frame_size(&display, None).expect("a size");
        let mut picture = vec![0; usize::try_from(size.len()).expect("it fits")];
        match session.capture(&display, None, &mut picture) {
            Ok(_) => break,
            Err(error) => assert!(started.elapsed() < LONG, "no picture: {error:?}"),
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}
