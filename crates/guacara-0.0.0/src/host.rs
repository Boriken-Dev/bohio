//! The host a provider is lent by default: it runs programs through `coqui_transport::process`.

use core::time::Duration;

use coqui_transport::process::{Launch, Limit, Process, RunSettings};
use guacara_api::error::internal;
use guacara_api::guatiao::Value;
use guacara_api::guatiao::library::ProviderError;
use guacara_api::{Answer, Host, Ran, Run};

/// Runs a program to its end. Its base environment is the calling process's own, plus `Run.env` minus
/// `Run.remove_env`: right for a person's program, too much for a service, which supplies its own [`Host`] with the
/// minimal environment it wants its providers to start from.
///
/// `Run.timeout_ms` ends the program and every process it started (a job object on Windows, a process group on
/// Unix) and answers a [`Ran`] with no status. Output past `Run.output_limit` is a fault: standard output ends them
/// at once, standard error is told once the program has ended. What a program leaves behind has half a second to
/// finish its output, and is then ended. On Windows the program gets no console window.
///
/// What it does not do: end a process that left the group on its own (a daemon that starts its own session) once the
/// program is gone, find programs anywhere but the person's `PATH`, or limit what the program may touch.
#[derive(Debug, Clone, Copy, Default)]
pub struct ProcessHost;

/// Whether two names are one variable: Windows tells them apart by no letter's case.
fn same_variable(one: &str, other: &str) -> bool {
    if cfg!(windows) {
        one.eq_ignore_ascii_case(other)
    } else {
        one == other
    }
}

impl Host for ProcessHost {
    fn run(&self, run: Run) -> Result<Value, ProviderError> {
        let mut launch = Launch::new(&run.program).args(&run.args);
        // `Launch` sets what it is given after it removes: a name in both lists is not given.
        let removed = |name: &str| run.remove_env.iter().any(|gone| same_variable(gone, name));
        for var in run.env.iter().filter(|var| !removed(&var.name)) {
            launch = launch.env(&var.name, var.value.expose());
        }
        for name in &run.remove_env {
            launch = launch.remove_env(name);
        }
        let limit = run
            .output_limit
            .map_or(usize::MAX, |n| usize::try_from(n).unwrap_or(usize::MAX));
        let mut settings = RunSettings::new();
        settings.time_limit = run.timeout_ms.map_or(Duration::MAX, Duration::from_millis);
        settings.max_stdout = limit;
        settings.stderr_tail = limit;
        // Handed over whole: it is wiped once the program has it.
        let input = run
            .input
            .as_ref()
            .map(|input| input.expose().clone().into_bytes())
            .unwrap_or_default();
        let done = Process::run(launch, input, settings)
            .map_err(|_| internal("the program could not be started or waited for"))?;
        if done.stopped == Some(Limit::Stdout) || done.stderr_dropped > 0 {
            return Err(internal("the program's output passed the limit"));
        }
        let mut ran = Ran::default();
        ran.status = done.exit.code.filter(|_| done.stopped.is_none());
        ran.output = String::from_utf8_lossy(&done.stdout).into_owned().into();
        ran.error = String::from_utf8_lossy(&done.stderr).into_owned().into();
        ran.to_answer()
    }

    /// With the feature `http`: one exchange through the system's proxy and certificate verifier. Without it, the
    /// kind's default: unsupported.
    #[cfg(feature = "http")]
    fn fetch(&self, fetch: guacara_api::Fetch) -> Result<Value, ProviderError> {
        crate::fetch::fetch(fetch)
    }
}
