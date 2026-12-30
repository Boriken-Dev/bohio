// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The source against a real server, run by hand:
//! `cargo test -p bohio-smb --test real_server -- --ignored`.
//!
//! `BOHIO_SMB_ADDRESS` (a name or address, with an optional `:port`), `BOHIO_SMB_SHARE`, `BOHIO_SMB_USER`,
//! `BOHIO_SMB_DOMAIN` (may be unset) and `BOHIO_SMB_PASSWORD` name the share and the account. Each test works in a
//! folder of its own at the share's top and removes it. A wrong password is sent once per test: mind the account's
//! lockout.

use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::time::{SystemTime, UNIX_EPOCH};

use bohio_api::contract::{self, ContractSettings};
use bohio_api::guatiao::Secret;
use bohio_api::model::OpenModel;
use bohio_api::{Directory, FilesSource};
use bohio_smb::{Smb, SmbSettings};

fn variable(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set"))
}

fn source() -> Smb {
    let address = variable("BOHIO_SMB_ADDRESS");
    let (host, port) = match address.rsplit_once(':') {
        // An IPv6 address without brackets has no port.
        Some((host, port)) if !host.contains(':') || host.ends_with(']') => {
            (host.to_owned(), port.parse().expect("the port"))
        }
        _ => (address.clone(), 445),
    };
    let mut settings = SmbSettings::new(
        &host,
        &variable("BOHIO_SMB_SHARE"),
        &variable("BOHIO_SMB_USER"),
    );
    settings.port = port;
    settings.domain = std::env::var("BOHIO_SMB_DOMAIN").ok();
    settings.password = Some(Secret::new(variable("BOHIO_SMB_PASSWORD")));
    Smb::try_from(settings).expect("the settings")
}

/// Runs `test` in a new folder of the share's top, which is removed whether it passes or not.
fn in_a_folder(what: &str, test: impl FnOnce(&Smb, &str, &dyn Directory)) {
    let source = source();
    let info = source.describe().expect("describe");
    assert!(info.available, "{:?}", info.reason);
    let top = source.open_dir("/").expect("the share's top");
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the clock")
        .as_nanos();
    let name = format!("bohio-{what}-{nanos}");
    top.create_dir(&name, None, false).expect("the folder");
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let path = format!("/{name}");
        let folder = source.open_dir(&path).expect("the folder");
        test(&source, &path, &*folder);
    }));
    let removed = top.remove_dir_all(&name);
    if let Err(panic) = outcome {
        resume_unwind(panic);
    }
    removed.expect("removing the folder");
}

#[test]
#[ignore = "needs a real server: BOHIO_SMB_ADDRESS and the rest"]
fn the_files_contract() {
    in_a_folder("contract", |source, path, _| {
        contract::files(source, path, &ContractSettings::default());
    });
}

fn read_all(directory: &dyn Directory, name: &str, size: usize) -> Vec<u8> {
    let file = directory
        .open_file(
            name,
            OpenModel {
                read: true,
                ..OpenModel::default()
            },
        )
        .expect("open to read");
    let mut bytes = vec![0; size];
    let mut at = 0;
    while at < size {
        let count = file.read_at(at as u64, &mut bytes[at..]).expect("read_at");
        if count == 0 {
            break;
        }
        at += usize::try_from(count).unwrap();
    }
    bytes.truncate(at);
    bytes
}

#[test]
#[ignore = "needs a real server: BOHIO_SMB_ADDRESS and the rest"]
fn what_the_suite_does_not_ask() {
    in_a_folder("more", |_, _, folder| {
        // Larger than one request, so it is cut into several.
        let data: Vec<u8> = (0..3_000_000_u32).map(|i| (i % 251) as u8).collect();
        let write = OpenModel {
            write: true,
            create: true,
            ..OpenModel::default()
        };
        let file = folder.open_file("big", write.clone()).expect("create");
        assert_eq!(file.write_at(0, &data).expect("write"), data.len() as u64);
        file.sync().expect("sync");
        drop(file);
        assert_eq!(read_all(folder, "big", data.len() + 1), data);

        let file = folder
            .open_file(
                "big",
                OpenModel {
                    truncate: true,
                    ..write
                },
            )
            .expect("truncate");
        assert_eq!(file.stat().expect("stat").size, 0);
        file.write_at(0, b"one").expect("write");
        drop(file);

        let append = folder
            .open_file(
                "big",
                OpenModel {
                    append: true,
                    ..OpenModel::default()
                },
            )
            .expect("open to append");
        append.write_at(0, b"two").expect("append");
        drop(append);
        assert_eq!(read_all(folder, "big", 16), b"onetwo");

        folder.set_readonly("big", true).expect("set read-only");
        assert!(folder.stat("big", true).expect("stat").readonly);
        folder.set_readonly("big", false).expect("clear read-only");
        assert!(!folder.stat("big", true).expect("stat").readonly);

        // Characters Windows refuses in a name, which travel as private-use characters.
        let odd = r#"a:b?c"d\e."#;
        folder.open_file(odd, write_new()).expect("an odd name");
        let listing = folder.read_dir(".").expect("list");
        let mut names = Vec::new();
        loop {
            let batch = listing.next(64).expect("next");
            if batch.is_empty() {
                break;
            }
            names.extend(batch.into_iter().map(|entry| entry.name));
        }
        drop(listing);
        assert!(names.iter().any(|name| name == odd), "{names:?}");
        folder.remove_file(odd).expect("remove");
    });
}

fn write_new() -> OpenModel {
    OpenModel {
        write: true,
        create_new: true,
        ..OpenModel::default()
    }
}
