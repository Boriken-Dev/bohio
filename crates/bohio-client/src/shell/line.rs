//! The Break and the settings of a serial line behind a terminal.

use std::hash::{BuildHasher as _, Hasher as _, RandomState};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use bohio_proto::line::{BREAK, Break, LINE, LineSettings, SetLine};
use bohio_proto::shell::Input;
use bohio_proto::{ErrorBody, ErrorCode};

use super::Shell;
use crate::Error;

/// The numbers of a stream's requests. They start anywhere: an answer to whoever was attached before is not taken for one's
/// own.
#[derive(Debug)]
pub(super) struct Numbers(AtomicU64);

impl Default for Numbers {
    fn default() -> Self {
        Self(AtomicU64::new(
            RandomState::new().build_hasher().finish() >> 16,
        ))
    }
}

impl Numbers {
    fn next(&self) -> u64 {
        self.0.fetch_add(1, Ordering::Relaxed)
    }
}

impl Shell {
    /// Whether the host serves `word` ([`BREAK`], [`LINE`]) on this terminal.
    pub fn serves(&self, word: &str) -> bool {
        self.serves.iter().any(|served| served == word)
    }

    /// Holds the serial line in the Break condition for `time` ([`bohio_proto::line::MAX_BREAK_MS`] at most; under a
    /// millisecond is one). Answers the number that [`Event::Done`](super::Event::Done) carries once it is over.
    ///
    /// # Errors
    ///
    /// [`Error::Remote`] `unsupported` when the host does not serve it, [`Error::Transport`] when the channel failed.
    pub fn send_break(&self, time: Duration) -> Result<u64, Error> {
        self.must_serve(BREAK)?;
        let id = self.numbers.next();
        let millis = u64::try_from(time.as_millis()).unwrap_or(u64::MAX).max(1);
        self.send(&Input::Break(Break { id, millis }).encode()?)?;
        Ok(id)
    }

    /// Changes what `line` names of the serial line's settings, for everybody who uses the line; with nothing named it only
    /// asks. Answers the number of the [`Event::Done`](super::Event::Done) that has the line as it is then.
    ///
    /// # Errors
    ///
    /// As [`Shell::send_break`].
    pub fn set_line(&self, line: LineSettings) -> Result<u64, Error> {
        self.must_serve(LINE)?;
        let id = self.numbers.next();
        self.send(&Input::Line(SetLine { id, line }).encode()?)?;
        Ok(id)
    }

    fn must_serve(&self, word: &str) -> Result<(), Error> {
        if self.serves(word) {
            return Ok(());
        }
        Err(Error::Remote(ErrorBody::new(
            ErrorCode::Unsupported,
            format!("the host does not serve {word} on this terminal"),
        )))
    }
}
