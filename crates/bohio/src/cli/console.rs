//! This side's console while a terminal of the host has it: put into raw mode, read, printed on, and put back.

use std::io::{self, Read, Write};

pub(crate) use sys::Raw;

/// Where what goes to the host comes from.
pub(crate) enum Input {
    /// Standard input as it is, at most so many bytes at once.
    Stream(usize),
    /// The keys of a Windows console in raw mode.
    #[cfg(windows)]
    Keys(sys::Keyboard),
}

impl Input {
    /// The input of a process whose console is in raw mode when `raw`, read `chunk` bytes at a time.
    pub(crate) fn new(raw: bool, chunk: usize) -> Self {
        #[cfg(windows)]
        if raw && let Ok(keys) = sys::Keyboard::new() {
            return Self::Keys(keys);
        }
        #[cfg(not(windows))]
        let _ = raw;
        Self::Stream(chunk.max(1))
    }

    /// What was typed or came next, waiting for it; empty when there is no more.
    pub(crate) fn read(&mut self) -> io::Result<Vec<u8>> {
        match self {
            Self::Stream(chunk) => {
                let mut data = vec![0; *chunk];
                let count = io::stdin().lock().read(&mut data)?;
                data.truncate(count);
                Ok(data)
            }
            #[cfg(windows)]
            Self::Keys(keys) => keys.read(),
        }
    }
}

/// Standard output, for what a terminal of the host prints.
pub(crate) struct Output {
    /// The start of a character, on a Windows console, which takes whole text only.
    held: Option<Vec<u8>>,
}

impl Output {
    pub(crate) fn new() -> Self {
        let text = cfg!(windows) && io::IsTerminal::is_terminal(&io::stdout());
        Self {
            held: text.then(Vec::new),
        }
    }

    pub(crate) fn print(&mut self, data: &[u8]) -> io::Result<()> {
        let mut out = io::stdout().lock();
        match &mut self.held {
            Some(held) => out.write_all(whole(held, data).as_bytes())?,
            None => out.write_all(data)?,
        }
        out.flush()
    }
}

/// The text in `held` and `data`, with what is no UTF-8 marked and the start of a character that is not all there left in
/// `held`.
fn whole(held: &mut Vec<u8>, data: &[u8]) -> String {
    held.extend_from_slice(data);
    let mut text = String::new();
    let mut used = 0;
    for chunk in held.utf8_chunks() {
        text.push_str(chunk.valid());
        used += chunk.valid().len();
        let invalid = chunk.invalid();
        if invalid.is_empty() {
            continue;
        }
        let at_end = used + invalid.len() == held.len();
        if at_end && std::str::from_utf8(invalid).is_err_and(|error| error.error_len().is_none()) {
            break;
        }
        text.push('\u{fffd}');
        used += invalid.len();
    }
    held.drain(..used);
    text
}

#[cfg(windows)]
mod sys {
    use std::io;

    use crossterm_winapi::{Console, ConsoleMode, Handle, InputRecord, KeyEventRecord};

    const PROCESSED_INPUT: u32 = 0x0001;
    const LINE_INPUT: u32 = 0x0002;
    const ECHO_INPUT: u32 = 0x0004;
    const VIRTUAL_TERMINAL_INPUT: u32 = 0x0200;
    const PROCESSED_OUTPUT: u32 = 0x0001;
    const VIRTUAL_TERMINAL_PROCESSING: u32 = 0x0004;
    const NO_AUTO_RETURN: u32 = 0x0008;

    const ALT: u16 = 0x12;
    const SPACE: u16 = 0x20;
    const TWO: u16 = 0x32;
    const CTRL: u32 = 0x0004 | 0x0008;

    /// The most keys that are read as one.
    const MOST: usize = 4096;

    /// The console's modes as they were; they are put back when this is dropped.
    pub(crate) struct Raw {
        input: (ConsoleMode, u32),
        output: Option<(ConsoleMode, u32)>,
    }

    impl Raw {
        /// Keys come one by one and are not shown, special ones as the sequences a terminal sends; the sequences that are
        /// printed are acted on.
        pub(crate) fn enter() -> io::Result<Self> {
            let input = ConsoleMode::from(Handle::current_in_handle()?);
            let was = input.mode()?;
            let typed = was & !(PROCESSED_INPUT | LINE_INPUT | ECHO_INPUT);
            input.set_mode(typed | VIRTUAL_TERMINAL_INPUT)?;
            Ok(Self {
                input: (input, was),
                output: screen().ok(),
            })
        }
    }

    fn screen() -> io::Result<(ConsoleMode, u32)> {
        let screen = ConsoleMode::from(Handle::current_out_handle()?);
        let was = screen.mode()?;
        screen.set_mode(was | PROCESSED_OUTPUT | VIRTUAL_TERMINAL_PROCESSING | NO_AUTO_RETURN)?;
        Ok((screen, was))
    }

    impl Drop for Raw {
        fn drop(&mut self) {
            // Nothing is left to do about a console that does not take its old mode.
            let _ = self.input.0.set_mode(self.input.1);
            if let Some((screen, was)) = &self.output {
                let _ = screen.set_mode(*was);
            }
        }
    }

    /// The console's keys as the bytes a terminal sends. They are read as events: read as text, a Ctrl-Z would be the end of
    /// the input.
    pub(crate) struct Keyboard {
        console: Console,
        /// The first half of a character, whose second has not come.
        half: Option<u16>,
    }

    impl Keyboard {
        pub(crate) fn new() -> io::Result<Self> {
            Ok(Self {
                console: Console::from(Handle::current_in_handle()?),
                half: None,
            })
        }

        /// The next keys, waiting for one.
        pub(crate) fn read(&mut self) -> io::Result<Vec<u8>> {
            let mut units: Vec<u16> = self.half.take().into_iter().collect();
            loop {
                if let InputRecord::KeyEvent(key) = self.console.read_single_input_event()? {
                    push(&mut units, &key);
                }
                let typed = !units.is_empty()
                    && (units.len() >= MOST || self.console.number_of_console_input_events()? == 0);
                if !typed {
                    continue;
                }
                self.half = units.pop_if(|unit| (0xd800..0xdc00).contains(unit));
                if !units.is_empty() {
                    return Ok(String::from_utf16_lossy(&units).into_bytes());
                }
                units.extend(self.half.take());
            }
        }
    }

    fn push(units: &mut Vec<u16>, key: &KeyEventRecord) {
        // A character typed by its number arrives as Alt is let go.
        let by_number = key.virtual_key_code == ALT && key.u_char != 0;
        if !key.key_down && !by_number {
            return;
        }
        let nul =
            key.control_key_state.has_state(CTRL) && [SPACE, TWO].contains(&key.virtual_key_code);
        if key.u_char != 0 || nul {
            let times = usize::from(key.repeat_count.max(1));
            units.extend(std::iter::repeat_n(key.u_char, times));
        }
    }
}

#[cfg(not(windows))]
mod sys {
    use std::io;

    use crossterm::terminal;

    /// The terminal in raw mode; its modes are put back when this is dropped.
    pub(crate) struct Raw(());

    impl Raw {
        /// Keys come one by one and are not shown.
        pub(crate) fn enter() -> io::Result<Self> {
            terminal::enable_raw_mode()?;
            Ok(Self(()))
        }
    }

    impl Drop for Raw {
        fn drop(&mut self) {
            // Nothing is left to do about a terminal that does not take its old mode.
            let _ = terminal::disable_raw_mode();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_character_cut_in_two_is_put_together_and_what_is_none_is_marked() {
        let mut held = Vec::new();
        assert_eq!(whole(&mut held, b"a\xc3"), "a");
        assert_eq!(whole(&mut held, b"\xa9b"), "\u{e9}b");
        assert_eq!(whole(&mut held, b"\xffc\xe2\x82"), "\u{fffd}c");
        assert_eq!(whole(&mut held, b"x"), "\u{fffd}x");
        assert!(held.is_empty());
    }
}
