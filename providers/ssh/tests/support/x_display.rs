//! The X display of a live test: a server of its own, or the one a person named for it. Never one that is merely there,
//! which may be somebody's screen with their clipboard.

use std::io::{BufRead as _, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

/// How long a server may take to say which display it is.
const START: Duration = Duration::from_secs(20);

pub struct XDisplay {
    /// `:N`.
    pub name: String,
    server: Option<Child>,
}

impl XDisplay {
    /// Starts `Xvfb` when it is on `PATH`, else takes the display `BOHIO_TEST_X11_DISPLAY` names. `None`, after saying why,
    /// when there is neither.
    pub fn of_the_test(test: &str) -> Option<Self> {
        if let Some(own) = Self::start() {
            return Some(own);
        }
        match std::env::var("BOHIO_TEST_X11_DISPLAY") {
            Ok(name) if !name.is_empty() => Some(Self { name, server: None }),
            _ => {
                println!(
                    "SKIPPED: {test}: no Xvfb on PATH and BOHIO_TEST_X11_DISPLAY names no display"
                );
                None
            }
        }
    }

    /// Whether the test started it, and so has the whole screen for itself.
    #[allow(dead_code, reason = "not every test that includes this asks")]
    pub fn is_own(&self) -> bool {
        self.server.is_some()
    }

    fn start() -> Option<Self> {
        let mut server = Command::new("Xvfb")
            .args(["-displayfd", "1", "-screen", "0", "1280x800x24"])
            .args(["-nolisten", "tcp"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let said = server.stdout.take()?;
        let (send, receive) = mpsc::channel();
        std::thread::spawn(move || {
            let mut line = String::new();
            let _ = BufReader::new(said).read_line(&mut line);
            let _ = send.send(line);
        });
        let number = receive.recv_timeout(START).unwrap_or_default();
        let own = Self {
            name: format!(":{}", number.trim()),
            server: Some(server),
        };
        (own.name != ":").then_some(own)
    }
}

impl Drop for XDisplay {
    fn drop(&mut self) {
        if let Some(mut server) = self.server.take() {
            let _ = server.kill();
            let _ = server.wait();
        }
    }
}
