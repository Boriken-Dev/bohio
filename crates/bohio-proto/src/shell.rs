//! Shell kinds, shared by the host's capabilities and explicit shell commands, and interactive
//! shell sessions on a terminal (`bohio-shell/1`).
//!
//! The open's metadata is a CBOR [`Request`]. Afterwards every stream message is one frame: a tag
//! byte, then the body. Terminal bytes travel raw behind their tag, never inside CBOR.
//!
//! | Direction | Tag | Frame | Body |
//! | --- | --- | --- | --- |
//! | host to client | `0x01` | [`Output::Started`] | CBOR [`Started`] |
//! | host to client | `0x02` | [`Output::Data`] | raw bytes |
//! | host to client | `0x08` | [`Output::Signalled`] | CBOR [`Signalled`] |
//! | host to client | `0x04` | [`Output::Exit`] | CBOR [`Exit`] |
//! | host to client | `0x05` | [`Output::Error`] | CBOR [`ErrorBody`] |
//! | host to client | `0x0a` | [`Output::Question`] | CBOR [`Question`] |
//! | host to client | `0x0b` | [`Output::Withdrawn`] | CBOR [`Withdrawn`] |
//! | host to client | `0x0c` | [`Output::Notice`] | CBOR [`Notice`] |
//! | host to client | `0x0d` | [`Output::Done`] | CBOR [`Done`] |
//! | client to host | `0x10` | [`Input::Data`] | raw bytes |
//! | client to host | `0x11` | [`Input::Resize`] | CBOR [`Size`] |
//! | client to host | `0x12` | [`Input::Kill`] | empty |
//! | client to host | `0x15` | [`Input::Signal`] | CBOR [`SignalRequest`] |
//! | client to host | `0x16` | [`Input::Answer`] | CBOR [`Answer`] |
//! | client to host | `0x17` | [`Input::Break`] | CBOR [`Break`] |
//! | client to host | `0x18` | [`Input::Line`] | CBOR [`SetLine`] |

use serde::{Deserialize, Serialize};

use crate::codec::{split, tagged};
use crate::error::{Error, ErrorBody};
use crate::exec::Env;
use crate::line::{Break, Done, SetLine};
use crate::notice::Notice;
use crate::session::SessionRequest;
pub use crate::signal::{Signal, SignalRequest, Signalled};
use crate::{Document, decode, encode};

/// A shell a host may offer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ShellKind {
    /// POSIX `sh`.
    Sh,
    /// GNU `bash`.
    Bash,
    /// `zsh`.
    Zsh,
    /// The Windows command interpreter, `cmd`.
    Cmd,
    /// Windows PowerShell, `powershell`.
    Powershell,
    /// PowerShell 7 and later, `pwsh`.
    Pwsh,
    /// A kind a newer peer knows.
    #[serde(other)]
    Other,
}

impl ShellKind {
    /// Every kind this version knows, in the order a host probes for them.
    pub const KNOWN: [Self; 6] = [
        Self::Sh,
        Self::Bash,
        Self::Zsh,
        Self::Cmd,
        Self::Powershell,
        Self::Pwsh,
    ];

    /// The program name looked up on the host's `PATH`; empty for [`ShellKind::Other`].
    pub const fn program(self) -> &'static str {
        match self {
            Self::Sh => "sh",
            Self::Bash => "bash",
            Self::Zsh => "zsh",
            Self::Cmd => "cmd",
            Self::Powershell => "powershell",
            Self::Pwsh => "pwsh",
            Self::Other => "",
        }
    }
}

/// The terminal size a session starts with when the request names none.
pub const DEFAULT_COLS: u16 = 80;
/// The terminal height a session starts with when the request names none.
pub const DEFAULT_ROWS: u16 = 24;
/// The largest width or height a terminal takes: Windows pseudo-consoles hold them as signed
/// 16-bit numbers.
pub const MAX_DIMENSION: u16 = 32_767;

const fn default_cols() -> u16 {
    DEFAULT_COLS
}

const fn default_rows() -> u16 {
    DEFAULT_ROWS
}

/// What to start on the terminal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Program {
    /// One of the shells the host's `info` lists, found on its `PATH`.
    Kind {
        /// Which shell.
        kind: ShellKind,
    },
    /// An explicit program and its arguments, started directly.
    Argv {
        /// The program, then its arguments.
        argv: Vec<String>,
    },
    /// The node's console: whatever its terminal source serves, with no program started. For the `native` source this
    /// is its default shell; for a serial line it is the line. A `Kind` or `Argv` request to a source that starts no
    /// program is `unsupported`.
    Console {
        /// The terminal source; the node's default one when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<String>,
        /// A terminal of this stream's own instead of the console the host's peers share. It ends with the stream. A
        /// source that starts no program has one terminal only (a serial line), and opens the shared one.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        own: bool,
    },
}

/// What a `bohio-shell/1` stream opens: the open's metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    /// The shell or program on the terminal.
    pub program: Program,
    /// The working directory, in the host's native text; the host's own when absent.
    #[serde(default)]
    pub cwd: Option<String>,
    /// Changes to the environment the program starts with. `TERM` is `xterm-256color` unless set.
    #[serde(default)]
    pub env: Env,
    /// Terminal width in columns, 1 to [`MAX_DIMENSION`]. Default [`DEFAULT_COLS`].
    #[serde(default = "default_cols")]
    pub cols: u16,
    /// Terminal height in rows, 1 to [`MAX_DIMENSION`]. Default [`DEFAULT_ROWS`].
    #[serde(default = "default_rows")]
    pub rows: u16,
    /// Milliseconds after which the host ends the program's tree and reports `timed_out`; no deadline when absent.
    /// With `argv` this is `exec` on a terminal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    /// Run as a detached session: a stream that closes detaches the program instead of ending it, and
    /// `bohio-attach/1` picks the terminal up again. Needs the peer's `session` permission.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionRequest>,
    /// Somebody answers what the source asks while it opens: the host may send [`Output::Question`]. Absent, nothing is
    /// asked. A console of a source that asks is then this stream's own, not the one the node's peers share. A request with
    /// a `session` is not asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asks: Option<Asks>,
}

/// Who answers what is asked while a terminal opens.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asks {
    /// `person` or `program`.
    pub answered_by: String,
    /// Whose answers these are, by the client's own naming. What one's answers gave (a login, a trusted machine) serves later
    /// opens of the same name of the same peer, and nobody else. Absent, each open is somebody else's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub who: Option<String>,
}

/// A question that stands until it is answered or withdrawn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Question {
    /// Its number on this stream.
    pub id: u64,
    /// The question: a map with `kind`, `title` and what else its kind has.
    pub question: Document,
}

/// A question needs no answer any more.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Withdrawn {
    /// Its number.
    pub id: u64,
}

/// How a question ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    /// The number of the question.
    pub id: u64,
    /// `answered`, `declined`, `cancelled`, `timed_out` or `nobody`. The host takes another word as `declined`.
    pub outcome: String,
    /// What was filled in, when it was answered: a map by the names of the question's fields. It may hold secrets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub values: Option<Document>,
}

impl Request {
    /// A session on the shell `kind`, at the default size.
    pub fn kind(kind: ShellKind) -> Self {
        Self::new(Program::Kind { kind })
    }

    /// A session on `argv`, started directly, at the default size.
    pub fn argv<I, S>(argv: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self::new(Program::Argv {
            argv: argv.into_iter().map(Into::into).collect(),
        })
    }

    /// A request for the node's console of `source` (its default terminal source when `None`): no program is started.
    pub fn console(source: Option<&str>) -> Self {
        Self::new(Program::Console {
            source: source.map(str::to_owned),
            own: false,
        })
    }

    /// As [`Request::console`], for a terminal of the stream's own where the source can open more than one: on the
    /// `native` source, the host's default shell.
    pub fn own(source: Option<&str>) -> Self {
        Self::new(Program::Console {
            source: source.map(str::to_owned),
            own: true,
        })
    }

    fn new(program: Program) -> Self {
        Self {
            program,
            cwd: None,
            env: Env::default(),
            cols: DEFAULT_COLS,
            rows: DEFAULT_ROWS,
            timeout_ms: None,
            session: None,
            asks: None,
        }
    }

    /// The open's metadata.
    ///
    /// # Errors
    ///
    /// [`Error::Encode`] when the request cannot be written.
    pub fn to_metadata(&self) -> Result<Vec<u8>, Error> {
        encode(self)
    }

    /// Reads a request from an open's metadata.
    ///
    /// # Errors
    ///
    /// [`Error::Decode`] when the bytes are not a request.
    pub fn from_metadata(metadata: &[u8]) -> Result<Self, Error> {
        decode(metadata)
    }
}

/// The program is running on its terminal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Started {
    /// The host's process id of the shell; absent for a console, which starts no program.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    /// The session's id (128 bits as hex), when the request asked for a session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// What the stream serves beyond the first version of the protocol: [`crate::line::BREAK`], [`crate::line::LINE`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub serves: Vec<String>,
}

impl Started {
    /// A report for a program that is not a session.
    pub const fn new(pid: u32) -> Self {
        Self {
            pid: Some(pid),
            session: None,
            serves: Vec::new(),
        }
    }
}

/// Why a session is over.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Ended {
    /// `exited` (the program came to its end), `closed` (somebody closed it), `lost` (the device or the link to it is gone),
    /// `stopped` (the host stopped it) or `refused` (it is not allowed any more). A word that is not known counts as `lost`.
    pub why: String,
    /// More of it, for a person.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// How the session ended.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Exit {
    /// The exit code, when the program ended by itself.
    pub code: Option<i32>,
    /// The signal that ended it, on Unix.
    pub signal: Option<i32>,
    /// The deadline passed and the host ended the tree.
    pub timed_out: bool,
    /// The host ended the tree because the client asked, closed the stream or the deadline passed.
    pub killed: bool,
    /// Why it is over; absent from a host that does not say.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ended: Option<Ended>,
}

/// A terminal size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Size {
    /// Width in columns, 1 to [`MAX_DIMENSION`].
    pub cols: u16,
    /// Height in rows, 1 to [`MAX_DIMENSION`].
    pub rows: u16,
}

/// A frame from the host.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Output {
    /// The program started; the first frame.
    Started(Started),
    /// Bytes the terminal produced: the program's output as a terminal renders it, escape
    /// sequences included.
    Data(Vec<u8>),
    /// The host's answer to a signal frame.
    Signalled(Signalled),
    /// The program ended; the last frame, after every output byte.
    Exit(Exit),
    /// The session could not start or failed; the last frame.
    Error(ErrorBody),
    /// The source asks something before it opens: only before [`Output::Started`], and only when the request has `asks`.
    Question(Question),
    /// A question is withdrawn: an answer to it is dropped.
    Withdrawn(Withdrawn),
    /// A person should be told this. It is not of the terminal's output.
    Notice(Notice),
    /// The answer to a Break or to new line settings.
    Done(Done),
}

/// A frame from the client.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Input {
    /// Bytes typed at the terminal; Enter is a carriage return.
    Data(Vec<u8>),
    /// The terminal changed size.
    Resize(Size),
    /// End the program's tree now.
    Kill,
    /// Deliver a signal to the program; the host answers with a `signalled` frame.
    Signal(Signal),
    /// The answer to a question.
    Answer(Answer),
    /// Hold the serial line in the Break condition.
    Break(Break),
    /// Change the serial line's settings, or ask for them.
    Line(SetLine),
}

const STARTED: u8 = 0x01;
const DATA: u8 = 0x02;
const EXIT: u8 = 0x04;
const ERROR: u8 = 0x05;
const INPUT: u8 = 0x10;
const RESIZE: u8 = 0x11;
const KILL: u8 = 0x12;
const SIGNALLED: u8 = 0x08;
const SIGNAL: u8 = 0x15;
const QUESTION: u8 = 0x0a;
const WITHDRAWN: u8 = 0x0b;
const NOTICE: u8 = 0x0c;
const DONE: u8 = 0x0d;
const ANSWER: u8 = 0x16;
const BREAK: u8 = 0x17;
const LINE: u8 = 0x18;

impl Output {
    /// The frame as one stream message.
    ///
    /// # Errors
    ///
    /// [`Error::Encode`] when a CBOR body cannot be written.
    pub fn encode(&self) -> Result<Vec<u8>, Error> {
        Ok(match self {
            Self::Started(body) => tagged(STARTED, &encode(body)?),
            Self::Data(bytes) => tagged(DATA, bytes),
            Self::Signalled(body) => tagged(SIGNALLED, &encode(body)?),
            Self::Exit(body) => tagged(EXIT, &encode(body)?),
            Self::Error(body) => tagged(ERROR, &encode(body)?),
            Self::Question(body) => tagged(QUESTION, &encode(body)?),
            Self::Withdrawn(body) => tagged(WITHDRAWN, &encode(body)?),
            Self::Notice(body) => tagged(NOTICE, &encode(body)?),
            Self::Done(body) => tagged(DONE, &encode(body)?),
        })
    }

    /// Reads one stream message.
    ///
    /// # Errors
    ///
    /// [`Error::Short`] for an empty message, [`Error::Tag`] for a tag this version does not know,
    /// [`Error::Decode`] for a CBOR body that is not what its tag says.
    pub fn decode(frame: &[u8]) -> Result<Self, Error> {
        let (tag, body) = split(frame)?;
        match tag {
            STARTED => decode(body).map(Self::Started),
            DATA => Ok(Self::Data(body.to_vec())),
            SIGNALLED => decode(body).map(Self::Signalled),
            EXIT => decode(body).map(Self::Exit),
            ERROR => decode(body).map(Self::Error),
            QUESTION => decode(body).map(Self::Question),
            WITHDRAWN => decode(body).map(Self::Withdrawn),
            NOTICE => decode(body).map(Self::Notice),
            DONE => decode(body).map(Self::Done),
            other => Err(Error::Tag(other)),
        }
    }
}

impl Input {
    /// The frame as one stream message.
    ///
    /// # Errors
    ///
    /// [`Error::Encode`] when a CBOR body cannot be written.
    pub fn encode(&self) -> Result<Vec<u8>, Error> {
        Ok(match self {
            Self::Data(bytes) => tagged(INPUT, bytes),
            Self::Resize(size) => tagged(RESIZE, &encode(size)?),
            Self::Kill => tagged(KILL, &[]),
            Self::Signal(signal) => tagged(SIGNAL, &encode(&SignalRequest { signal: *signal })?),
            Self::Answer(body) => tagged(ANSWER, &encode(body)?),
            Self::Break(body) => tagged(BREAK, &encode(body)?),
            Self::Line(body) => tagged(LINE, &encode(body)?),
        })
    }

    /// Reads one stream message.
    ///
    /// # Errors
    ///
    /// [`Error::Short`] for an empty message, [`Error::Tag`] for a tag this version does not know,
    /// [`Error::Decode`] for a CBOR body that is not what its tag says.
    pub fn decode(frame: &[u8]) -> Result<Self, Error> {
        let (tag, body) = split(frame)?;
        match tag {
            INPUT => Ok(Self::Data(body.to_vec())),
            RESIZE => decode(body).map(Self::Resize),
            KILL => Ok(Self::Kill),
            SIGNAL => decode::<SignalRequest>(body).map(|request| Self::Signal(request.signal)),
            ANSWER => decode(body).map(Self::Answer),
            BREAK => decode(body).map(Self::Break),
            LINE => decode(body).map(Self::Line),
            other => Err(Error::Tag(other)),
        }
    }
}
