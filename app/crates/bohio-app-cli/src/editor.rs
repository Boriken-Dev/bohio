//! What the keys of a terminal in raw mode mean: a line typed in answer, and the escape of a session.

/// How a line ended.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Line {
    Typed(String),
    /// Ctrl-C, Ctrl-D or Escape.
    GivenUp,
}

/// A line as it is typed.
pub(crate) struct Editor {
    line: Vec<u8>,
    secret: bool,
}

impl Editor {
    pub(crate) fn new(secret: bool) -> Self {
        Self {
            line: Vec::new(),
            secret,
        }
    }

    /// Takes what was typed up to the line's end, and answers what to show for it, how much of it was used, and the line
    /// once it ends.
    pub(crate) fn feed(&mut self, typed: &[u8]) -> (Vec<u8>, usize, Option<Line>) {
        let mut echo = Vec::new();
        // An arrow or another special key comes whole, and is no part of a line.
        if typed.len() > 1 && typed[0] == 0x1b {
            return (echo, typed.len(), None);
        }
        for (at, &byte) in typed.iter().enumerate() {
            match byte {
                b'\r' | b'\n' => {
                    let line = String::from_utf8_lossy(&self.line).into_owned();
                    self.line.clear();
                    return (echo, at + 1, Some(Line::Typed(line)));
                }
                0x03 | 0x04 | 0x1b => return (echo, at + 1, Some(Line::GivenUp)),
                0x08 | 0x7f => self.erase(&mut echo),
                0x15 => {
                    while !self.line.is_empty() {
                        self.erase(&mut echo);
                    }
                }
                byte if byte < 0x20 => {}
                byte => {
                    self.line.push(byte);
                    if !self.secret {
                        echo.push(byte);
                    }
                }
            }
        }
        (echo, typed.len(), None)
    }

    /// Takes the last character back, all its bytes.
    fn erase(&mut self, echo: &mut Vec<u8>) {
        let mut erased = false;
        while let Some(byte) = self.line.pop() {
            erased = true;
            if byte & 0xc0 != 0x80 {
                break;
            }
        }
        if erased && !self.secret {
            echo.extend_from_slice(b"\x08 \x08");
        }
    }
}

/// What the escape of a session asks for.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Asked {
    End,
    Help,
    /// Stop this program until its shell goes on with it.
    Suspend,
    /// How much went each way, and for how long.
    Counts,
}

/// Takes the escapes out of what is typed in a session.
pub(crate) struct Escapes {
    key: Option<u8>,
    begun: bool,
}

impl Escapes {
    pub(crate) fn new(key: Option<u8>) -> Self {
        Self { key, begun: false }
    }

    /// What of `typed` goes to the machine, and what was asked of this side. Nothing after an end goes.
    pub(crate) fn feed(&mut self, typed: &[u8]) -> (Vec<u8>, Vec<Asked>) {
        let mut send = Vec::with_capacity(typed.len());
        let mut asked = Vec::new();
        for &byte in typed {
            if self.begun {
                self.begun = false;
                match byte {
                    b'.' => {
                        asked.push(Asked::End);
                        break;
                    }
                    b'?' => asked.push(Asked::Help),
                    b's' => asked.push(Asked::Counts),
                    // Windows has no way to suspend a program from its console.
                    b'z' if cfg!(unix) => asked.push(Asked::Suspend),
                    b'q' => send.extend(self.key),
                    byte if Some(byte) == self.key => send.push(byte),
                    // Not an escape after all, so both go.
                    byte => {
                        send.extend(self.key);
                        send.push(byte);
                    }
                }
            } else if Some(byte) == self.key {
                self.begun = true;
            } else {
                send.push(byte);
            }
        }
        (send, asked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_edited_and_a_secret_is_not_shown() {
        let mut shown = Editor::new(false);
        let (echo, used, line) = shown.feed("a\u{e9}\u{7f}b\rrest".as_bytes());
        assert_eq!(line, Some(Line::Typed("ab".to_owned())));
        assert_eq!(used, "a\u{e9}\u{7f}b\r".len());
        assert_eq!(echo, "a\u{e9}\x08 \x08b".as_bytes());
        let mut secret = Editor::new(true);
        let (echo, _, line) = secret.feed(b"pass\x15word\r");
        assert_eq!(line, Some(Line::Typed("word".to_owned())));
        assert!(echo.is_empty());
        assert_eq!(secret.feed(b"x\x03").2, Some(Line::GivenUp));
        assert_eq!(secret.feed(b"\x1b[A"), (Vec::new(), 3, None));
    }

    #[test]
    fn the_escape_ends_helps_and_sends_itself() {
        let mut escapes = Escapes::new(Some(0x1d));
        assert_eq!(escapes.feed(b"ab\x1d"), (b"ab".to_vec(), vec![]));
        assert_eq!(escapes.feed(b"?c"), (b"c".to_vec(), vec![Asked::Help]));
        assert_eq!(escapes.feed(b"\x1d\x1d"), (vec![0x1d], vec![]));
        assert_eq!(escapes.feed(b"\x1dx"), (vec![0x1d, b'x'], vec![]));
        assert_eq!(escapes.feed(b"\x1dqa"), (vec![0x1d, b'a'], vec![]));
        assert_eq!(escapes.feed(b"\x1ds"), (vec![], vec![Asked::Counts]));
        let suspends = if cfg!(unix) {
            (vec![], vec![Asked::Suspend])
        } else {
            (vec![0x1d, b'z'], vec![])
        };
        assert_eq!(escapes.feed(b"\x1dz"), suspends);
        assert_eq!(escapes.feed(b"a\x1d.b"), (b"a".to_vec(), vec![Asked::End]));
        let mut none = Escapes::new(None);
        assert_eq!(none.feed(b"\x1d."), (b"\x1d.".to_vec(), vec![]));
    }
}
