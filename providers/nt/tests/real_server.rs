// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Against a real Windows machine, one source for all of it:
//!
//! ```text
//! BOHIO_NT_ADDRESS=host BOHIO_NT_USER=name BOHIO_NT_PASSWORD=... BOHIO_NT_SHARE=name [BOHIO_NT_DOMAIN=...] \
//!     cargo test -p bohio-nt --test real_server -- --ignored
//! ```
//!
//! The desktop's certificate is trusted whatever it is. Nothing is switched off or restarted.

use std::time::{Duration, Instant};

use bohio_api::contract::ContractSettings;
use bohio_api::guatiao::{Map, Secret, Value};
use bohio_api::model::{DesktopOpen, ExecStart, TerminalOpen};
use bohio_api::testing::{FakeAnswer, FakeAsker};
use bohio_api::{DesktopSource, FilesSource};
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
    let mut share = Map::new();
    share.set("share", Value::from(variable("BOHIO_NT_SHARE").as_str()));
    settings.smb = Some(Table::new(share));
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
