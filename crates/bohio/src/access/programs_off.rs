//! A build without feature `programs`: every provider program, and every library that would run in a process of its own, is
//! reported as failed.

use std::path::Path;
use std::sync::Mutex;

use bohio_api::guatiao::library::Registry;

use super::program::{Hosted, Program, ProgramState};
use crate::config::ProvidersConfig;

/// The program entries of a node, none of which runs.
#[derive(Debug, Default)]
pub(super) struct Programs {
    programs: Vec<Program>,
    hosted: Vec<(usize, Program)>,
}

impl Programs {
    pub(super) fn start(_: &mut Registry, config: &ProvidersConfig, hosted: &[Hosted]) -> Self {
        let entries = config.program.iter().enumerate();
        Self {
            programs: entries
                .map(|(index, program)| {
                    failed(program.label(index), Path::new(&program.command[0]))
                })
                .collect(),
            hosted: hosted
                .iter()
                .map(|library| {
                    let name = format!("library:{}", library.file.display());
                    (library.index, failed(name, &library.file))
                })
                .collect(),
        }
    }

    pub(super) fn hosted_report(&self) -> Vec<(usize, Program)> {
        self.hosted.clone()
    }

    pub(super) fn report(&self) -> Vec<Program> {
        self.programs.clone()
    }

    pub(super) fn restart(&self, _: &Mutex<Registry>) -> Vec<String> {
        Vec::new()
    }
}

fn failed(name: String, path: &Path) -> Program {
    let detail = "this build starts no provider programs (feature `programs`)".to_owned();
    tracing::error!("provider program {name}: failed: {detail}");
    Program {
        name,
        path: path.to_owned(),
        state: ProgramState::Failed,
        detail,
        digest: None,
        restarts: 0,
    }
}
