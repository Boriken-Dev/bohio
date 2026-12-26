// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The terminal kind: a console a peer types at and reads from.
//!
//! A pseudo-terminal that starts a program and a serial line that is a console are the same kind. What differs is
//! `describe`: a serial console lacks `resize`, `signals`, `exit_status` and `programs`.

use guatiao::library::{Object, ProviderError};

use crate::ask::Asker;
use crate::model::{Delivery, Ending, LineModel, Notice, SourceInfo, TerminalExit, TerminalOpen};

/// A source of terminals.
#[guatiao::kind(name = "bohio_terminal")]
pub trait TerminalSource: Send + Sync {
    /// What this source is and can do now; asked at every `info`, never cached by the host.
    ///
    /// # Errors
    ///
    /// Only a source that cannot even describe itself.
    fn describe(&self) -> Result<SourceInfo, ProviderError>;

    /// Opens a terminal. The host has already decided the grant: the request holds what the source needs and nothing
    /// a peer may not ask.
    ///
    /// # Errors
    ///
    /// `NOT_FOUND` (the program), `BAD_VALUE` (a request the source cannot serve, as a program for a console),
    /// `GONE` (the source is unavailable), `BUSY`.
    fn open(&self, request: TerminalOpen) -> Result<Object<dyn Terminal>, ProviderError>;

    /// Opens a terminal as [`TerminalSource::open`] does, asking `asker` what the source needs to know for it. What an
    /// answer gave (a connection logged in, a key trusted) serves only those of the same [`Asker::who`]. A source that asks
    /// offers `asks`; one that does not opens without a question.
    ///
    /// # Errors
    ///
    /// As `open`, and `REFUSED` when an answer was needed and not given, or when none that was given was right.
    #[guatiao(since = 1)]
    fn open_asking(
        &self,
        request: TerminalOpen,
        asker: Object<dyn Asker>,
    ) -> Result<Object<dyn Terminal>, ProviderError> {
        let _ = asker;
        self.open(request)
    }
}

/// One open terminal. Every method takes `&self`: the host reads on one thread and writes on another.
#[guatiao::kind(object, name = "bohio_terminal_session")]
pub trait Terminal: Send + Sync {
    /// Reads output into `dst`, waiting up to `wait_ms` for some. Answers the bytes read; `0` when none came in
    /// time; `-1` when the terminal has ended and nothing more will come.
    ///
    /// # Errors
    ///
    /// `GONE` when the device went away.
    fn read(&self, dst: &mut [u8], wait_ms: u64) -> Result<i64, ProviderError>;

    /// Types `data` at the terminal. Answers the bytes taken, all of them unless the terminal has ended.
    ///
    /// # Errors
    ///
    /// `GONE` when the device went away.
    fn write(&self, data: &[u8]) -> Result<u64, ProviderError>;

    /// Ends the terminal's program and everything it started and closes the terminal. A console that starts no
    /// program has nothing to end and only lets go of its attach. Answers how the program ended.
    ///
    /// # Errors
    ///
    /// Anything the source cannot end.
    fn kill(&self) -> Result<TerminalExit, ProviderError>;

    /// How the program ended, `None` while it runs. A source with no program never ends it by itself.
    ///
    /// # Errors
    ///
    /// `GONE` when the device went away.
    fn exit(&self) -> Result<Option<TerminalExit>, ProviderError>;

    /// The program's process id on the host, when it has one.
    ///
    /// # Errors
    ///
    /// Never, by default.
    fn pid(&self) -> Result<Option<u64>, ProviderError> {
        Ok(None)
    }

    /// Changes the terminal's size.
    ///
    /// # Errors
    ///
    /// `UNSUPPORTED` when the source has no size (it lacks `resize`).
    fn resize(&self, cols: u16, rows: u16) -> Result<(), ProviderError> {
        let _ = (cols, rows);
        Err(ProviderError::unsupported(
            "this terminal has no size to change",
        ))
    }

    /// Delivers a signal by name (`interrupt`, `terminate`, `kill`, `hangup`, `quit`, `user1`, `user2`).
    ///
    /// # Errors
    ///
    /// `UNSUPPORTED` when the source has no program to signal (it lacks `signals`).
    fn signal(&self, name: &str) -> Result<Delivery, ProviderError> {
        let _ = name;
        Err(ProviderError::unsupported(
            "this terminal has no program to signal",
        ))
    }

    /// What a person should be told since this was last asked. It is asked after a read, whatever the read answered. A
    /// node passes it to whoever is attached, and to who attaches later.
    ///
    /// # Errors
    ///
    /// Never, by default.
    #[guatiao(since = 1)]
    fn notices(&self) -> Result<Vec<Notice>, ProviderError> {
        Ok(Vec::new())
    }

    /// Holds the line in the Break condition for `millis` milliseconds, and returns when it is over.
    ///
    /// # Errors
    ///
    /// `UNSUPPORTED` when it has none (the source does not offer `break`), `GONE` when the device went away.
    #[guatiao(since = 2)]
    fn send_break(&self, millis: u64) -> Result<(), ProviderError> {
        let _ = millis;
        Err(ProviderError::unsupported("this terminal has no Break"))
    }

    /// The settings of the serial line, those that are known.
    ///
    /// # Errors
    ///
    /// `UNSUPPORTED` when it is no line (the source does not offer `line`), `GONE` when the device went away.
    #[guatiao(since = 2)]
    fn line(&self) -> Result<LineModel, ProviderError> {
        Err(no_line())
    }

    /// Changes what `line` names of the serial line's settings, for everybody who uses it, and answers them all as they are
    /// then. They hold until they are changed again or the source is built anew.
    ///
    /// # Errors
    ///
    /// As `line`, and `BAD_VALUE` for a setting no line has. The line is then as it was.
    #[guatiao(since = 2)]
    fn set_line(&self, line: LineModel) -> Result<LineModel, ProviderError> {
        let _ = line;
        Err(no_line())
    }

    /// Why the terminal is over, when the source knows more than that its program ended: the link to the machine was lost, the
    /// device is gone. `None` while it goes on, and for a program that came to its own end. It is asked after `read` answered
    /// `-1` and after `exit` answered; a console whose `read` answers `-1` ends with it.
    ///
    /// # Errors
    ///
    /// Never, by default.
    #[guatiao(since = 2)]
    fn ending(&self) -> Result<Option<Ending>, ProviderError> {
        Ok(None)
    }
}

fn no_line() -> ProviderError {
    ProviderError::unsupported("this terminal is no serial line")
}
