//! What a node reports of its provider programs.

use std::path::PathBuf;

/// What became of one program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgramState {
    /// Started, and its providers are registered.
    Running,
    /// Could not be started, was refused, or exited and is not (yet) started again.
    Failed,
}

impl ProgramState {
    /// The word the log and `bohio providers` use.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Failed => "failed",
        }
    }
}

/// One `[[providers.program]]`, as the node knows it now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    /// The entry's name.
    pub name: String,
    /// The program file, as the entry named it.
    pub path: PathBuf,
    /// What became of it.
    pub state: ProgramState,
    /// Why, or what it offers.
    pub detail: String,
    /// `sha256:` and the digest of the file's bytes, when it was read.
    pub digest: Option<String>,
    /// Times it was started again after exiting.
    pub restarts: u32,
}

/// A library to run in a process of its own: its place in the report of the libraries and its file.
#[derive(Debug, Clone)]
pub(super) struct Hosted {
    pub(super) index: usize,
    pub(super) file: PathBuf,
}
