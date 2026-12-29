//! Desktop backends: what a node serves of the screen it runs in.
//!
//! `input`, `session`, `clipping` and `heard` hold the rules that need no operating system (the keys and the pointer's
//! coordinates, what a session's answers mean, the clipboard's text, its HTML and its pictures, the sound that waits for its
//! listener) and are tested on every platform. The files named `windows` are the Windows backend and `macos` the macOS one: they are among the files of the crate that hold `unsafe`, each call
//! that has no safe binding is commented where it is made, and `tests/unsafe_files.rs` lists the files and says why
//! each needed it. The X11 backend (the `bohio-x11` crate) is the Linux backend over an
//! X display, in safe Rust; `wayland` (feature `gui-wayland`) is the one over the desktop portals and PipeWire, also
//! safe. `mac_rules` holds the macOS backend's rules, tested everywhere.

#[cfg(feature = "gui")]
#[cfg_attr(
    not(windows),
    allow(
        dead_code,
        reason = "the rules are the Windows backend's and are tested on every platform"
    )
)]
mod clipping;
#[cfg(any(test, windows, target_os = "linux", target_os = "macos"))]
mod heard;
#[cfg_attr(
    not(windows),
    allow(
        dead_code,
        reason = "the rules are the Windows backend's and are tested on every platform"
    )
)]
mod input;
#[cfg_attr(
    not(target_os = "macos"),
    allow(
        dead_code,
        reason = "the rules are the macOS backend's and are tested on every platform"
    )
)]
mod mac_rules;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
mod macos_sound;
#[cfg(target_os = "linux")]
mod own;
#[cfg(target_os = "linux")]
mod pulse;
#[cfg_attr(
    not(windows),
    allow(
        dead_code,
        reason = "the rules are the Windows backend's and are tested on every platform"
    )
)]
mod session;
#[cfg(all(target_os = "linux", feature = "gui-wayland"))]
mod wayland;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
mod windows_capture;
#[cfg(windows)]
mod windows_clipboard;
#[cfg(windows)]
mod windows_sound;

#[cfg(target_os = "macos")]
pub use self::macos::{MacosDesktop, MacosSettings};
#[cfg(target_os = "linux")]
pub use self::own::{
    OwnServer, OwnSession, RuntimeDirError, check_runtime_dir, display as own_display, own_uid,
    runtime_dir as own_runtime_dir,
};
#[cfg(target_os = "linux")]
pub(crate) use self::pulse::Pulse;
#[cfg(all(target_os = "linux", feature = "gui-wayland"))]
pub use self::wayland::{Persist, WaylandDesktop, WaylandSettings};
#[cfg(windows)]
pub use self::windows::{WindowsDesktop, WindowsSettings};
