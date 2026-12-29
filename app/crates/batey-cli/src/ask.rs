//! Asking a person, at the terminal's own device, so that input and output may be pipes.

use std::io::Write;

use crate::console::{Keyboard, Raw, Screen};
use crate::editor::{Editor, Line};

/// Asks a person.
pub trait Ask {
    /// Shows `words`, which say what is about to be asked.
    fn tell(&mut self, words: &str);

    /// The line the person types after `prompt`, with nothing of it shown when `secret`; `None` when they give up.
    fn line(&mut self, prompt: &str, secret: bool) -> Option<String>;
}

/// The terminal this process runs in.
pub struct Device {
    screen: Screen,
    typed: Vec<u8>,
}

impl Device {
    /// `None` when the process has no terminal.
    #[must_use]
    pub fn open() -> Option<Self> {
        Keyboard::device().ok()?;
        Some(Self {
            screen: Screen::device().ok()?,
            typed: Vec::new(),
        })
    }
}

impl Ask for Device {
    fn tell(&mut self, words: &str) {
        for line in words.lines() {
            // A terminal that takes nothing has nobody at it, and the question then ends unanswered.
            let _ = write!(self.screen, "{line}\r\n");
        }
        let _ = self.screen.flush();
    }

    fn line(&mut self, prompt: &str, secret: bool) -> Option<String> {
        let mut keys = Keyboard::device().ok()?;
        let raw = Raw::keys().ok()?;
        let _ = write!(self.screen, "{prompt}");
        let _ = self.screen.flush();
        let mut editor = Editor::new(secret);
        let line = loop {
            if self.typed.is_empty() {
                match keys.read() {
                    Ok(typed) if !typed.is_empty() => self.typed = typed,
                    _ => break None,
                }
            }
            let (echo, used, line) = editor.feed(&self.typed);
            self.typed.drain(..used);
            let _ = self.screen.write_all(&echo);
            let _ = self.screen.flush();
            match line {
                Some(Line::Typed(text)) => break Some(text),
                Some(Line::GivenUp) => break None,
                None => {}
            }
        };
        let _ = write!(self.screen, "\r\n");
        let _ = self.screen.flush();
        drop(raw);
        line
    }
}
