// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The words a source and a host agree on.
//!
//! A word a host does not know is carried and shown as it is, never refused: the vocabularies grow.

/// What a terminal source offers (`SourceInfo::offers`) and lacks (`SourceInfo::lacks`).
pub mod terminal {
    /// Output can be read.
    pub const READ: &str = "read";
    /// Input can be written.
    pub const WRITE: &str = "write";
    /// The source starts programs (a pseudo-terminal does; a serial console does not).
    pub const PROGRAMS: &str = "programs";
    /// The terminal's size can change.
    pub const RESIZE: &str = "resize";
    /// Signals reach the program.
    pub const SIGNALS: &str = "signals";
    /// The program's end carries an exit status.
    pub const EXIT_STATUS: &str = "exit_status";
    /// Programs the source starts get the node's own display: they can read its windows, type into them and set its clipboard.
    pub const X11_FORWARD: &str = "x11_forward";
    /// Opening a terminal may ask whoever opens it (`TerminalSource::open_asking`).
    pub const ASKS: &str = "asks";
    /// A BREAK condition can be sent.
    pub const BREAK: &str = "break";
    /// It is a serial line whose speed and framing can be read and changed.
    pub const LINE: &str = "line";
}

/// What a question is about, who answers one and how it ends ([`crate::ask`]).
pub mod ask {
    /// Whether the machine is the one that is meant: the question carries who it says it is.
    pub const IDENTITY: &str = "identity";
    /// The password of an account.
    pub const PASSWORD: &str = "password";
    /// The passphrase that opens a key the host holds.
    pub const PASSPHRASE: &str = "passphrase";
    /// What the far machine wants to know, in its own words: a one-time code, a new password.
    pub const PROMPTS: &str = "prompts";

    /// A person would answer.
    pub const PERSON: &str = "person";
    /// A program would answer, by itself.
    pub const PROGRAM: &str = "program";
    /// Nobody would; as an outcome, nobody was there to ask.
    pub const NOBODY: &str = "nobody";

    /// It was filled in.
    pub const ANSWERED: &str = "answered";
    /// Whoever was asked does not answer this question. The provider goes on without it where it can.
    pub const DECLINED: &str = "declined";
    /// The opening itself is given up, or the link to whoever was asked is gone.
    pub const CANCELLED: &str = "cancelled";
    /// Nobody answered in time.
    pub const TIMED_OUT: &str = "timed_out";
}

/// What a desktop source offers and lacks.
pub mod desktop {
    /// A picture of a display.
    pub const CAPTURE: &str = "capture";
    /// Keyboard and mouse input.
    pub const INPUT: &str = "input";
    /// The clipboard's text.
    pub const CLIPBOARD: &str = "clipboard";
    /// The clipboard in the formats it holds (`DesktopSession::clipboard_formats`).
    pub const CLIPBOARD_FORMATS: &str = "clipboard_formats";
    /// What the desktop plays can be heard (`DesktopSession::sound`).
    pub const SOUND: &str = "sound";
    /// The picture can be had as the video the source has it in (`DesktopSession::video`).
    pub const VIDEO: &str = "video";
    /// The screen's lock can be told.
    pub const LOCK_DETECTION: &str = "lock_detection";
    /// More than one display.
    pub const MULTI_DISPLAY: &str = "multi_display";
    /// What changed is told, area by area (`DesktopSession::news`).
    pub const NEWS: &str = "news";
    /// The pointer's own picture, which the display's then leaves out.
    pub const POINTER_PICTURE: &str = "pointer_picture";
    /// The size of a display can be asked for.
    pub const RESIZE: &str = "resize";
    /// Everything can be asked for again.
    pub const REFRESH: &str = "refresh";
    /// Opening a session may ask whoever opens it (`DesktopSource::open_with`).
    pub const ASKS: &str = "asks";

    /// The answer to a resize: the display has the new size.
    pub const DONE: &str = "done";
    /// The answer to a resize: it was asked for, and `news` tells when the size changed, if it does.
    pub const LATER: &str = "later";
}

/// The formats of a clipboard ([`crate::clipboard`]).
pub mod clipboard {
    /// Text.
    pub const TEXT: &str = "text/plain;charset=utf-8";
    /// Text as a web page has it, a fragment of one, in UTF-8.
    pub const HTML: &str = "text/html";
    /// Formatted text.
    pub const RTF: &str = "text/rtf";
    /// A picture.
    pub const PNG: &str = "image/png";
}

/// What a source of discovery offers, and what is found ([`crate::discovery`]).
pub mod discovery {
    /// A search can go on and tell what comes, changes and goes.
    pub const WATCH: &str = "watch";
    /// Searching may ask whoever searches.
    pub const ASKS: &str = "asks";

    /// There is a terminal.
    pub const TERMINAL: &str = "terminal";
    /// There is a desktop.
    pub const DESKTOP: &str = "desktop";
    /// It leads to other machines, and shows nothing of its own.
    pub const MACHINES: &str = "machines";
}

/// How sound is written, and whose it is ([`crate::sound`]).
pub mod sound {
    /// Samples of 16 bits, signed, the low byte first. Every source has it.
    pub const PCM_S16LE: &str = "pcm_s16le";
    /// Opus, a packet of it in each packet.
    pub const OPUS: &str = "opus";

    /// What the whole computer plays.
    pub const COMPUTER: &str = "computer";
    /// What this session plays, and nothing else.
    pub const SESSION: &str = "session";
}

/// How video is coded ([`crate::video`]).
pub mod video {
    /// H.264.
    pub const H264: &str = "h264";
    /// H.265.
    pub const HEVC: &str = "hevc";
    /// AV1.
    pub const AV1: &str = "av1";
    /// VP8.
    pub const VP8: &str = "vp8";
    /// VP9.
    pub const VP9: &str = "vp9";

    /// Each unit after a start code (`00 00 01`), its setup in the stream: ITU-T H.264, Annex B.
    pub const ANNEX_B: &str = "annexb";
    /// Each unit after its length, big-endian, its setup apart in the form MP4 has.
    pub const LENGTH: &str = "length";
}

/// How the pixels of a picture lie in memory, in the order of their bytes.
pub mod pixels {
    /// Red, green, blue: three bytes.
    pub const RGB8: &str = "rgb8";
    /// Red, green, blue, opacity: four bytes.
    pub const RGBA8: &str = "rgba8";
    /// Blue, green, red, opacity: four bytes.
    pub const BGRA8: &str = "bgra8";
}

/// Why a session is over ([`crate::model::Ending`]).
pub mod ending {
    /// The program, or the far side's own session, came to its end.
    pub const EXITED: &str = "exited";
    /// Somebody closed it.
    pub const CLOSED: &str = "closed";
    /// The device or the link to it is gone.
    pub const LOST: &str = "lost";
    /// The host is stopping.
    pub const STOPPED: &str = "stopped";
    /// It is not allowed, or not any more.
    pub const REFUSED: &str = "refused";
}

/// How much a notice matters ([`crate::model::Notice`]).
pub mod severity {
    /// Good to know.
    pub const INFO: &str = "info";
    /// Something a person should decide about, such as a session that is not encrypted.
    pub const WARNING: &str = "warning";
    /// Something that did not work.
    pub const ERROR: &str = "error";
}

/// What a power source offers: the actions it takes.
pub mod power {
    /// Read the state.
    pub const STATUS: &str = "status";
    /// Power on.
    pub const ON: &str = "on";
    /// Power off at once.
    pub const OFF: &str = "off";
    /// Ask the system to shut down.
    pub const SOFT_OFF: &str = "soft_off";
    /// Power off and on.
    pub const CYCLE: &str = "cycle";
    /// Reset without cutting power.
    pub const RESET: &str = "reset";
    /// A non-maskable interrupt.
    pub const NMI: &str = "nmi";
    /// Every action, in the order a command lists them.
    pub const ACTIONS: [&str; 6] = [ON, OFF, SOFT_OFF, CYCLE, RESET, NMI];
}

/// What a media source offers.
pub mod media {
    /// Read the slots.
    pub const STATUS: &str = "status";
    /// Insert an image named by a URL the source fetches.
    pub const INSERT_URL: &str = "insert_url";
    /// Insert an image the host serves block by block.
    pub const INSERT_READER: &str = "insert_reader";
    /// Eject.
    pub const EJECT: &str = "eject";
}

/// The `kind` of an input event.
pub mod input {
    /// Moves the pointer.
    pub const MOVE: &str = "move";
    /// A button.
    pub const BUTTON: &str = "button";
    /// The wheel.
    pub const SCROLL: &str = "scroll";
    /// A key.
    pub const KEY: &str = "key";
    /// Text typed as it is.
    pub const TEXT: &str = "text";
}

/// A power state's name.
pub mod power_state {
    /// Powered.
    pub const ON: &str = "on";
    /// Not powered.
    pub const OFF: &str = "off";
    /// The source cannot tell.
    pub const UNKNOWN: &str = "unknown";
}

/// What an exec source offers and lacks.
pub mod exec {
    /// Starts a program from an argument vector.
    pub const START: &str = "start";
    /// Standard input.
    pub const STDIN: &str = "stdin";
    /// Standard error apart from standard output.
    pub const STDERR: &str = "stderr";
    /// Signals reach the program.
    pub const SIGNALS: &str = "signals";
    /// A shell kind runs a script.
    pub const SHELL: &str = "shell";
    /// A working directory.
    pub const CWD: &str = "cwd";
    /// Changes to the environment, and starting from an empty one.
    pub const ENV: &str = "env";
    /// A listed program is the one found at that name on the host's `PATH`.
    pub const LISTED: &str = "listed";
    /// Everything the program started ends with it.
    pub const KILL_TREE: &str = "kill_tree";
    /// The program's end carries an exit status.
    pub const EXIT_STATUS: &str = "exit_status";
    /// Programs the source starts get the node's own display: they can read its windows, type into them and set its clipboard.
    pub const X11_FORWARD: &str = "x11_forward";
}

/// What a files source offers and lacks.
pub mod files {
    /// Read a file.
    pub const READ: &str = "read";
    /// Write a file.
    pub const WRITE: &str = "write";
    /// A name cannot leave the directory it is resolved against, whatever links lie on the way.
    pub const CONFINED: &str = "confined";
    /// Symbolic links.
    pub const SYMLINK: &str = "symlink";
    /// Hard links.
    pub const HARD_LINK: &str = "hard_link";
    /// Times can be set.
    pub const SET_TIMES: &str = "set_times";
    /// Permission bits can be set.
    pub const SET_MODE: &str = "set_mode";
    /// The read-only attribute can be set.
    pub const SET_READONLY: &str = "set_readonly";
    /// The space of a file system.
    pub const STATVFS: &str = "statvfs";
    /// A rename replaces its target in one step.
    pub const ATOMIC_REPLACE: &str = "atomic_replace";
    /// A written file can be flushed to the medium.
    pub const SYNC: &str = "sync";
    /// A listing carries each entry's attributes.
    pub const LIST_STATS: &str = "list_stats";
    /// Names are POSIX paths (`/` separators, one root); a source without this word names in the node's own syntax.
    pub const POSIX_PATHS: &str = "posix_paths";
}

/// The `kind` of a [`crate::model::FileStat`].
pub mod file_kind {
    /// A regular file.
    pub const FILE: &str = "file";
    /// A directory.
    pub const DIR: &str = "dir";
    /// A symbolic link.
    pub const SYMLINK: &str = "symlink";
    /// Anything else.
    pub const OTHER: &str = "other";
}

/// The signal words `Terminal::signal` and `Process::signal` take: the wire's `Signal` names.
pub mod signal {
    /// The program is asked to stop what it is doing (`SIGINT`, Ctrl-C).
    pub const INTERRUPT: &str = "interrupt";
    /// The program is asked to end and may clean up (`SIGTERM`).
    pub const TERMINATE: &str = "terminate";
    /// The program's terminal went away (`SIGHUP`).
    pub const HANGUP: &str = "hangup";
    /// The program is asked to end and dump (`SIGQUIT`).
    pub const QUIT: &str = "quit";
    /// `SIGUSR1`.
    pub const USER1: &str = "user1";
    /// `SIGUSR2`.
    pub const USER2: &str = "user2";
    /// The whole tree is ended at once and cannot object (`SIGKILL`).
    pub const KILL: &str = "kill";
    /// Every signal word.
    pub const ALL: [&str; 7] = [INTERRUPT, TERMINATE, HANGUP, QUIT, USER1, USER2, KILL];
}
