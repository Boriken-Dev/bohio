// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The power kind, by `shutdown.exe` over the exec part: a machine that is told to is off or restarting, and nothing here
//! can switch it on again.

use bohio_api::exec::{STDERR, STDOUT};
use bohio_api::guatiao::Status;
use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::model::{ExecStart, PowerState, SourceInfo, TerminalExit};
use bohio_api::{ExecSource, Process, unavailable, vocab};

const PROGRAM: &str = "shutdown.exe";
/// `shutdown.exe`'s exit code when the account may not do it (the system's `ERROR_ACCESS_DENIED`).
const DENIED: i64 = 5;
/// How long one wait for the program lasts before the next, in milliseconds.
const WAIT_MS: u64 = 100;
/// How much of what the program says is kept for the error.
const SAID: usize = 2048;

pub(crate) fn describe() -> SourceInfo {
    use vocab::power as word;
    SourceInfo::new(
        crate::ID,
        &[word::STATUS, word::OFF, word::SOFT_OFF, word::RESET],
        &[word::ON, word::CYCLE, word::NMI],
    )
}

/// The program's arguments for `action`; none for `status`, which runs nothing.
pub(crate) fn arguments(action: &str) -> Result<Option<&'static [&'static str]>, ProviderError> {
    use vocab::power as word;
    Ok(match action {
        word::STATUS => None,
        // Programs with unsaved work may hold this one up.
        word::SOFT_OFF => Some(&["/s", "/t", "0"]),
        word::OFF => Some(&["/s", "/f", "/t", "0"]),
        word::RESET => Some(&["/r", "/f", "/t", "0"]),
        word::ON | word::CYCLE | word::NMI => {
            return Err(ProviderError::unsupported(&format!(
                "Windows cannot do `{action}` to itself"
            )));
        }
        _ => {
            return Err(ProviderError::new(
                Status::GUATIAO_ERR_BAD_VALUE,
                &format!("`{action}` is not a power action"),
            ));
        }
    })
}

fn told(state: &str, done: bool) -> PowerState {
    PowerState {
        state: state.to_owned(),
        done,
    }
}

/// On, when the machine answers.
pub(crate) fn state(exec: &dyn ExecSource) -> Result<PowerState, ProviderError> {
    let info = exec.describe()?;
    if info.available {
        Ok(told(vocab::power_state::ON, true))
    } else {
        Err(unavailable(
            info.reason
                .as_deref()
                .unwrap_or("the machine does not answer"),
        ))
    }
}

/// What the program said and how it ended.
fn finish(process: &Object<dyn Process>) -> Result<(String, TerminalExit), ProviderError> {
    let mut said = Vec::new();
    let mut open = [true, true];
    let mut buffer = [0; 512];
    while open[0] || open[1] {
        for (at, stream) in [STDOUT, STDERR].into_iter().enumerate() {
            if !open[at] {
                continue;
            }
            match usize::try_from(process.read(stream, &mut buffer, WAIT_MS)?) {
                Ok(count) => {
                    let room = SAID.saturating_sub(said.len());
                    said.extend_from_slice(&buffer[..count.min(room)]);
                }
                Err(_) => open[at] = false,
            }
        }
    }
    loop {
        if let Some(exit) = process.wait(WAIT_MS)? {
            return Ok((String::from_utf8_lossy(&said).trim().to_owned(), exit));
        }
    }
}

pub(crate) fn act(exec: &dyn ExecSource, action: &str) -> Result<PowerState, ProviderError> {
    let Some(arguments) = arguments(action)? else {
        return state(exec);
    };
    let process = exec.start(ExecStart {
        argv: std::iter::once(PROGRAM)
            .chain(arguments.iter().copied())
            .map(str::to_owned)
            .collect(),
        ..ExecStart::default()
    })?;
    // A connection lost once the program runs may be the machine going down: what came of it is not known.
    let Ok((said, exit)) = finish(&process) else {
        return Ok(told(vocab::power_state::UNKNOWN, false));
    };
    match exit.code {
        // It was told; it is still up while it closes its programs.
        Some(0) => Ok(told(vocab::power_state::ON, false)),
        code => Err(ProviderError::new(
            if code == Some(DENIED) {
                Status::GUATIAO_ERR_REFUSED
            } else {
                Status::GUATIAO_ERR_INTERNAL
            },
            &format!(
                "{PROGRAM} {}: {said}",
                code.map_or_else(|| "was ended".to_owned(), |code| format!("answered {code}"))
            ),
        )),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use bohio_api::exec::STDERR;
    use bohio_api::guatiao::Status;
    use bohio_api::guatiao::library::{Object, ProviderError};
    use bohio_api::model::{ExecStart, SourceInfo, TerminalExit};
    use bohio_api::{ExecSource, Process, unavailable};

    use super::{act, state};

    /// What the fake machine does with a program.
    #[derive(Clone, Copy)]
    enum Does {
        Exits(i64),
        Drops,
        Away,
    }

    struct Machine {
        does: Does,
        ran: Arc<Mutex<Vec<Vec<String>>>>,
    }

    impl ExecSource for Machine {
        fn describe(&self) -> Result<SourceInfo, ProviderError> {
            let info = SourceInfo::new("fake", &[], &[]);
            Ok(match self.does {
                Does::Away => info.unavailable("nobody there"),
                _ => info,
            })
        }

        fn start(&self, request: ExecStart) -> Result<Object<dyn Process>, ProviderError> {
            self.ran.lock().unwrap().push(request.argv);
            Ok(Ran {
                does: self.does,
                said: Mutex::new(Some(b"Access is denied.(5)\r\n".to_vec())),
            }
            .into_object())
        }
    }

    struct Ran {
        does: Does,
        said: Mutex<Option<Vec<u8>>>,
    }

    impl Process for Ran {
        fn read(&self, stream: u8, dst: &mut [u8], _: u64) -> Result<i64, ProviderError> {
            if matches!(self.does, Does::Drops) {
                return Err(unavailable("the connection was lost"));
            }
            match self.said.lock().unwrap().take_if(|_| stream == STDERR) {
                Some(said) if matches!(self.does, Does::Exits(5)) => {
                    dst[..said.len()].copy_from_slice(&said);
                    Ok(said.len() as i64)
                }
                _ => Ok(-1),
            }
        }

        fn write(&self, _: &[u8]) -> Result<u64, ProviderError> {
            Ok(0)
        }

        fn close_input(&self) -> Result<(), ProviderError> {
            Ok(())
        }

        fn wait(&self, _: u64) -> Result<Option<TerminalExit>, ProviderError> {
            let Does::Exits(code) = self.does else {
                return Err(unavailable("the connection was lost"));
            };
            Ok(Some(TerminalExit {
                code: Some(code),
                signal: None,
            }))
        }

        fn kill(&self) -> Result<TerminalExit, ProviderError> {
            Ok(TerminalExit::default())
        }
    }

    fn machine(does: Does) -> (Machine, Arc<Mutex<Vec<Vec<String>>>>) {
        let ran = Arc::default();
        (
            Machine {
                does,
                ran: Arc::clone(&ran),
            },
            ran,
        )
    }

    #[test]
    fn each_action_runs_shutdown_with_its_arguments() {
        for (action, arguments) in [
            ("soft_off", "/s /t 0"),
            ("off", "/s /f /t 0"),
            ("reset", "/r /f /t 0"),
        ] {
            let (machine, ran) = machine(Does::Exits(0));
            let after = act(&machine, action).unwrap();
            assert_eq!((after.state.as_str(), after.done), ("on", false));
            assert_eq!(
                ran.lock().unwrap().concat().join(" "),
                format!("shutdown.exe {arguments}")
            );
        }
    }

    #[test]
    fn what_windows_has_not_is_unsupported_and_runs_nothing() {
        let (machine, ran) = machine(Does::Exits(0));
        for action in ["on", "cycle", "nmi"] {
            let error = act(&machine, action).unwrap_err();
            assert_eq!(error.status, Status::GUATIAO_ERR_UNSUPPORTED, "{action}");
        }
        let error = act(&machine, "explode").unwrap_err();
        assert_eq!(error.status, Status::GUATIAO_ERR_BAD_VALUE);
        assert_eq!(act(&machine, "status").unwrap().state, "on");
        assert!(ran.lock().unwrap().is_empty());
    }

    #[test]
    fn a_refusal_a_lost_connection_and_an_absent_machine_are_told() {
        let (refusing, _) = machine(Does::Exits(5));
        let error = act(&refusing, "off").unwrap_err();
        assert_eq!(error.status, Status::GUATIAO_ERR_REFUSED);
        assert!(error.message().contains("Access is denied"), "{error:?}");
        let (dropping, _) = machine(Does::Drops);
        let after = act(&dropping, "reset").unwrap();
        assert_eq!((after.state.as_str(), after.done), ("unknown", false));
        let (away, _) = machine(Does::Away);
        assert_eq!(state(&away).unwrap_err().status, Status::GUATIAO_ERR_GONE);
    }
}
