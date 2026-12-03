//! A cgroup of its own for each program (`[execution] cgroup`, Linux, cgroup v2).
//!
//! A program that leaves its process group and session (`setsid`, a double fork) is out of the reach
//! of a group signal, and once its parent has gone the walk of `/proc` by parent no longer finds it.
//! A cgroup holds every descendant whatever it does, and writing `1` to its `cgroup.kill` (Linux 5.14)
//! ends them all. The cgroup is a child of the node's own, which the node may write only where its
//! service manager delegated the subtree (systemd: `Delegate=yes`).
//!
//! The child joins its cgroup between the fork and the exec (`guard::join_cgroup` writes `0` to an
//! already-open `cgroup.procs`), so nothing it starts is ever outside.

#![forbid(unsafe_code)]

use std::fs;
use std::io;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// Where the unified hierarchy is mounted.
const MOUNT: &str = "/sys/fs/cgroup";

/// How often a cgroup that still holds a process just killed is tried again for removal: the kernel
/// ends a killed process in milliseconds, and the process then waits for its parent to collect it.
const REMOVE_RETRY: Duration = Duration::from_millis(10);

/// The directory of this process's own cgroup.
fn own_dir() -> Result<PathBuf, String> {
    if !Path::new(MOUNT).join("cgroup.controllers").is_file() {
        return Err(format!(
            "{MOUNT} is not a cgroup v2 (unified hierarchy) mount: no cgroup.controllers there"
        ));
    }
    let list = fs::read_to_string("/proc/self/cgroup")
        .map_err(|error| format!("/proc/self/cgroup cannot be read: {error}"))?;
    let path = list
        .lines()
        .find_map(|line| line.strip_prefix("0::"))
        .ok_or_else(|| {
            "this process is in no cgroup v2 hierarchy (/proc/self/cgroup has no `0::` line)"
                .to_owned()
        })?;
    // A cgroup that was removed under a process is shown with a suffix.
    let path = path.strip_suffix(" (deleted)").unwrap_or(path);
    Ok(Path::new(MOUNT).join(path.trim_start_matches('/')))
}

/// Whether a program can be given a cgroup here, as the reason when it cannot: makes a child of the
/// node's own cgroup, checks it has the files containment uses, and removes it.
///
/// # Errors
///
/// What is missing, in words for the operator who set `[execution] cgroup`.
pub(crate) fn probe() -> Result<(), String> {
    let group = create().map_err(|error| {
        let own = own_dir().map_or_else(|why| why, |dir| dir.display().to_string());
        format!(
            "cannot make a child of this node's cgroup ({own}): {error}; run the node in a cgroup v2 subtree it may write (systemd: Delegate=yes in the service)"
        )
    })?;
    let missing = ["cgroup.procs", "cgroup.kill"]
        .into_iter()
        .find(|name| !group.dir.join(name).exists());
    match missing {
        // Dropping the probe removes it.
        None => Ok(()),
        Some(name) => Err(format!(
            "the kernel's cgroups have no {name} (cgroup.kill needs Linux 5.14)"
        )),
    }
}

/// A cgroup made for one program.
#[derive(Debug)]
pub(super) struct Cgroup {
    dir: PathBuf,
}

/// Makes a cgroup for a program, a child of this node's own.
pub(super) fn create() -> io::Result<Cgroup> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    create_in(&own_dir().map_err(io::Error::other)?, &NEXT)
}

/// Makes the cgroup under `base`, named from this process's id and the next of `next`. A name that exists (an empty
/// cgroup an earlier node with the same id left, as a node that is process 1 in a restarted container has) is
/// skipped, never reused: this process only ever ends a cgroup it made.
fn create_in(base: &Path, next: &AtomicU64) -> io::Result<Cgroup> {
    loop {
        let dir = base.join(format!(
            "bohio-exec-{}-{}",
            std::process::id(),
            next.fetch_add(1, Ordering::Relaxed)
        ));
        match fs::create_dir(&dir) {
            Ok(()) => return Ok(Cgroup { dir }),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
}

impl Cgroup {
    /// `cgroup.procs`, open for writing, for the child to write `0` to between fork and exec.
    pub(super) fn procs(&self) -> io::Result<OwnedFd> {
        Ok(fs::OpenOptions::new()
            .write(true)
            .open(self.dir.join("cgroup.procs"))?
            .into())
    }

    /// Ends every process in the cgroup and removes it once it is empty. Repeatable.
    pub(super) fn end(&self) {
        let _ = fs::write(self.dir.join("cgroup.kill"), "1");
        match fs::remove_dir(&self.dir) {
            Ok(()) => return,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return,
            Err(_) => {}
        }
        // The killed processes are still leaving: finish the removal without holding the caller.
        let dir = self.dir.clone();
        let _ = std::thread::Builder::new()
            .name("bohio-cgroup-remove".to_owned())
            .spawn(move || {
                loop {
                    std::thread::sleep(REMOVE_RETRY);
                    match fs::remove_dir(&dir) {
                        Err(error) if error.raw_os_error() == Some(libc::EBUSY) => {}
                        _ => return,
                    }
                }
            });
    }
}

impl Drop for Cgroup {
    fn drop(&mut self) {
        self.end();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_an_earlier_node_left_is_skipped_not_reused() {
        let base = tempfile::tempdir().unwrap();
        let next = AtomicU64::new(0);
        let id = std::process::id();
        for n in 0..2 {
            fs::create_dir(base.path().join(format!("bohio-exec-{id}-{n}"))).unwrap();
        }
        let made = create_in(base.path(), &next).expect("a free name is found");
        assert_eq!(
            made.dir.file_name().unwrap().to_string_lossy(),
            format!("bohio-exec-{id}-2")
        );
        // A plain directory has no cgroup.kill, which `end` would create there: only the name is under test.
        std::mem::forget(made);
    }
}
