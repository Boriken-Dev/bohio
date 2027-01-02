#![doc = include_str!("../README.md")]
#![cfg_attr(docsrs, feature(doc_cfg))]

pub mod codec;
pub mod compress;
pub mod control;
mod document;
pub mod error;
pub mod exec;
pub mod forward;
pub mod fs;
pub mod gateway;
pub mod git;
pub mod gui;
pub mod hash;
pub mod info;
pub mod line;
pub mod local;
pub mod media;
pub mod notice;
pub mod power;
pub mod search;
pub mod session;
pub mod shell;
pub mod signal;
pub mod vscode;
pub mod walk;

pub use codec::{DEFAULT_DEPTH, decode, decode_with_depth, encode};
pub use document::Document;
pub use error::{Error, ErrorBody, ErrorCode};
pub use info::PROTOCOL_VERSION;

/// The protocol names a stream is opened with; the open's metadata is the request.
pub mod protocol {
    /// Control calls: hello, info and the small filesystem calls.
    pub const CONTROL: &str = "bohio/1";
    /// One process, run to its exit.
    pub const EXEC: &str = "bohio-exec/1";
    /// One interactive shell on a terminal.
    pub const SHELL: &str = "bohio-shell/1";
    /// One file read, streamed.
    pub const READ: &str = "bohio-read/1";
    /// One file written, streamed.
    pub const WRITE: &str = "bohio-write/1";
    /// The entries of a tree, streamed.
    pub const WALK: &str = "bohio-walk/1";
    /// The lines of many files that match a pattern, found on the host and streamed.
    pub const SEARCH: &str = "bohio-search/1";
    /// Digests of many files, streamed.
    pub const HASH: &str = "bohio-hash/1";
    /// One connection from the host to a target, then its raw bytes both ways.
    pub const CONNECT: &str = "bohio-connect/1";
    /// `cabuya`'s `tcp/1`, served under the same grant as [`CONNECT`]: the open's metadata is `HOST:PORT`
    /// text and the stream is raw bytes at once, with no answer before them.
    pub const TCP: &str = "tcp/1";
    /// One view of a desktop: snapshots, keyboard and mouse input and the clipboard's text.
    pub const GUI: &str = "bohio-gui/1";
    /// One listener on the host for a peer; each arrival is announced on the stream.
    pub const LISTEN: &str = "bohio-listen/1";
    /// One arrival of a [`LISTEN`] listener, then its raw bytes both ways.
    pub const ACCEPT: &str = "bohio-accept/1";
    /// A detached session's output and input picked up again, from an offset.
    pub const ATTACH: &str = "bohio-attach/1";
    /// The system's power, through a power source: one request, one answer.
    pub const POWER: &str = "bohio-power/1";
    /// Virtual media, through a media source: one request, one answer.
    pub const MEDIA: &str = "bohio-media/1";
    /// The VS Code server of the host: install it, start it, and reach it, one stream for each operation.
    pub const VSCODE: &str = "bohio-vscode/1";
    /// One fetch from or push to a git repository of the host.
    pub const GIT: &str = "bohio-git/1";
    /// The machines the host leads to, and each change to them.
    pub const MACHINES: &str = "bohio-machines/1";
    /// One machine the host leads to: one answer, then a link of its own to that machine's node.
    pub const MACHINE: &str = "bohio-machine/1";
    /// How one of those machines is reached, read and changed: one act, one answer.
    pub const MACHINE_CHANGE: &str = "bohio-machine-change/1";
}
