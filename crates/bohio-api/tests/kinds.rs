// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The contract of the kinds: each kind's table hash is pinned and `bohio-api.kinds.json` is what this build
//! describes. A change that moves either breaks every provider already built, so it is made on purpose:
//!
//! ```text
//! GUATIAO_WRITE_HEADER=1 cargo test -p bohio-api --test kinds
//! ```
//!
//! rewrites the description, and the pinned hashes below are then updated by hand in the same commit.

use std::path::PathBuf;

use bohio_api::ask::{AskedVtable, AskerVtable, Identity, Question};
use bohio_api::clipboard::{ClipboardContents, ClipboardFormat, ClipboardFormats, ClipboardItem};
use bohio_api::desktop::{DesktopSessionVtable, DesktopSourceVtable};
use bohio_api::discovery::{
    DiscoverySourceVtable, Found, Reachable, SearchNews, SearchVtable, SearchWanted,
};
use bohio_api::exec::{ExecSourceVtable, ProcessVtable};
use bohio_api::files::{DirReaderVtable, DirectoryVtable, FileVtable, FilesSourceVtable};
use bohio_api::guatiao::{Alloc, Schema};
use bohio_api::media::{BlockReaderVtable, MediaSourceVtable};
use bohio_api::model::{
    ChangedArea, Delivery, DesktopNews, DesktopOpen, DirEntryModel, DisplayModel, Ending,
    ExecStart, FileStat, FrameHeader, InputModel, KeyLocks, MediaSlot, Notice, OpenModel,
    PointerModel, PowerState, ProgramSpec, RectModel, SourceInfo, StateModel, TerminalExit,
    TerminalOpen, TimeModel, VfsStat,
};
use bohio_api::power::PowerSourceVtable;
use bohio_api::sound::{SoundFormat, SoundHeard, SoundPacket, SoundSessionVtable, SoundWanted};
use bohio_api::terminal::{TerminalSourceVtable, TerminalVtable};
use bohio_api::video::{VideoFormat, VideoPacket, VideoSeen, VideoSessionVtable, VideoWanted};
use guatiao_serde::Presentation;
use guatiao_serde::text::json;

/// The floor hash of each kind: FNV-1a over every slot's signature.
const HASHES: [(&str, u32); 19] = [
    ("terminal", 4_168_119_332),
    ("terminal_session", 1_879_845_119),
    ("desktop", 1_612_473_616),
    ("desktop_session", 27_463_504),
    ("power", 3_362_560_333),
    ("media", 240_719_559),
    ("block_reader", 3_458_871_641),
    ("exec", 3687812134),
    ("exec_process", 3762830037),
    ("files", 3433662462),
    ("directory", 4168229759),
    ("dir_reader", 3339468807),
    ("file", 316669372),
    ("asker", 1_507_931_759),
    ("asked", 3_331_450_061),
    ("sound_session", 3_619_929_097),
    ("video_session", 850_842_038),
    ("discovery", 2414761341),
    ("search", 357593116),
];

fn actual() -> [(&'static str, u32); 19] {
    [
        ("terminal", TerminalSourceVtable::FLOOR_HASH),
        ("terminal_session", TerminalVtable::FLOOR_HASH),
        ("desktop", DesktopSourceVtable::FLOOR_HASH),
        ("desktop_session", DesktopSessionVtable::FLOOR_HASH),
        ("power", PowerSourceVtable::FLOOR_HASH),
        ("media", MediaSourceVtable::FLOOR_HASH),
        ("block_reader", BlockReaderVtable::FLOOR_HASH),
        ("exec", ExecSourceVtable::FLOOR_HASH),
        ("exec_process", ProcessVtable::FLOOR_HASH),
        ("files", FilesSourceVtable::FLOOR_HASH),
        ("directory", DirectoryVtable::FLOOR_HASH),
        ("dir_reader", DirReaderVtable::FLOOR_HASH),
        ("file", FileVtable::FLOOR_HASH),
        ("asker", AskerVtable::FLOOR_HASH),
        ("asked", AskedVtable::FLOOR_HASH),
        ("sound_session", SoundSessionVtable::FLOOR_HASH),
        ("video_session", VideoSessionVtable::FLOOR_HASH),
        ("discovery", DiscoverySourceVtable::FLOOR_HASH),
        ("search", SearchVtable::FLOOR_HASH),
    ]
}

/// The schema of each model a slot's `value` carries, by name: what a provider written in another language reads.
fn models() -> String {
    fn one<T: Schema>(name: &str) -> String {
        let schema = T::schema_in(Alloc::rust()).expect("a model describes itself");
        let text = json::to_string(&schema, Presentation::new()).expect("written");
        format!("\"{name}\":{text}")
    }
    [
        one::<SourceInfo>("SourceInfo"),
        one::<ProgramSpec>("ProgramSpec"),
        one::<TerminalOpen>("TerminalOpen"),
        one::<TerminalExit>("TerminalExit"),
        one::<Delivery>("Delivery"),
        one::<DisplayModel>("DisplayModel"),
        one::<StateModel>("StateModel"),
        one::<RectModel>("RectModel"),
        one::<FrameHeader>("FrameHeader"),
        one::<InputModel>("InputModel"),
        one::<PowerState>("PowerState"),
        one::<MediaSlot>("MediaSlot"),
        one::<ExecStart>("ExecStart"),
        one::<TimeModel>("TimeModel"),
        one::<FileStat>("FileStat"),
        one::<DirEntryModel>("DirEntryModel"),
        one::<OpenModel>("OpenModel"),
        one::<VfsStat>("VfsStat"),
        one::<Question>("Question"),
        one::<Identity>("Identity"),
        one::<KeyLocks>("KeyLocks"),
        one::<DesktopOpen>("DesktopOpen"),
        one::<DesktopNews>("DesktopNews"),
        one::<ChangedArea>("ChangedArea"),
        one::<Notice>("Notice"),
        one::<Ending>("Ending"),
        one::<PointerModel>("PointerModel"),
        one::<ClipboardFormat>("ClipboardFormat"),
        one::<ClipboardFormats>("ClipboardFormats"),
        one::<ClipboardItem>("ClipboardItem"),
        one::<ClipboardContents>("ClipboardContents"),
        one::<SoundWanted>("SoundWanted"),
        one::<SoundFormat>("SoundFormat"),
        one::<SoundPacket>("SoundPacket"),
        one::<SoundHeard>("SoundHeard"),
        one::<VideoWanted>("VideoWanted"),
        one::<VideoFormat>("VideoFormat"),
        one::<VideoPacket>("VideoPacket"),
        one::<VideoSeen>("VideoSeen"),
        one::<SearchWanted>("SearchWanted"),
        one::<Reachable>("Reachable"),
        one::<Found>("Found"),
        one::<SearchNews>("SearchNews"),
    ]
    .join(",")
}

fn rendered() -> String {
    let kinds = [
        TerminalSourceVtable::description(),
        TerminalVtable::description(),
        DesktopSourceVtable::description(),
        DesktopSessionVtable::description(),
        PowerSourceVtable::description(),
        MediaSourceVtable::description(),
        BlockReaderVtable::description(),
        ExecSourceVtable::description(),
        ProcessVtable::description(),
        FilesSourceVtable::description(),
        DirectoryVtable::description(),
        DirReaderVtable::description(),
        FileVtable::description(),
        AskerVtable::description(),
        AskedVtable::description(),
        SoundSessionVtable::description(),
        VideoSessionVtable::description(),
        DiscoverySourceVtable::description(),
        SearchVtable::description(),
    ];
    let document = format!(
        "{{\"kinds\":[{}],\"models\":{{{}}}}}",
        kinds.join(","),
        models()
    );
    let value = json::from_str(&document, Alloc::rust(), Presentation::new())
        .expect("a kind's description is JSON");
    let mut text = json::to_string_pretty(&value, Presentation::new()).expect("written");
    text.push('\n');
    text
}

#[test]
fn the_committed_description_is_what_this_build_describes() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("bohio-api.kinds.json");
    let fresh = rendered();
    if std::env::var_os("GUATIAO_WRITE_HEADER").is_some() {
        std::fs::write(&path, &fresh).expect("the description is written");
    }
    let committed = std::fs::read_to_string(&path).expect("the kind description is committed");
    assert!(
        committed.replace("\r\n", "\n") == fresh,
        "the committed kind description is not what this build describes. If the change is meant to break providers \
         already built, regenerate it:\n  GUATIAO_WRITE_HEADER=1 cargo test -p bohio-api --test kinds"
    );
}

#[test]
fn each_kinds_table_hash_is_the_pinned_one() {
    let pinned: Vec<_> = HASHES.to_vec();
    let found = actual();
    for ((name, want), (_, have)) in pinned.iter().zip(found.iter()) {
        assert_eq!(
            have, want,
            "the `{name}` kind's table hash changed (now {have}): a provider built before this fails to load. Pin the \
             new hash in the commit that means to break providers"
        );
    }
}

#[test]
fn a_description_carries_the_hash_a_provider_writes() {
    for (description, hash) in [
        (
            TerminalSourceVtable::description(),
            TerminalSourceVtable::FLOOR_HASH,
        ),
        (TerminalVtable::description(), TerminalVtable::FLOOR_HASH),
        (
            DesktopSessionVtable::description(),
            DesktopSessionVtable::FLOOR_HASH,
        ),
        (
            PowerSourceVtable::description(),
            PowerSourceVtable::FLOOR_HASH,
        ),
    ] {
        assert!(
            description.contains(&format!("\"floor_hash\":{hash},")),
            "{description}"
        );
    }
}

#[test]
fn the_description_types_every_model_a_slot_carries() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("bohio-api.kinds.json");
    let text = std::fs::read_to_string(path).expect("the kind description is committed");
    for model in [
        "SourceInfo",
        "TerminalOpen",
        "ExecStart",
        "FileStat",
        "FrameHeader",
        "InputModel",
    ] {
        assert!(text.contains(&format!("\"{model}\"")), "{model}");
    }
    assert!(text.contains("\"properties\""));
    for word in bohio_api::vocab::signal::ALL {
        assert!(!word.is_empty() && word == word.to_lowercase());
    }
}
