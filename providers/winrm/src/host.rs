// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What the server's host calls do at this side: writing to the terminal, in colour, and asking the person at it.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use psrp_rs::{PsHost, PsValue, PsrpError};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use crate::client::lock;
use crate::editor::{self, Kind, Typed};
use crate::observe::{Colours, Observer};

/// The longest unfinished line of output that is kept, to be drawn again with what is typed after it, in bytes.
const LONGEST_SHOWN: usize = 4096;
/// How many messages are remembered to tell one that arrives twice, as a host call and as a record.
const REMEMBERED: usize = 64;
/// `ConsoleColor` 0 to 15 as the parameter of a foreground colour sequence; a background is ten more.
const SGR: [u8; 16] = [
    30, 34, 32, 36, 31, 35, 33, 37, 90, 94, 92, 96, 91, 95, 93, 97,
];
/// The `ConsoleColor` of text and of the background when nothing is asked for: gray on black.
const PLAIN: Colours = (7, 0);

/// Which of the host's streams a message is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Told {
    Error,
    Warning,
    Verbose,
    Debug,
}

/// The terminal's output.
pub(crate) struct Screen {
    /// `None` once the terminal has ended.
    out: Mutex<Option<mpsc::Sender<Vec<u8>>>>,
    /// Cancelled when the terminal is killed: nothing waits for a reader after that.
    closed: CancellationToken,
    /// The output since the last end of line.
    shown: Mutex<String>,
    /// Messages shown, and whether a host call showed them.
    told: Mutex<VecDeque<(Told, String, bool)>>,
}

impl Screen {
    pub(crate) fn new(out: mpsc::Sender<Vec<u8>>, closed: CancellationToken) -> Self {
        Self {
            out: Mutex::new(Some(out)),
            closed,
            shown: Mutex::default(),
            told: Mutex::default(),
        }
    }

    /// Nothing more is written; the reader is told so once it has what was.
    pub(crate) fn end(&self) {
        lock(&self.out).take();
    }

    /// Sends bytes as they are, waiting for the reader to make room.
    pub(crate) async fn send(&self, bytes: Vec<u8>) {
        if bytes.is_empty() {
            return;
        }
        let out = lock(&self.out).clone();
        if let Some(out) = out {
            tokio::select! {
                _ = out.send(bytes) => {}
                () = self.closed.cancelled() => {}
            }
        }
    }

    /// Writes words, keeping track of the unfinished line.
    pub(crate) async fn write(&self, words: &str) {
        let mut bytes = Vec::with_capacity(words.len());
        editor::text(words, &mut bytes);
        self.keep(words);
        self.send(bytes).await;
    }

    fn keep(&self, words: &str) {
        let mut shown = lock(&self.shown);
        match words.rsplit_once('\n') {
            Some((_, last)) => last.clone_into(&mut shown),
            None => shown.push_str(words),
        }
        if shown.len() > LONGEST_SHOWN {
            shown.clear();
        }
    }

    pub(crate) fn shown(&self) -> String {
        lock(&self.shown).clone()
    }

    /// The cursor is at the start of a line again.
    pub(crate) fn line_ended(&self) {
        lock(&self.shown).clear();
    }

    /// Ends the line if something is on it.
    pub(crate) async fn fresh_line(&self) {
        if !lock(&self.shown).is_empty() {
            self.write("\n").await;
        }
    }

    /// Forgets the messages of a command that is over.
    pub(crate) fn forget(&self) {
        lock(&self.told).clear();
    }

    /// Whether `words` are still to be shown: a message told both ways is shown once.
    fn first_time(&self, what: Told, words: &str, from_host: bool) -> bool {
        let mut told = lock(&self.told);
        let other = told
            .iter()
            .position(|(kind, said, by)| *kind == what && said == words && *by != from_host);
        if let Some(at) = other {
            told.remove(at);
            return false;
        }
        if told.len() >= REMEMBERED {
            told.pop_front();
        }
        told.push_back((what, words.to_owned(), from_host));
        true
    }

    /// Shows a message of `what`, `rest` after its first words.
    pub(crate) async fn tell(&self, what: Told, words: &str, rest: Option<&str>, from_host: bool) {
        if !self.first_time(what, words, from_host) {
            return;
        }
        let (colour, label) = match what {
            Told::Error => (91, ""),
            Told::Warning => (93, "WARNING: "),
            Told::Verbose => (93, "VERBOSE: "),
            Told::Debug => (93, "DEBUG: "),
        };
        self.fresh_line().await;
        let mut text = format!("\x1b[{colour}m{label}{words}");
        if let Some(rest) = rest {
            text.push('\n');
            text.push_str(rest);
        }
        text.push_str("\x1b[0m\n");
        self.write(&text).await;
    }

    /// Writes what the host was told to write, in its colours; `ends` ends the line after it.
    async fn coloured(&self, words: &str, colours: Option<Colours>, ends: bool) {
        let mut text = String::new();
        match colours.and_then(sequence) {
            Some(start) => {
                text.push_str(&start);
                text.push_str(words);
                text.push_str("\x1b[0m");
            }
            None => text.push_str(words),
        }
        if ends {
            text.push('\n');
        }
        self.write(&text).await;
    }
}

/// The sequence that starts `colours`; `None` for the terminal's own.
fn sequence((foreground, background): Colours) -> Option<String> {
    let colour = |value: i32| usize::try_from(value).ok().and_then(|at| SGR.get(at));
    let mut parameters = Vec::new();
    if foreground != PLAIN.0 {
        parameters.extend(colour(foreground).map(ToString::to_string));
    }
    if background != PLAIN.1 {
        parameters.extend(colour(background).map(|code| (code + 10).to_string()));
    }
    (!parameters.is_empty()).then(|| format!("\x1b[{}m", parameters.join(";")))
}

/// A line that is wanted from the person.
pub(crate) struct Ask {
    pub prompt: String,
    pub kind: Kind,
    pub reply: oneshot::Sender<Typed>,
}

/// Asks the console for lines.
#[derive(Clone)]
pub(crate) struct Keyboard(pub mpsc::Sender<Ask>);

impl Keyboard {
    /// `None` when the terminal is over.
    pub(crate) async fn ask(&self, prompt: &str, kind: Kind) -> Option<Typed> {
        let (reply, answer) = oneshot::channel();
        let ask = Ask {
            prompt: prompt.to_owned(),
            kind,
            reply,
        };
        self.0.send(ask).await.ok()?;
        answer.await.ok()
    }
}

/// What stops the pipeline that runs; `None` when none does.
pub(crate) type Interrupt = Arc<Mutex<Option<CancellationToken>>>;

pub(crate) struct Host {
    pub screen: Arc<Screen>,
    pub keyboard: Keyboard,
    pub observer: Arc<Observer>,
    pub interrupt: Interrupt,
}

/// A choice's label without the mark of its key, and the key: the letter after `&`.
fn hotkey(label: &str) -> (String, String) {
    match label.split_once('&') {
        Some((before, after)) => {
            let key = after.chars().next().map(|c| c.to_uppercase().to_string());
            (format!("{before}{after}"), key.unwrap_or_default())
        }
        None => (label.to_owned(), String::new()),
    }
}

/// The choice `answer` names: its key or its whole label.
fn chosen(answer: &str, choices: &[(String, String)]) -> Option<usize> {
    let answer = answer.trim();
    if answer.is_empty() {
        return None;
    }
    choices.iter().position(|(label, _)| {
        let (label, key) = hotkey(label);
        answer.eq_ignore_ascii_case(&key) || answer.eq_ignore_ascii_case(&label)
    })
}

impl Host {
    async fn line(&self, prompt: &str, kind: Kind) -> psrp_rs::Result<String> {
        match self.keyboard.ask(prompt, kind).await {
            Some(Typed::Line(line)) => Ok(line),
            Some(Typed::Abort) | None => {
                // The server is answered first, so that it is not left waiting, and the pipeline is stopped after.
                if let Some(token) = lock(&self.interrupt).clone() {
                    self.observer.cancel_after_send(token);
                }
                Err(PsrpError::Protocol(
                    "the person stopped the command".to_owned(),
                ))
            }
        }
    }

    async fn heading(&self, caption: &str, message: &str) {
        for part in [caption, message] {
            if !part.is_empty() {
                self.screen.fresh_line().await;
                self.screen.write(&format!("{part}\n")).await;
            }
        }
    }
}

#[async_trait]
impl PsHost for Host {
    async fn write(&self, text: &str) {
        let colours = self.observer.colours();
        self.screen.coloured(text, colours, false).await;
    }

    async fn write_line(&self, text: &str) {
        let colours = self.observer.colours();
        self.screen.coloured(text, colours, true).await;
    }

    async fn write_error_line(&self, text: &str) {
        self.screen.tell(Told::Error, text, None, true).await;
    }

    async fn write_warning_line(&self, text: &str) {
        self.screen.tell(Told::Warning, text, None, true).await;
    }

    async fn write_verbose_line(&self, text: &str) {
        self.screen.tell(Told::Verbose, text, None, true).await;
    }

    async fn write_debug_line(&self, text: &str) {
        self.screen.tell(Told::Debug, text, None, true).await;
    }

    async fn read_line(&self) -> psrp_rs::Result<String> {
        self.line("", Kind::Answer).await
    }

    async fn read_line_as_secure_string(&self) -> psrp_rs::Result<String> {
        self.line("", Kind::Secret).await
    }

    async fn prompt(
        &self,
        caption: &str,
        message: &str,
        fields: &[String],
    ) -> psrp_rs::Result<Vec<PsValue>> {
        let secrets = self.observer.secrets();
        self.heading(caption, message).await;
        let mut answers = Vec::with_capacity(fields.len());
        for (at, field) in fields.iter().enumerate() {
            let secret = secrets.get(at).copied().unwrap_or(false);
            let kind = if secret { Kind::Secret } else { Kind::Answer };
            let line = self.line(&format!("{field}: "), kind).await?;
            answers.push(if secret {
                PsValue::SecureString(line)
            } else {
                PsValue::String(line)
            });
        }
        Ok(answers)
    }

    async fn prompt_for_choice(
        &self,
        caption: &str,
        message: &str,
        choices: &[(String, String)],
        default: i32,
    ) -> psrp_rs::Result<i32> {
        self.heading(caption, message).await;
        let usual = usize::try_from(default).ok().and_then(|at| choices.get(at));
        let mut question = String::new();
        for (label, _) in choices {
            let (label, key) = hotkey(label);
            question.push_str(&format!("[{key}] {label}  "));
        }
        question.push_str("[?] Help");
        if let Some((label, _)) = usual {
            let (label, key) = hotkey(label);
            let name = if key.is_empty() { label } else { key };
            question.push_str(&format!(" (default is \"{name}\")"));
        }
        question.push_str(": ");
        loop {
            let answer = self.line(&question, Kind::Answer).await?;
            if let Some(at) = chosen(&answer, choices) {
                return Ok(i32::try_from(at).unwrap_or(default));
            }
            if answer.trim().is_empty() && usual.is_some() {
                return Ok(default);
            }
            if answer.trim() == "?" {
                for (label, help) in choices {
                    let (label, key) = hotkey(label);
                    self.screen
                        .write(&format!("{key} - {label}: {help}\n"))
                        .await;
                }
            }
        }
    }

    async fn get_credential(
        &self,
        caption: &str,
        message: &str,
        user: &str,
    ) -> psrp_rs::Result<(String, String)> {
        self.heading(caption, message).await;
        let user = if user.is_empty() {
            self.line("User: ", Kind::Answer).await?
        } else {
            user.to_owned()
        };
        let password = self
            .line(&format!("Password for user {user}: "), Kind::Secret)
            .await?;
        Ok((user, password))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_are_those_of_a_console() {
        assert_eq!(sequence(PLAIN), None);
        assert_eq!(sequence((12, 0)).as_deref(), Some("\x1b[91m"));
        assert_eq!(sequence((0, 14)).as_deref(), Some("\x1b[30;103m"));
        assert_eq!(sequence((99, 0)), None);
    }

    #[test]
    fn a_choice_is_named_by_its_key_or_its_label() {
        let choices = [
            ("&Yes".to_owned(), String::new()),
            ("Yes to &All".to_owned(), String::new()),
        ];
        assert_eq!(chosen("y", &choices), Some(0));
        assert_eq!(chosen("A", &choices), Some(1));
        assert_eq!(chosen("yes to all", &choices), Some(1));
        assert_eq!(chosen("", &choices), None);
        assert_eq!(chosen("z", &choices), None);
    }

    #[tokio::test]
    async fn a_message_told_twice_is_shown_once() {
        let (out, mut read) = mpsc::channel(8);
        let screen = Screen::new(out, CancellationToken::new());
        screen.tell(Told::Warning, "low", None, true).await;
        screen.tell(Told::Warning, "low", None, false).await;
        screen.tell(Told::Warning, "low", None, false).await;
        drop(screen);
        let mut shown = Vec::new();
        while let Some(bytes) = read.recv().await {
            shown.extend(bytes);
        }
        let shown = String::from_utf8(shown).unwrap();
        assert_eq!(shown.matches("WARNING: low").count(), 2, "{shown:?}");
    }
}
