//! What git starts for a remote `bohio::HOST/PATH`: `bohio git-remote`, of the `bohio` beside this file, else of the `PATH`.

#![forbid(unsafe_code)]

use std::path::PathBuf;
use std::process::{Command, ExitCode, ExitStatus};

fn main() -> ExitCode {
    let name = format!("bohio{}", std::env::consts::EXE_SUFFIX);
    let beside = std::env::current_exe()
        .and_then(|this| this.canonicalize())
        .map(|this| this.with_file_name(&name))
        .ok()
        .filter(|program| program.is_file());
    let program = beside.unwrap_or_else(|| PathBuf::from(&name));
    let mut command = Command::new(&program);
    command.arg("git-remote").args(std::env::args_os().skip(1));
    // On Unix this program becomes that one; elsewhere it waits for it.
    #[cfg(unix)]
    let ended: std::io::Result<ExitStatus> =
        Err(std::os::unix::process::CommandExt::exec(&mut command));
    #[cfg(not(unix))]
    let ended: std::io::Result<ExitStatus> = command.status();
    match ended {
        Ok(status) => ExitCode::from(
            status
                .code()
                .and_then(|code| u8::try_from(code).ok())
                .unwrap_or(1),
        ),
        Err(error) => {
            eprintln!(
                "git-remote-bohio: {} does not start: {error}",
                program.display()
            );
            ExitCode::from(1)
        }
    }
}
