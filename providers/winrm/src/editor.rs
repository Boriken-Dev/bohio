// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The line that is typed at this side: keys in, the bytes that draw it out. It does no I/O of its own.

use std::collections::VecDeque;

use unicode_width::UnicodeWidthChar;

/// The longest escape sequence of a key that is waited for, in bytes.
const LONGEST_KEY: usize = 16;
const BELL: u8 = 0x07;

/// What a line is read for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// A command: remembered in the history.
    Command,
    /// An answer to what a command asks.
    Answer,
    /// An answer that is not shown.
    Secret,
}

/// How reading a line came to an end.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Typed {
    Line(String),
    /// Ctrl-C.
    Abort,
}

enum Key {
    Char(char),
    Return,
    /// The second byte of an Enter sent as two, or an Enter of its own.
    LineFeed,
    Backspace,
    Delete,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    Abort,
    ClearBefore,
    ClearAfter,
    ClearWord,
    ClearScreen,
    Nothing,
}

pub(crate) struct Editor {
    /// The last line of the prompt, which is drawn again with what is typed after it.
    prompt: String,
    line: Vec<char>,
    /// Where the next character goes, in characters.
    cursor: usize,
    kind: Kind,
    history: VecDeque<String>,
    most_history: usize,
    most_bytes: usize,
    /// The place in the history that is shown; its length for the line being typed.
    at: usize,
    draft: Vec<char>,
    columns: usize,
    /// The row of the cursor below the row the prompt's last line starts on.
    row: usize,
    /// The last key was a carriage return, so a line feed after it is the same Enter.
    returned: bool,
}

impl Editor {
    pub(crate) fn new(columns: u16, most_history: usize, most_bytes: usize) -> Self {
        let mut editor = Self {
            prompt: String::new(),
            line: Vec::new(),
            cursor: 0,
            kind: Kind::Command,
            history: VecDeque::new(),
            most_history,
            most_bytes,
            at: 0,
            draft: Vec::new(),
            columns: 80,
            row: 0,
            returned: false,
        };
        editor.resize(columns);
        editor
    }

    pub(crate) fn resize(&mut self, columns: u16) {
        self.columns = if columns == 0 {
            80
        } else {
            usize::from(columns)
        };
    }

    /// Starts a line after `prompt`, which follows `shown`, an unfinished line already on the screen.
    pub(crate) fn begin(&mut self, shown: &str, prompt: &str, kind: Kind, out: &mut Vec<u8>) {
        self.kind = kind;
        self.line.clear();
        self.cursor = 0;
        self.draft.clear();
        self.at = self.history.len();
        // Back to where `shown` starts, so that it is drawn over and not after itself.
        shown.clone_into(&mut self.prompt);
        let up = self.place(0).0;
        if up > 0 {
            sequence(out, up, 'A');
        }
        let whole = format!("{shown}{prompt}");
        let (before, last) = match whole.rfind('\n') {
            Some(at) => whole.split_at(at + 1),
            None => ("", whole.as_str()),
        };
        if !before.is_empty() {
            out.extend_from_slice(b"\r\x1b[J");
            text(before, out);
        }
        last.clone_into(&mut self.prompt);
        self.row = 0;
        self.draw(out);
    }

    /// Takes keys from the front of `input` until a line is done; `None` when `input` holds no more of them.
    pub(crate) fn feed(&mut self, input: &mut VecDeque<u8>, out: &mut Vec<u8>) -> Option<Typed> {
        while let Some((key, used)) = read_key(input) {
            input.drain(..used);
            let returned = std::mem::replace(&mut self.returned, false);
            match key {
                Key::Return => {
                    self.returned = true;
                    return Some(self.enter(out));
                }
                Key::LineFeed if returned => {}
                Key::LineFeed => return Some(self.enter(out)),
                Key::Abort => {
                    self.move_to_end(out);
                    out.extend_from_slice(b"^C\r\n");
                    self.line.clear();
                    self.cursor = 0;
                    return Some(Typed::Abort);
                }
                key => self.edit(key, out),
            }
        }
        None
    }

    fn enter(&mut self, out: &mut Vec<u8>) -> Typed {
        self.move_to_end(out);
        out.extend_from_slice(b"\r\n");
        let line: String = self.line.drain(..).collect();
        self.cursor = 0;
        if self.kind == Kind::Command
            && !line.trim().is_empty()
            && self.history.back() != Some(&line)
        {
            self.history.push_back(line.clone());
            while self.history.len() > self.most_history {
                self.history.pop_front();
            }
        }
        Typed::Line(line)
    }

    fn edit(&mut self, key: Key, out: &mut Vec<u8>) {
        match key {
            Key::Char(c) => return self.insert(c, out),
            Key::Backspace if self.cursor > 0 => {
                self.cursor -= 1;
                self.line.remove(self.cursor);
            }
            Key::Delete if self.cursor < self.line.len() => {
                self.line.remove(self.cursor);
            }
            Key::Left if self.cursor > 0 => self.cursor -= 1,
            Key::Right if self.cursor < self.line.len() => self.cursor += 1,
            Key::Home => self.cursor = 0,
            Key::End => self.cursor = self.line.len(),
            Key::Up if self.kind == Kind::Command && self.at > 0 => {
                if self.at == self.history.len() {
                    self.draft = self.line.clone();
                }
                self.at -= 1;
                self.recall();
            }
            Key::Down if self.kind == Kind::Command && self.at < self.history.len() => {
                self.at += 1;
                self.recall();
            }
            Key::ClearBefore => {
                self.line.drain(..self.cursor);
                self.cursor = 0;
            }
            Key::ClearAfter => self.line.truncate(self.cursor),
            Key::ClearWord => {
                let mut start = self.cursor;
                while start > 0 && self.line[start - 1] == ' ' {
                    start -= 1;
                }
                while start > 0 && self.line[start - 1] != ' ' {
                    start -= 1;
                }
                self.line.drain(start..self.cursor);
                self.cursor = start;
            }
            Key::ClearScreen => {
                out.extend_from_slice(b"\x1b[H\x1b[2J");
                self.row = 0;
            }
            _ => return,
        }
        self.draw(out);
    }

    fn recall(&mut self) {
        self.line = match self.history.get(self.at) {
            Some(line) => line.chars().collect(),
            None => self.draft.clone(),
        };
        self.cursor = self.line.len();
    }

    fn insert(&mut self, c: char, out: &mut Vec<u8>) {
        let bytes: usize = self.line.iter().map(|c| c.len_utf8()).sum();
        if bytes + c.len_utf8() > self.most_bytes {
            out.push(BELL);
            return;
        }
        let at_end = self.cursor == self.line.len();
        self.line.insert(self.cursor, c);
        self.cursor += 1;
        if !at_end {
            self.draw(out);
        } else if self.kind != Kind::Secret {
            // Typed at the end, only the character itself is to be drawn.
            text(c.encode_utf8(&mut [0; 4]), out);
            let (row, column) = self.place(self.cursor);
            self.row = row;
            if column == 0 {
                out.extend_from_slice(b"\r\n");
            }
        }
    }

    /// The row and the column after the prompt and `upto` characters of the line.
    fn place(&self, upto: usize) -> (usize, usize) {
        let mut row = 0;
        let mut column = 0;
        let shown = if self.kind == Kind::Secret { 0 } else { upto };
        for c in visible(&self.prompt).chain(self.line.iter().take(shown).copied()) {
            let width = c.width().unwrap_or(0);
            if column + width > self.columns && column > 0 {
                row += 1;
                column = 0;
            }
            column += width;
        }
        if column >= self.columns {
            (row + 1, 0)
        } else {
            (row, column)
        }
    }

    /// Draws the prompt's line and what is typed, and leaves the cursor where it belongs.
    fn draw(&mut self, out: &mut Vec<u8>) {
        if self.row > 0 {
            sequence(out, self.row, 'A');
        }
        out.extend_from_slice(b"\r\x1b[J");
        text(&self.prompt, out);
        if self.kind != Kind::Secret {
            let line: String = self.line.iter().collect();
            text(&line, out);
        }
        let (end_row, end_column) = self.place(self.line.len());
        // A line that fills its last row leaves the cursor on it until something wraps it.
        if end_column == 0 && end_row > 0 {
            out.extend_from_slice(b"\r\n");
        }
        let (row, column) = self.place(self.cursor);
        if (row, column) != (end_row, end_column) {
            if end_row > row {
                sequence(out, end_row - row, 'A');
            }
            out.push(b'\r');
            if column > 0 {
                sequence(out, column, 'C');
            }
        }
        self.row = row;
    }

    fn move_to_end(&mut self, out: &mut Vec<u8>) {
        if self.cursor != self.line.len() {
            self.cursor = self.line.len();
            self.draw(out);
        }
    }
}

/// `words` as a terminal takes them: a line feed returns the carriage too.
pub(crate) fn text(words: &str, out: &mut Vec<u8>) {
    let mut before = 0;
    for byte in words.bytes() {
        if byte == b'\n' && before != b'\r' {
            out.push(b'\r');
        }
        out.push(byte);
        before = byte;
    }
}

/// A control sequence with a count.
fn sequence(out: &mut Vec<u8>, count: usize, ends: char) {
    out.extend_from_slice(format!("\x1b[{count}{ends}").as_bytes());
}

/// The characters of `prompt` that take room: its control sequences do not.
fn visible(prompt: &str) -> impl Iterator<Item = char> {
    let mut inside = false;
    let mut escaped = false;
    prompt.chars().filter(move |&c| {
        if escaped {
            escaped = false;
            inside = c == '[';
            false
        } else if inside {
            inside = !('\x40'..='\x7e').contains(&c);
            false
        } else {
            escaped = c == '\x1b';
            !escaped
        }
    })
}

/// The first key of `input` and the bytes it is made of; `None` while it is not whole.
fn read_key(input: &VecDeque<u8>) -> Option<(Key, usize)> {
    let first = *input.front()?;
    let key = match first {
        b'\r' => Key::Return,
        b'\n' => Key::LineFeed,
        0x7f | 0x08 => Key::Backspace,
        0x01 => Key::Home,
        0x02 => Key::Left,
        0x03 => Key::Abort,
        0x05 => Key::End,
        0x06 => Key::Right,
        0x0b => Key::ClearAfter,
        0x0c => Key::ClearScreen,
        0x15 => Key::ClearBefore,
        0x17 => Key::ClearWord,
        b'\t' => Key::Char(' '),
        0x1b => return escape(input),
        0x00..=0x1f => Key::Nothing,
        0x20..=0x7e => Key::Char(char::from(first)),
        _ => return utf8(input),
    };
    Some((key, 1))
}

fn utf8(input: &VecDeque<u8>) -> Option<(Key, usize)> {
    let length = match input.front()? {
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        _ => return Some((Key::Char(char::REPLACEMENT_CHARACTER), 1)),
    };
    let bytes: Vec<u8> = input.iter().take(length).copied().collect();
    if bytes[1..].iter().any(|byte| byte & 0xc0 != 0x80) {
        return Some((Key::Char(char::REPLACEMENT_CHARACTER), 1));
    }
    if bytes.len() < length {
        return None;
    }
    let read = std::str::from_utf8(&bytes)
        .ok()
        .and_then(|read| read.chars().next())
        .unwrap_or(char::REPLACEMENT_CHARACTER);
    Some((Key::Char(read), length))
}

fn escape(input: &VecDeque<u8>) -> Option<(Key, usize)> {
    let second = *input.get(1)?;
    if second != b'[' && second != b'O' {
        // Not the start of a key's sequence: the escape alone is dropped.
        return Some((Key::Nothing, 1));
    }
    let Some(end) =
        (2..input.len().min(LONGEST_KEY)).find(|&at| (0x40..=0x7e).contains(&input[at]))
    else {
        return (input.len() >= LONGEST_KEY).then_some((Key::Nothing, LONGEST_KEY));
    };
    let parameters: Vec<u8> = input.iter().skip(2).take(end - 2).copied().collect();
    let key = match (input[end], parameters.as_slice()) {
        (b'A', _) => Key::Up,
        (b'B', _) => Key::Down,
        (b'C', _) => Key::Right,
        (b'D', _) => Key::Left,
        (b'H', _) | (b'~', b"1" | b"7") => Key::Home,
        (b'F', _) | (b'~', b"4" | b"8") => Key::End,
        (b'~', b"3") => Key::Delete,
        _ => Key::Nothing,
    };
    Some((key, end + 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(bytes: &[u8]) -> VecDeque<u8> {
        bytes.iter().copied().collect()
    }

    fn started(kind: Kind) -> (Editor, Vec<u8>) {
        let mut editor = Editor::new(80, 10, 100);
        let mut out = Vec::new();
        editor.begin("", "PS> ", kind, &mut out);
        out.clear();
        (editor, out)
    }

    fn typed(editor: &mut Editor, bytes: &[u8]) -> Option<Typed> {
        editor.feed(&mut keys(bytes), &mut Vec::new())
    }

    fn line(words: &str) -> Option<Typed> {
        Some(Typed::Line(words.to_owned()))
    }

    #[test]
    fn what_is_typed_at_the_end_is_echoed_and_enter_gives_the_line() {
        let (mut editor, mut out) = started(Kind::Command);
        let mut input = keys("écho".as_bytes());
        assert_eq!(editor.feed(&mut input, &mut out), None);
        assert_eq!(out, "écho".as_bytes());
        out.clear();
        input.extend(b"\r\nnext");
        assert_eq!(editor.feed(&mut input, &mut out), line("écho"));
        assert_eq!(out, b"\r\n");
        // What follows the Enter waits for the next line.
        assert_eq!(input, keys(b"\nnext"));
    }

    #[test]
    fn the_arrows_home_end_and_removal_change_the_line_where_they_point() {
        let (mut editor, _) = started(Kind::Command);
        // "abc", left twice, X, Home, Delete, End, Backspace.
        let keys = b"abc\x1b[D\x1b[DX\x1b[H\x1b[3~\x1b[F\x7f\r";
        assert_eq!(typed(&mut editor, keys), line("Xb"));
    }

    #[test]
    fn a_key_in_pieces_is_waited_for() {
        let (mut editor, mut out) = started(Kind::Command);
        let mut input = keys(b"ab\x1b[");
        assert_eq!(editor.feed(&mut input, &mut out), None);
        input.extend(b"Dx\r");
        assert_eq!(editor.feed(&mut input, &mut out), line("axb"));
        let accent = "é".as_bytes();
        let mut input = keys(&accent[..1]);
        editor.begin("", "PS> ", Kind::Command, &mut out);
        assert_eq!(editor.feed(&mut input, &mut out), None);
        input.extend([accent[1], b'\r']);
        assert_eq!(editor.feed(&mut input, &mut out), line("é"));
    }

    #[test]
    fn the_history_is_walked_and_comes_back_to_what_was_being_typed() {
        let (mut editor, mut out) = started(Kind::Command);
        for command in ["one\r", "two\r"] {
            typed(&mut editor, command.as_bytes());
            editor.begin("", "PS> ", Kind::Command, &mut out);
        }
        assert_eq!(typed(&mut editor, b"thr\x1b[A\x1b[A\r"), line("one"));
        editor.begin("", "PS> ", Kind::Command, &mut out);
        assert_eq!(typed(&mut editor, b"thr\x1b[A\x1b[B\r"), line("thr"));
    }

    #[test]
    fn a_secret_is_neither_shown_nor_remembered() {
        let (mut editor, mut out) = started(Kind::Secret);
        let mut input = keys(b"hunter2\x1b[D\r");
        assert_eq!(editor.feed(&mut input, &mut out), line("hunter2"));
        assert!(!String::from_utf8_lossy(&out).contains("hunter"));
        assert!(editor.history.is_empty());
    }

    #[test]
    fn ctrl_c_gives_the_line_up() {
        let (mut editor, mut out) = started(Kind::Command);
        let mut input = keys(b"rm x\x03");
        assert_eq!(editor.feed(&mut input, &mut out), Some(Typed::Abort));
        assert!(out.ends_with(b"^C\r\n"));
    }

    #[test]
    fn a_line_longer_than_the_terminal_is_drawn_over_its_rows() {
        let mut editor = Editor::new(8, 10, 100);
        let mut out = Vec::new();
        editor.begin("", "> ", Kind::Command, &mut out);
        out.clear();
        // Six characters fill the first row, so the cursor is put on the next.
        editor.feed(&mut keys(b"abcdef"), &mut out);
        assert_eq!(out, b"abcdef\r\n");
        out.clear();
        editor.feed(&mut keys(b"g\x1b[H"), &mut out);
        assert!(out.ends_with(b"\x1b[1A\r\x1b[2C"), "{out:?}");
    }

    #[test]
    fn a_line_has_a_bound() {
        let mut editor = Editor::new(80, 10, 3);
        let mut out = Vec::new();
        editor.begin("", "", Kind::Command, &mut out);
        assert_eq!(editor.feed(&mut keys(b"abcd\r"), &mut out), line("abc"));
        assert!(out.contains(&BELL));
    }
}
