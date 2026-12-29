use std::time::Duration;

/// Waits for `handle` to finish, up to `timeout`, without blocking forever
/// if it does not.
///
/// `JoinHandle` has no timed join, so this polls `is_finished()`. Coarse
/// on purpose: this is a promptness measure on a cleanup path, never a
/// correctness one — see the note on liveness in the crate documentation
/// for what actually makes it safe to tear down a sink.
///
/// Public, and unconditional, because every session that owns a reader
/// thread needs exactly this, and **this is the one copy for this crate
/// and its dependents** — an RFC 2217 client built on this crate's
/// vocabulary closes the same way, and a second copy over there would be
/// the duplication this function was consolidated to end.
///
/// That scope is deliberate and is narrower than it may look. Several
/// other backends in the same tree — the shell, Telnet, PuTTY, OpenSSH
/// and serial-over-WebSocket sessions — carry their own byte-identical
/// copy of this function, and **that is not a defect to be fixed by
/// making them depend on this crate.** They have no other reason to link
/// a serial-port vocabulary, and adding one to share nine lines would
/// buy a dependency edge with a much larger surface than the duplication
/// it removes. The invariant is "one copy among this crate's dependents",
/// not "one copy in the workspace"; stating the broader claim made this
/// doc simply false, since six copies exist.
pub fn join_with_timeout(handle: std::thread::JoinHandle<()>, timeout: Duration) {
    let start = std::time::Instant::now();
    let mut handle = Some(handle);
    while let Some(h) = &handle {
        if h.is_finished() {
            let _ = handle.take().unwrap().join();
            return;
        }
        if start.elapsed() >= timeout {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
