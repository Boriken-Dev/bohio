//! `[execution] cgroup`: a program that leaves its group and session is ended with the program, because the cgroup it
//! started in holds it; without the setting it runs on (the control).

#![cfg(target_os = "linux")]
#![forbid(unsafe_code)]

mod support;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bohio::config::{ExecutionConfig, NodeConfig};
use bohio::node::{MemoryGrants, MemoryKeys, Node};
use bohio::{Grant, Permission};
use bohio_client::exec::Exec;
use bohio_proto::exec::Request;
use cabuya::auth::{Identity, Method};
use support::{Link, WAIT, alive, gone_within};

/// The directory of this process's own cgroup when a child of it can be made there and holds `cgroup.kill`: where this
/// process may not write, the tests print `SKIPPED` (run them in `systemd-run --scope -p Delegate=yes`, or in a service
/// with `Delegate=yes`).
fn delegated() -> Option<PathBuf> {
    let list = std::fs::read_to_string("/proc/self/cgroup").ok()?;
    let own = list.lines().find_map(|line| line.strip_prefix("0::"))?;
    let dir = Path::new("/sys/fs/cgroup").join(own.trim_start_matches('/'));
    // Each test probes at the same time, so each probe has a name of its own.
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let probe = dir.join(format!(
        "bohio-test-probe-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    std::fs::create_dir(&probe).ok()?;
    let usable = probe.join("cgroup.kill").exists() && probe.join("cgroup.procs").exists();
    std::fs::remove_dir(&probe).ok()?;
    usable.then_some(dir)
}

fn skipped() -> Option<PathBuf> {
    let dir = delegated();
    if dir.is_none() {
        eprintln!(
            "SKIPPED: no cgroup v2 subtree this process may write and kill (needs Delegate=yes and Linux 5.14)"
        );
    }
    dir
}

/// The cgroups this node's programs leave in `dir`.
fn program_cgroups(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("bohio-exec-"))
        .collect()
}

/// Runs a program that starts `setsid sleep` and exits, and returns the id of the sleeper once the exec has ended.
fn run_and_leave_a_sleeper(config: ExecutionConfig) -> u32 {
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("pid");
    // The sleeper is in a session of its own, so no group signal reaches it, and the program waits for its id before it
    // exits, so the sleeper's parent is gone when the exec ends.
    let script = r#"setsid sh -c 'echo $$ > "$0.tmp"; mv "$0.tmp" "$0"; exec sleep 600' "$1" </dev/null >/dev/null 2>&1 &
while [ ! -e "$1" ]; do sleep 0.05; done"#;
    let link = Link::new(Grant::allowing([Permission::Exec]), config);
    let request = Request::argv(["sh", "-c", script, "sh", file.to_str().unwrap()]);
    let done = Exec::start(&link, &request)
        .expect("the stream opens")
        .wait(WAIT)
        .expect("the program ends");
    assert_eq!(done.exit.code, Some(0));
    drop(link);
    std::fs::read_to_string(&file)
        .expect("the sleeper wrote its id")
        .trim()
        .parse()
        .expect("an id")
}

fn kill(pid: u32) {
    let _ = std::process::Command::new("kill")
        .args(["-KILL", &pid.to_string()])
        .stderr(std::process::Stdio::null())
        .status();
}

#[test]
fn a_process_that_left_the_programs_group_is_ended_with_the_program() {
    let Some(dir) = skipped() else { return };
    let sleeper = run_and_leave_a_sleeper(ExecutionConfig {
        cgroup: true,
        ..ExecutionConfig::default()
    });
    let ended = gone_within(sleeper, Duration::from_secs(10));
    kill(sleeper);
    assert!(
        ended,
        "the process the program left in a session of its own is still running"
    );
    let until = Instant::now() + Duration::from_secs(10);
    while !program_cgroups(&dir).is_empty() {
        assert!(
            Instant::now() < until,
            "the program's cgroup was not removed: {:?}",
            program_cgroups(&dir)
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn without_the_setting_the_same_process_is_left_running() {
    if skipped().is_none() {
        return;
    }
    let sleeper = run_and_leave_a_sleeper(ExecutionConfig::default());
    // Whatever this run shows, the sleeper is ended here, not left to the host.
    let survived = alive(sleeper);
    kill(sleeper);
    assert!(
        survived,
        "the control: without `cgroup` the process that left the group is expected to run on"
    );
}

#[test]
fn a_node_told_to_use_cgroups_where_none_can_be_written_does_not_start_and_says_why() {
    let config = NodeConfig {
        execution: ExecutionConfig {
            cgroup: true,
            ..ExecutionConfig::default()
        },
        ..NodeConfig::default()
    };
    let built = Node::new(
        config,
        Identity::generate(Method::DEFAULT).expect("an identity"),
        Arc::new(MemoryKeys::new()),
        Arc::new(MemoryGrants::new()),
    );
    if delegated().is_some() {
        assert!(built.is_ok(), "a writable cgroup exists: {:?}", built.err());
    } else {
        let Err(error) = built else {
            panic!("the node started with no cgroup it may write");
        };
        let message = error.to_string();
        assert!(
            message.contains("execution.cgroup") && message.contains("cgroup"),
            "{message}"
        );
    }
}
