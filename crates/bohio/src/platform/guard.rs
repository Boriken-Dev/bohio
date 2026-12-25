//! Ending a started program's tree when this process dies without ending it (Unix).
//!
//! A host that is killed cannot run any cleanup, and the kernel ends only what it is told to: a
//! parent-death signal (`PR_SET_PDEATHSIG`, `PROC_PDEATHSIG_CTL`) reaches the one child it was set
//! on, never that child's descendants, and macOS has none; a terminal's hangup reaches only the
//! foreground group of a shell, and a shell that gives each background job a group of its own
//! (`dash`, `bash` with job control) keeps them out of it. So every program has a guardian: a
//! process that blocks reading a pipe only this process holds the write end of. When this process
//! ends, the kernel closes the write end, the guardian reads end-of-file and signals the tree.
//! The mechanism is the same on Linux, FreeBSD and macOS.
//!
//! * A program of `exec` leads a process group of its own, and its guardian is made between the
//!   fork and the exec of the child, so there is no moment in which the program runs without one;
//!   it signals the group.
//! * A shell on a terminal leads a session of its own (`own_terminal`), and its guardian is made right
//!   after the start, from this process; it signals the shell's group
//!   and, on Linux, every process of the shell's session, which is where a job in a group of its own
//!   stays.
//!
//! A guardian is a process forked from a process that has other threads, so it calls only system
//! calls and never allocates. It is made as a grandchild, so a program that waits for all its
//! children never waits for it, and it closes every descriptor but its pipe, so it holds no socket
//! or pipe of the host. A process that left the group (and the session) is out of reach: it is
//! ended only when the host ends the tree itself. This module is one of the files that hold `unsafe`.
//!
//! A guardian blocks every signal, so one sent to the program's group, or to the host's from its
//! terminal, that the program or the host outlives does not end it.
//!
//! A program's guardian is a member of the group, so the group's id is given to nobody while it is
//! there. It ends when nothing is left to guard, which is not when the program ends: what the program
//! started may go on in the group. It sleeps until the program has ended (a pidfd on Linux,
//! `EVFILT_PROC` on FreeBSD and macOS), then looks at the group, at growing intervals while something is
//! left: see [`nothing_left`]. A start that fails after the fork leaves such a group, with no program in
//! it. A shell's guardian is told by the host when the shell is gone ([`Watch::retire`]).

#![allow(unsafe_code)]

use std::ffi::c_void;
use std::io;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::process::Command;
use std::sync::OnceLock;

use libc::c_int;

use crate::knobs::HostDeath;

/// The name a guardian gives itself (`PR_SET_NAME`), by which a host that adopts it as process 1 recognises it when it
/// ends: nothing else is collected there.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub(super) const NAME: &str = "bohio-guard";
#[cfg(any(target_os = "linux", target_os = "android"))]
const NAME_C: &std::ffi::CStr = c"bohio-guard";

/// The pipe whose write end this process alone holds, and the read end each program's guardian
/// waits on. Both ends close on `exec`, so no program holds either.
struct Lifeline {
    read: OwnedFd,
    /// Held for the life of the process, so the kernel closes it when the process ends.
    _write: OwnedFd,
}

fn lifeline() -> io::Result<&'static Lifeline> {
    static LIFELINE: OnceLock<Lifeline> = OnceLock::new();
    if let Some(lifeline) = LIFELINE.get() {
        return Ok(lifeline);
    }
    let (read, write) = close_on_exec_pipe()?;
    Ok(LIFELINE.get_or_init(|| Lifeline {
        read,
        _write: write,
    }))
}

/// A pipe whose ends close on `exec`. Apple's systems have no atomic way to ask for that, so a
/// program started by another thread between the two calls could keep an end open.
pub(crate) fn close_on_exec_pipe() -> io::Result<(OwnedFd, OwnedFd)> {
    #[cfg(not(target_vendor = "apple"))]
    {
        Ok(rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC)?)
    }
    #[cfg(target_vendor = "apple")]
    {
        let (read, write) = rustix::pipe::pipe()?;
        for end in [&read, &write] {
            rustix::io::fcntl_setfd(end, rustix::io::FdFlags::CLOEXEC)?;
        }
        Ok((read, write))
    }
}

/// A function that makes a process as `fork` does.
///
/// # Safety
///
/// A caller is in a process that may fork: see `fork_guardian`.
type ForkFn = unsafe extern "C" fn() -> c_int;

/// `_Fork` where the C library has it (glibc 2.34, a dynamically linked musl 1.2.5, FreeBSD 13.1), else `fork`.
///
/// `_Fork` makes the process without running the `pthread_atfork` handlers, which POSIX does not allow
/// in a process forked from a multithreaded one to rely on: a handler of any linked library may wait on a
/// lock that another thread held at the fork. It is looked up here, before any fork, because a guardian's
/// first fork happens where nothing may be looked up.
fn fork_function() -> ForkFn {
    static FORK: OnceLock<ForkFn> = OnceLock::new();
    *FORK.get_or_init(|| {
        // SAFETY: a NUL-terminated name looked up in the running program and what it loaded.
        let found = unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"_Fork".as_ptr()) };
        if found.is_null() {
            return libc::fork;
        }
        // SAFETY: a symbol named `_Fork` is `pid_t _Fork(void)`.
        unsafe { std::mem::transmute::<*mut c_void, ForkFn>(found) }
    })
}

/// How long a guardian waits, in milliseconds, between its first two looks at a group whose program
/// has ended; each wait after that is twice as long, up to [`LONGEST_PAUSE`].
const FIRST_PAUSE: c_int = 1;
/// The longest wait between two looks: how long a guardian may outlive the last process of its group.
const LONGEST_PAUSE: c_int = 1000;

/// What a guardian needs that is looked up before any fork.
#[derive(Clone, Copy)]
struct Calls {
    fork: ForkFn,
    #[cfg(target_os = "android")]
    pidfd_open: Option<PidfdOpenFn>,
}

impl Calls {
    fn look_up() -> Self {
        Self {
            fork: fork_function(),
            #[cfg(target_os = "android")]
            pidfd_open: pidfd_open_function(),
        }
    }
}

/// `pidfd_open` as Android's C library declares it.
///
/// # Safety
///
/// It takes a process id and a flag word, and no memory of the caller's.
#[cfg(target_os = "android")]
type PidfdOpenFn = unsafe extern "C" fn(libc::pid_t, libc::c_uint) -> c_int;

/// `pidfd_open` where Android's C library has it. The filter an app runs under kills a process that
/// makes a system call unknown to that C library, so the bare call cannot be tried.
#[cfg(target_os = "android")]
fn pidfd_open_function() -> Option<PidfdOpenFn> {
    static OPEN: OnceLock<Option<PidfdOpenFn>> = OnceLock::new();
    *OPEN.get_or_init(|| {
        // SAFETY: a NUL-terminated name looked up in the running program and what it loaded.
        let found = unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"pidfd_open".as_ptr()) };
        if found.is_null() {
            return None;
        }
        // SAFETY: a symbol named `pidfd_open` is `int pidfd_open(pid_t, unsigned int)`.
        Some(unsafe { std::mem::transmute::<*mut c_void, PidfdOpenFn>(found) })
    })
}

/// The signal a guardian sends, or `None` for a host that leaves its programs running.
fn signal(on_death: HostDeath) -> Option<c_int> {
    match on_death {
        HostDeath::Kill => Some(libc::SIGKILL),
        HostDeath::Term => Some(libc::SIGTERM),
        HostDeath::Leave => None,
    }
}

/// What a guardian signals.
#[derive(Clone, Copy)]
enum Target {
    /// The process group the guardian was forked into.
    Group,
    /// The process group, and the processes of the session, named by this id.
    Session(c_int),
}

/// Arranges for `command`'s child to be given a guardian that signals the child's process group
/// when this process dies, and that ends once no process of the group is left. The child must lead a group of its own (`process_group(0)` before this
/// call): the guardian refuses to start otherwise, since it would signal the host's group.
pub(super) fn attach(command: &mut Command, on_death: HostDeath) -> io::Result<()> {
    let Some(signal) = signal(on_death) else {
        return Ok(());
    };
    let read = lifeline()?.read.as_raw_fd();
    let calls = Calls::look_up();
    // SAFETY: the closure runs in the forked child before `exec` and calls only functions that are
    // safe there: system calls, and no allocation or lock (see `fork_guardian`).
    unsafe {
        command.pre_exec(move || {
            lead_own_group()?;
            fork_guardian(calls, read, signal, Target::Group)
        });
    }
    Ok(())
}

/// Makes `command`'s child start with SIGINT, SIGQUIT and SIGHUP at their default action: a host started with `&`
/// or `nohup` has them ignored, and an ignored signal stays ignored across `exec`, so a program would never see an
/// `interrupt` or a `quit`. Runs between the fork and the exec, so it calls only `signal`.
pub(super) fn reset_signals(command: &mut Command) {
    // SAFETY: the closure runs in the forked child before `exec` and calls only `signal`, which is safe there.
    unsafe {
        command.pre_exec(|| {
            for number in [libc::SIGINT, libc::SIGQUIT, libc::SIGHUP] {
                if libc::signal(number, libc::SIG_DFL) == libc::SIG_ERR {
                    return Err(io::Error::from_raw_os_error(libc::EINVAL));
                }
            }
            Ok(())
        });
    }
}

/// Makes `command`'s child lead a session of its own with its standard input, which the caller made the slave of
/// a pty, as its controlling terminal. Runs between the fork and the exec, so it calls only `setsid` and `ioctl`.
pub(super) fn own_terminal(command: &mut Command) {
    // SAFETY: the closure runs in the forked child before `exec`, after std made the slave its standard streams,
    // and makes only system calls, which are safe there.
    unsafe {
        command.pre_exec(|| {
            rustix::process::setsid()?;
            rustix::process::ioctl_tiocsctty(rustix::stdio::stdin())?;
            Ok(())
        });
    }
}

/// Makes `command`'s child join the cgroup whose open `cgroup.procs` is `procs` before it runs the program, so
/// nothing it starts is outside the cgroup. Runs between the fork and the exec, so it calls only `write`.
pub(super) fn join_cgroup(command: &mut Command, procs: OwnedFd) {
    // SAFETY: the closure runs in the forked child before `exec` and calls only `write` on a descriptor it owns,
    // which is safe there; the descriptor is close-on-exec.
    unsafe {
        command.pre_exec(move || {
            // `0` names the writing process itself.
            let written = libc::write(procs.as_raw_fd(), b"0".as_ptr().cast(), 1);
            if written == 1 {
                Ok(())
            } else {
                Err(io::Error::last_os_error())
            }
        });
    }
}

/// An error unless this process leads a process group of its own.
fn lead_own_group() -> io::Result<()> {
    // SAFETY: both calls take no arguments and cannot fail.
    if unsafe { libc::getpgrp() != libc::getpid() } {
        return Err(io::Error::from_raw_os_error(libc::EINVAL));
    }
    Ok(())
}

/// A shell's guardian, kept for as long as the shell is the host's to end.
pub(super) struct Watch {
    /// The write end of the guardian's pipe: closing it without a byte says the host died.
    done: OwnedFd,
}

/// Makes a guardian for the session `session`, which the shell leads: `None` when
/// `on_death` leaves the programs running. The guardian exists a moment after the shell does.
pub(super) fn watch_session(session: u32, on_death: HostDeath) -> io::Result<Option<Watch>> {
    let Some(signal) = signal(on_death) else {
        return Ok(None);
    };
    let session = c_int::try_from(session).map_err(|_| io::Error::other("not a process id"))?;
    let (read, done) = close_on_exec_pipe()?;
    fork_guardian(
        Calls::look_up(),
        read.as_raw_fd(),
        signal,
        Target::Session(session),
    )?;
    Ok(Some(Watch { done }))
}

impl Watch {
    /// The shell has been ended and collected: its guardian leaves without signalling, since the
    /// session id may belong to another process from now on.
    pub(super) fn retire(self) {
        let _ = rustix::io::write(&self.done, &[1]);
    }
}

/// Starts a guardian with every signal blocked, and leaves the calling thread's own signal mask as it was.
///
/// Runs in the child between `fork` and `exec` for a program, and in the host for a shell. The mask is
/// set before the forks: a signal to the group could end a guardian that had yet to set its own.
fn fork_guardian(calls: Calls, read: c_int, signal: c_int, target: Target) -> io::Result<()> {
    // SAFETY: a signal set is plain data, which `sigfillset` and `pthread_sigmask` fill; both may be
    // called between `fork` and `exec`, and the mask is this thread's alone.
    let before = unsafe {
        let mut every: libc::sigset_t = std::mem::zeroed();
        let mut before: libc::sigset_t = std::mem::zeroed();
        libc::sigfillset(&raw mut every);
        match libc::pthread_sigmask(libc::SIG_SETMASK, &raw const every, &raw mut before) {
            0 => before,
            error => return Err(io::Error::from_raw_os_error(error)),
        }
    };
    let made = fork_twice(calls, read, signal, target);
    // SAFETY: `before` is the mask the call above filled in.
    match unsafe {
        libc::pthread_sigmask(libc::SIG_SETMASK, &raw const before, std::ptr::null_mut())
    } {
        0 => made,
        error => Err(io::Error::from_raw_os_error(error)),
    }
}

/// Starts a guardian as a grandchild of this process and waits for the process in between.
fn fork_twice(calls: Calls, read: c_int, signal: c_int, target: Target) -> io::Result<()> {
    // SAFETY: a fork in a process that may have other threads: the new process calls only system
    // calls (`guardian`), never the allocator or a lock another thread may have held.
    let first = unsafe { (calls.fork)() };
    if first < 0 {
        return Err(io::Error::last_os_error());
    }
    if first == 0 {
        // SAFETY: as above; the intermediate process only forks and exits.
        let second = unsafe { (calls.fork)() };
        if second == 0 {
            // SAFETY: `read` is a pipe read end open in this process, which was forked from the
            // process whose group or session the target names.
            unsafe { guardian(calls, read, signal, target) }
        }
        // SAFETY: `_exit` ends the intermediate process without running the parent's exit code.
        unsafe { libc::_exit(i32::from(second < 0)) }
    }
    let mut status: c_int = 0;
    loop {
        // SAFETY: `first` is this process's child and `status` is a valid place for the result.
        let waited = unsafe { libc::waitpid(first, &raw mut status, 0) };
        if waited == first {
            break;
        }
        match io::Error::last_os_error().raw_os_error() {
            Some(libc::EINTR) => {}
            // `SIGCHLD` is ignored in this process: the child is gone and its status with it.
            Some(libc::ECHILD) => return Ok(()),
            error => return Err(io::Error::from_raw_os_error(error.unwrap_or(libc::EIO))),
        }
    }
    if libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(libc::EAGAIN))
    }
}

/// What a wait of a program's guardian ended with.
enum Woke {
    /// The pipe's write end closed: the host ended.
    HostEnded,
    /// The program, the group's leader, ended.
    LeaderEnded,
    /// The time is up, or the wait was interrupted.
    Look,
}

/// The guardian: closes everything but `read` and guards `target` until there is nothing left to guard.
///
/// # Safety
///
/// Called only in a process forked from the one whose group or session `target` names, with `read`
/// open, and never returns. It makes only system calls.
unsafe fn guardian(calls: Calls, read: c_int, signal: c_int, target: Target) -> ! {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    // SAFETY: `NAME_C` is a NUL-terminated string that outlives the call; the remaining arguments are unused.
    unsafe {
        libc::prctl(libc::PR_SET_NAME, NAME_C.as_ptr(), 0, 0, 0);
    }
    // SAFETY: this process ends with `_exit` below and uses no descriptor opened before but `read` until then.
    unsafe { close_all_but(read) };
    match target {
        Target::Group => guard_group(calls, read, signal),
        Target::Session(session) => {
            if host_ended(read) {
                // SAFETY: a negative id names a process group; `session` is a process id.
                unsafe { libc::kill(-session, signal) };
                signal_session(session, signal);
            }
        }
    }
    // SAFETY: `_exit` takes a status and never returns.
    unsafe { libc::_exit(0) }
}

/// Waits for the end of `read`, which says the host ended; `false` when a byte arrived first, which says
/// the tree was ended by its owner.
fn host_ended(read: c_int) -> bool {
    let mut byte = 0_u8;
    loop {
        // SAFETY: `byte` is one valid byte and `read` is open.
        let count = unsafe { libc::read(read, (&raw mut byte).cast(), 1) };
        if count < 0 && io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
            continue;
        }
        return count <= 0;
    }
}

/// Signals this process's group when the host ends, or returns once this process is alone in it.
fn guard_group(calls: Calls, read: c_int, signal: c_int) {
    // SAFETY: `getpgrp` takes no arguments and cannot fail.
    let group = unsafe { libc::getpgrp() };
    // `None` also when the program has already ended and been collected.
    let mut leader = watch_exit(calls, group);
    let mut pause = FIRST_PAUSE;
    loop {
        if leader.is_none() && nothing_left(group) {
            return;
        }
        match wait(read, leader, if leader.is_some() { -1 } else { pause }) {
            Woke::HostEnded => {
                // SAFETY: `kill` takes two integers; a negative id names a process group, whose id is
                // still this one's: this process is in it.
                unsafe { libc::kill(-group, signal) };
                return;
            }
            Woke::LeaderEnded => {
                if let Some(watch) = leader.take() {
                    // SAFETY: `watch` is a descriptor this process opened and no longer uses.
                    unsafe { libc::close(watch) };
                }
            }
            Woke::Look if leader.is_none() => pause = (pause * 2).min(LONGEST_PAUSE),
            Woke::Look => {}
        }
    }
}

/// Waits up to `timeout` milliseconds (-1: for as long as it takes) for the end of `read` or for
/// `leader`, a descriptor of [`watch_exit`], to say that its process ended.
fn wait(read: c_int, leader: Option<c_int>, timeout: c_int) -> Woke {
    let entry = |fd| libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    let mut waits = [entry(read), entry(leader.unwrap_or(-1))];
    // SAFETY: `waits` holds the two entries it is said to hold.
    let ready = unsafe { libc::poll(waits.as_mut_ptr(), 2, timeout) };
    if ready < 0 && io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
        return Woke::Look;
    }
    // Where `poll` itself fails, the pipe alone is waited for. Nothing is written to a program's pipe:
    // it ends with the host.
    if ready < 0 || waits[0].revents != 0 {
        host_ended(read);
        return Woke::HostEnded;
    }
    if waits[1].revents != 0 {
        return Woke::LeaderEnded;
    }
    Woke::Look
}

/// A descriptor that `poll` finds readable once the process `pid` has ended, or `None` when it is gone
/// or the system has no such descriptor.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn watch_exit(calls: Calls, pid: libc::pid_t) -> Option<c_int> {
    #[cfg(target_os = "android")]
    // SAFETY: `pidfd_open` takes a process id and a flag word.
    let watch = unsafe { calls.pidfd_open?(pid, 0) };
    #[cfg(not(target_os = "android"))]
    let watch = {
        let _ = calls;
        // SAFETY: as above.
        c_int::try_from(unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) }).unwrap_or(-1)
    };
    (watch >= 0).then_some(watch)
}

/// As on Linux, but a kernel queue with one event: the end of `pid`.
#[cfg(any(target_os = "freebsd", target_vendor = "apple"))]
fn watch_exit(_: Calls, pid: libc::pid_t) -> Option<c_int> {
    // SAFETY: `kqueue` takes no arguments.
    let queue = unsafe { libc::kqueue() };
    if queue < 0 {
        return None;
    }
    // SAFETY: a `kevent` is plain data.
    let mut event: libc::kevent = unsafe { std::mem::zeroed() };
    event.ident = libc::uintptr_t::try_from(pid).unwrap_or(0);
    event.filter = libc::EVFILT_PROC;
    event.flags = libc::EV_ADD;
    event.fflags = libc::NOTE_EXIT;
    // SAFETY: one event is read from `event`, none is written, and there is no time limit to read.
    let added = unsafe {
        libc::kevent(
            queue,
            &raw const event,
            1,
            std::ptr::null_mut(),
            0,
            std::ptr::null(),
        )
    };
    if added == 0 {
        return Some(queue);
    }
    // SAFETY: `queue` was opened above.
    unsafe { libc::close(queue) };
    None
}

/// A system with neither: the guardian looks at the group from the start.
#[cfg(not(any(
    target_os = "linux",
    target_os = "android",
    target_os = "freebsd",
    target_vendor = "apple"
)))]
fn watch_exit(_: Calls, _: libc::pid_t) -> Option<c_int> {
    None
}

/// Whether a process, or for a negative `id` a process group, exists; one this process may not signal does.
fn exists(id: libc::pid_t) -> bool {
    // SAFETY: `kill` takes two integers; signal 0 is sent to nobody.
    let sent = unsafe { libc::kill(id, 0) };
    sent == 0 || io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

/// Whether this process is alone in `group`, whose id is that of the program that led it. Once it is,
/// nothing can join the group, and this process has left it.
///
/// The program counts until its parent has collected it, and any other process of the group until its own
/// has. The system answers for the whole group at once, so a process that is starting another cannot hide
/// it. A signal to a group counts the sender, so for one look this process steps into a group of its own.
///
/// For the time of two system calls nothing but the processes that are left keeps the group's id from
/// being given to another process. If the last of them ends just then and a new process gets the id and
/// leads a group, that process exists while the program does not: the group is not the program's, and
/// there is nothing left to guard.
fn nothing_left(group: libc::pid_t) -> bool {
    if exists(group) {
        return false;
    }
    // SAFETY: `setpgid` takes two integers; 0 is this process and its own id.
    if unsafe { libc::setpgid(0, 0) } != 0 {
        return false;
    }
    if !exists(-group) {
        return true;
    }
    // This fails only when the group has just ended, which the next look finds, or is in another session,
    // which the program's group is not. Until then the group is signalled by its id as before.
    // SAFETY: as above.
    unsafe { libc::setpgid(0, group) };
    exists(group)
}

/// Signals every process whose session is `session`, found through `/proc`; with SIGKILL it looks
/// again until a pass finds none, since a process may start another while it is ended. Called in a guardian,
/// so it makes only system calls and allocates nothing.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn signal_session(session: c_int, signal: c_int) {
    loop {
        let mut found = false;
        // SAFETY: a NUL-terminated path.
        let dir = unsafe {
            libc::open(
                c"/proc".as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
            )
        };
        if dir < 0 {
            return;
        }
        let mut buffer = [0_u8; 4096];
        loop {
            // SAFETY: `buffer` is valid for its length; the call fills it with directory records.
            let count = unsafe {
                libc::syscall(libc::SYS_getdents64, dir, buffer.as_mut_ptr(), buffer.len())
            };
            let Ok(count) = usize::try_from(count) else {
                break;
            };
            if count == 0 {
                break;
            }
            let mut at = 0_usize;
            while at < count {
                // A `linux_dirent64`: inode (8 bytes), offset (8), record length (2), type (1), name.
                let Some(record) = buffer.get(at..count) else {
                    break;
                };
                let Some(length) = record
                    .get(16..18)
                    .map(|bytes| usize::from(u16::from_ne_bytes([bytes[0], bytes[1]])))
                    .filter(|length| *length > 19)
                else {
                    break;
                };
                let name = record.get(19..length).unwrap_or(&[]);
                if let Some(pid) = process_number(name)
                    && in_session(pid, session)
                    // SAFETY: `kill` takes a process id and a signal.
                    && unsafe { libc::kill(pid, signal) } == 0
                {
                    found = true;
                }
                at += length;
            }
        }
        // SAFETY: `dir` was opened above and is closed once.
        unsafe { libc::close(dir) };
        if !found || signal != libc::SIGKILL {
            return;
        }
    }
}

/// Without `/proc` there is no session to walk: the group alone is signalled.
#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn signal_session(_session: c_int, _signal: c_int) {}

/// The process number a `/proc` entry names, when it is one.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn process_number(name: &[u8]) -> Option<c_int> {
    let mut number: c_int = 0;
    let mut digits = 0;
    for byte in name {
        match byte {
            b'0'..=b'9' => {
                number = number
                    .checked_mul(10)?
                    .checked_add(c_int::from(byte - b'0'))?;
                digits += 1;
            }
            0 => break,
            _ => return None,
        }
    }
    (digits > 0).then_some(number)
}

/// Whether `pid` is in `session` and is not a zombie: read from `/proc/<pid>/stat`, whose fields
/// after the command name (which may hold spaces and parentheses) are the state, parent, group and
/// session. Called in a guardian, so it makes only system calls and allocates nothing.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn in_session(pid: c_int, session: c_int) -> bool {
    let mut path = [0_u8; 32];
    let mut at = 0;
    for byte in b"/proc/" {
        path[at] = *byte;
        at += 1;
    }
    let mut digits = [0_u8; 12];
    let mut count = 0;
    let mut rest = pid;
    while rest > 0 && count < digits.len() {
        digits[count] = b'0' + u8::try_from(rest % 10).unwrap_or(0);
        rest /= 10;
        count += 1;
    }
    while count > 0 && at < path.len() - 6 {
        count -= 1;
        path[at] = digits[count];
        at += 1;
    }
    for byte in b"/stat\0" {
        path[at] = *byte;
        at += 1;
    }
    // SAFETY: `path` is NUL-terminated.
    let file = unsafe { libc::open(path.as_ptr().cast(), libc::O_RDONLY | libc::O_CLOEXEC) };
    if file < 0 {
        return false;
    }
    let mut stat = [0_u8; 512];
    // SAFETY: `stat` is valid for its length.
    let read = unsafe { libc::read(file, stat.as_mut_ptr().cast(), stat.len()) };
    // SAFETY: `file` was opened above and is closed once.
    unsafe { libc::close(file) };
    let Some(stat) = usize::try_from(read).ok().and_then(|len| stat.get(..len)) else {
        return false;
    };
    let Some(after) = stat.iter().rposition(|byte| *byte == b')') else {
        return false;
    };
    let mut fields = stat
        .get(after + 1..)
        .unwrap_or(&[])
        .split(|byte| *byte == b' ')
        .filter(|field| !field.is_empty());
    let state = fields.next().and_then(|field| field.first().copied());
    // The state, then the parent and the group; the session is the fourth field.
    let found = fields.nth(2).and_then(process_number);
    found == Some(session) && !matches!(state, Some(b'Z' | b'X'))
}

/// Closes every descriptor but `keep`, so the guardian holds no pipe, socket or file of the host:
/// a connection the guardian held would not close when the host closed it.
///
/// # Safety
///
/// Only in a process that ends with `_exit` and uses no descriptor but `keep` afterwards: every descriptor of
/// the process is closed, including those an `OwnedFd` elsewhere owns.
unsafe fn close_all_but(keep: c_int) {
    let below = u32::try_from(keep).unwrap_or(0);
    let mut closed = true;
    if below > 0 {
        // SAFETY: the caller's contract.
        closed &= unsafe { close_range(0, below - 1) };
    }
    // SAFETY: the caller's contract.
    closed &= unsafe { close_range(below + 1, u32::MAX) };
    if closed {
        return;
    }
    // The system has no `close_range`: close one by one up to the descriptor limit.
    // SAFETY: `rlimit` is plain data and `getrlimit` fills it.
    let limit = unsafe {
        let mut limit: libc::rlimit = std::mem::zeroed();
        if libc::getrlimit(libc::RLIMIT_NOFILE, &raw mut limit) == 0 {
            limit.rlim_cur
        } else {
            1024
        }
    };
    // An unlimited soft limit is the kernel's own per-process maximum, `nr_open`.
    let top = if limit == libc::RLIM_INFINITY {
        1 << 20
    } else {
        i64::try_from(limit).unwrap_or(1 << 20)
    };
    for fd in 0..top {
        if fd != i64::from(keep) {
            // SAFETY: closing a descriptor that may not be open is harmless here: nothing else in
            // this process uses one.
            unsafe { libc::close(c_int::try_from(fd).unwrap_or(c_int::MAX)) };
        }
    }
}

/// Closes the descriptors `first` to `last`; whether the system call exists and worked.
///
/// # Safety
///
/// As [`close_all_but`]: no descriptor in the range is used afterwards.
unsafe fn close_range(first: u32, last: u32) -> bool {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    // SAFETY: `close_range` takes two numbers and a flag word and touches only this process's descriptors.
    let result = unsafe { libc::syscall(libc::SYS_close_range, first, last, 0) };
    #[cfg(target_os = "freebsd")]
    // SAFETY: as above.
    let result = i64::from(unsafe { libc::close_range(first, last, 0) });
    #[cfg(not(any(target_os = "linux", target_os = "android", target_os = "freebsd")))]
    let result = {
        let _ = (first, last);
        -1_i64
    };
    result == 0
}

#[cfg(test)]
mod pipe_tests {
    use super::close_on_exec_pipe;

    #[test]
    fn both_ends_of_the_pipe_are_close_on_exec() {
        let (read, write) = close_on_exec_pipe().expect("a pipe");
        for end in [&read, &write] {
            let flags = rustix::io::fcntl_getfd(end).expect("flags");
            assert!(flags.contains(rustix::io::FdFlags::CLOEXEC));
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod fork_tests {
    use std::cell::Cell;
    use std::os::fd::AsRawFd;
    use std::os::unix::process::CommandExt;
    use std::process::Command;
    use std::sync::Once;
    use std::sync::atomic::{AtomicI32, Ordering};
    use std::time::Duration;

    use super::*;

    thread_local! {
        /// Whether forks made by this thread are counted.
        static COUNTING: Cell<bool> = const { Cell::new(false) };
    }
    static COUNT_FD: AtomicI32 = AtomicI32::new(-1);

    /// Runs in the child of every fork: one byte down the pipe when this thread was counting.
    extern "C" fn in_child() {
        if COUNTING.with(Cell::get) {
            // SAFETY: a write of one byte to an open descriptor, which is allowed in a forked child.
            unsafe { libc::write(COUNT_FD.load(Ordering::Relaxed), b"x".as_ptr().cast(), 1) };
        }
    }

    /// How many times a child handler ran for one start of a program through `pre_exec`, with a
    /// guardian or with a closure that does nothing.
    fn handlers_for(guardian: bool) -> usize {
        let (read, write) = rustix::pipe::pipe_with(
            rustix::pipe::PipeFlags::CLOEXEC | rustix::pipe::PipeFlags::NONBLOCK,
        )
        .expect("a pipe");
        COUNT_FD.store(write.as_raw_fd(), Ordering::Relaxed);
        static REGISTER: Once = Once::new();
        REGISTER.call_once(|| {
            // SAFETY: the handler only writes to a descriptor.
            assert_eq!(
                unsafe { libc::pthread_atfork(None, None, Some(in_child)) },
                0
            );
        });
        let mut command = Command::new("true");
        command.process_group(0);
        if guardian {
            attach(&mut command, HostDeath::Kill).expect("a guardian");
        } else {
            // SAFETY: a closure that makes no call.
            unsafe { command.pre_exec(|| Ok(())) };
        }
        COUNTING.with(|counting| counting.set(true));
        let started = command.spawn();
        COUNTING.with(|counting| counting.set(false));
        started
            .expect("the program starts")
            .wait()
            .expect("it ends");
        // The guardian's own process may still be starting.
        std::thread::sleep(Duration::from_millis(300));
        let mut count = 0;
        let mut byte = [0_u8; 1];
        while rustix::io::read(&read, &mut byte).is_ok_and(|read| read > 0) {
            count += 1;
        }
        COUNT_FD.store(-1, Ordering::Relaxed);
        count
    }

    #[test]
    fn a_guardian_is_made_without_running_the_fork_handlers_again() {
        if fork_function() as usize == libc::fork as ForkFn as usize {
            eprintln!("SKIPPED: this C library has no _Fork");
            return;
        }
        let plain = handlers_for(false);
        assert!(plain > 0, "the handler was not seen on the start itself");
        assert_eq!(
            handlers_for(true),
            plain,
            "the guardian's two forks ran the handlers of the process"
        );
    }
}
