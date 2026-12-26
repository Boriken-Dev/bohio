//! What a run logs on the thread that runs it.

#![allow(dead_code)]

use std::io::Write;
use std::sync::{Arc, Mutex, Once};

#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl Write for Captured {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("log").extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Has every place that logs stay switched on in this process. Without it, one first reached by a thread that captures
/// nothing is switched off for all of them, and a test beside it captures nothing there. Call it before anything logs.
pub fn keep_on() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        tracing::subscriber::set_global_default(tracing_subscriber::registry())
            .expect("no other default");
    });
}

/// What `run` answers and what it logged.
pub fn logged<T>(run: impl FnOnce() -> T) -> (T, String) {
    keep_on();
    let log = Captured::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer({
            let log = log.clone();
            move || log.clone()
        })
        .with_ansi(false)
        .finish();
    let answer = tracing::subscriber::with_default(subscriber, run);
    let text = String::from_utf8(log.0.lock().expect("log").clone()).expect("text");
    (answer, text)
}
