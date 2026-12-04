//! A program on a pseudo-terminal: a pty on Unix, ConPTY on Windows.
//!
//! The program's tree is ended the way [`super::spawn`]'s is: a job object on Windows, a process
//! group on Unix. The start itself is each platform's own module, so the terminal's descriptors or
//! handles are never inherited by a program another thread starts at the same time.

#![forbid(unsafe_code)]

use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::knobs::HostDeath;
use bohio_proto::exec::Env;

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
pub use self::unix::{Session, spawn};
#[cfg(windows)]
pub use self::windows::{Session, spawn};

/// `TERM` for a program whose environment does not set it.
pub const DEFAULT_TERM: &str = "xterm-256color";

/// What to start on the terminal.
#[derive(Debug)]
pub struct PtySpec {
    /// The program; looked up on `PATH` when it names no directory.
    pub program: OsString,
    /// Its arguments.
    pub args: Vec<OsString>,
    /// The working directory; the caller's when absent.
    pub cwd: Option<PathBuf>,
    /// Changes to the environment.
    pub env: Env,
    /// Terminal width in columns.
    pub cols: u16,
    /// Terminal height in rows.
    pub rows: u16,
    /// What happens to the program's tree if this process dies without ending it (Unix).
    #[cfg_attr(
        windows,
        allow(
            dead_code,
            reason = "a job object ends a Windows tree whenever its owner is gone"
        )
    )]
    pub on_host_death: HostDeath,
}

/// A program on its terminal.
pub struct Terminal {
    /// Observes and ends the program and its tree.
    pub session: Arc<Session>,
    /// What the terminal produces; ends when the program and everything holding the terminal are
    /// gone, or on Windows when the terminal is closed.
    pub reader: Box<dyn Read + Send>,
    /// What is typed at the terminal.
    pub writer: Arc<Mutex<Box<dyn Write + Send>>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The value of the environment variable `name` in the environment a program starts with after
/// `env`'s changes (cleared, set, then removed), or `None` where it has none.
fn variable(env: &Env, name: &str) -> Option<OsString> {
    // Windows names ignore case.
    let same = |other: &str| {
        if cfg!(windows) {
            other.eq_ignore_ascii_case(name)
        } else {
            other == name
        }
    };
    if env.remove.iter().any(|removed| same(removed)) {
        return None;
    }
    match env.set.iter().find(|(set, _)| same(set)) {
        Some((_, value)) => Some(OsString::from(value)),
        None if env.clear => None,
        None => std::env::var_os(name),
    }
}

/// Where the program starts: the directory asked for, else the account's home directory (`home`
/// names the variable that holds it) when there is one, else where this process is.
fn start_directory(cwd: Option<&PathBuf>, env: &Env, home: &str) -> Option<PathBuf> {
    cwd.cloned().or_else(|| {
        variable(env, home)
            .map(PathBuf::from)
            .filter(|path| path.is_dir())
    })
}
/// A cursor position query (DSR 6).
#[cfg(any(windows, test))]
pub const CURSOR_QUERY: &[u8] = b"\x1b[6n";

/// The answer to [`CURSOR_QUERY`]: row 1, column 1, where a fresh terminal's cursor is.
#[cfg(windows)]
pub const CURSOR_REPORT: &[u8] = b"\x1b[1;1R";

/// Removes cursor position queries from a terminal's output read in chunks, holding back the end of
/// a chunk that may be the start of one.
///
/// ConPTY sends one before its program's first output and holds that output until it is answered,
/// and nothing else is there to answer.
#[cfg(any(windows, test))]
#[derive(Debug, Default)]
pub struct CursorQueries {
    held: Vec<u8>,
}

#[cfg(any(windows, test))]
impl CursorQueries {
    /// The chunk with every whole query removed, and how many there were.
    pub fn filter(&mut self, chunk: &[u8]) -> (Vec<u8>, usize) {
        let mut bytes = std::mem::take(&mut self.held);
        bytes.extend_from_slice(chunk);
        let mut output = Vec::with_capacity(bytes.len());
        let mut asked = 0;
        let mut index = 0;
        while index < bytes.len() {
            let rest = &bytes[index..];
            if rest.starts_with(CURSOR_QUERY) {
                asked += 1;
                index += CURSOR_QUERY.len();
            } else if CURSOR_QUERY.starts_with(rest) {
                self.held = rest.to_vec();
                break;
            } else {
                output.push(bytes[index]);
                index += 1;
            }
        }
        (output, asked)
    }

    /// What was held back, once the output has ended.
    pub fn finish(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.held)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filtered(chunks: &[&[u8]]) -> (Vec<u8>, usize) {
        let mut queries = CursorQueries::default();
        let mut output = Vec::new();
        let mut asked = 0;
        for chunk in chunks {
            let (out, n) = queries.filter(chunk);
            output.extend(out);
            asked += n;
        }
        output.extend(queries.finish());
        (output, asked)
    }

    #[test]
    fn a_cursor_query_is_counted_and_removed_even_across_chunks() {
        assert_eq!(
            filtered(&[b"\x1b[6n\x1b[?9001hready\r\n"]),
            (b"\x1b[?9001hready\r\n".to_vec(), 1)
        );
        assert_eq!(
            filtered(&[b"a\x1b", b"[", b"6", b"nb\x1b[6n"]),
            (b"ab".to_vec(), 2)
        );
    }

    #[test]
    fn other_sequences_and_a_held_tail_pass_through() {
        assert_eq!(
            filtered(&[b"\x1b[6m\x1b[66n", b"\x1b[6"]),
            (b"\x1b[6m\x1b[66n\x1b[6".to_vec(), 0)
        );
    }
}
