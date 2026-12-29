//! The console: taken over for a session or a question, and put back however that ends.

use std::io::{self, Write};

pub(crate) use sys::{Keyboard, Raw, Screen};

/// What of `held` and `data` is whole UTF-8, with the start of a character that is not all there kept in `held`. A
/// Windows console takes text only.
pub(crate) fn whole(held: &mut Vec<u8>, data: &[u8]) -> String {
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
        // At the end, what could still become a character waits for the rest of it.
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
        /// Keys come one by one and are not shown.
        pub(crate) fn keys() -> io::Result<Self> {
            Self::enter(0, false)
        }

        /// As [`Raw::keys`], with special keys as their escape sequences and the machine's sequences acted on.
        pub(crate) fn session() -> io::Result<Self> {
            Self::enter(VIRTUAL_TERMINAL_INPUT, true)
        }

        fn enter(more: u32, output: bool) -> io::Result<Self> {
            let input = ConsoleMode::from(Handle::current_in_handle()?);
            let was = input.mode()?;
            input.set_mode(was & !(PROCESSED_INPUT | LINE_INPUT | ECHO_INPUT) | more)?;
            let mut raw = Self {
                input: (input, was),
                output: None,
            };
            if output {
                let screen = ConsoleMode::from(Handle::current_out_handle()?);
                let was = screen.mode()?;
                let set = PROCESSED_OUTPUT | VIRTUAL_TERMINAL_PROCESSING | NO_AUTO_RETURN;
                screen.set_mode(was | set)?;
                raw.output = Some((screen, was));
            }
            Ok(raw)
        }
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

    /// The console's keys as the bytes a terminal would send. Read as events, so that Ctrl+Z is a key like any other.
    pub(crate) struct Keyboard {
        console: Console,
        /// The first half of a character, whose second has not come.
        half: Option<u16>,
    }

    impl Keyboard {
        /// The process's console, whatever its input is.
        pub(crate) fn device() -> io::Result<Self> {
            Ok(Self {
                console: Console::from(Handle::current_in_handle()?),
                half: None,
            })
        }

        /// The input of a process whose input is its console.
        pub(crate) fn input() -> io::Result<Self> {
            Self::device()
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
                if typed {
                    if units
                        .last()
                        .is_some_and(|unit| (0xd800..0xdc00).contains(unit))
                    {
                        self.half = units.pop();
                    }
                    if !units.is_empty() {
                        return Ok(String::from_utf16_lossy(&units).into_bytes());
                    }
                    units = self.half.take().into_iter().collect();
                }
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

    /// The console's screen, whatever the process's output is.
    pub(crate) struct Screen(Console);

    impl Screen {
        pub(crate) fn device() -> io::Result<Self> {
            Ok(Self(Console::from(Handle::current_out_handle()?)))
        }
    }

    impl io::Write for Screen {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            self.0
                .write_char_buffer(String::from_utf8_lossy(data).as_bytes())?;
            Ok(data.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
}

#[cfg(not(windows))]
mod sys {
    use std::fs::File;
    use std::io::{self, Read};

    use crossterm::terminal;

    /// The terminal's modes as they were; they are put back when this is dropped.
    pub(crate) struct Raw {
        entered: bool,
    }

    impl Raw {
        /// Keys come one by one and are not shown.
        pub(crate) fn keys() -> io::Result<Self> {
            let entered = !terminal::is_raw_mode_enabled()?;
            if entered {
                terminal::enable_raw_mode()?;
            }
            Ok(Self { entered })
        }

        /// [`Raw::keys`]: a terminal here already sends and acts on the sequences.
        pub(crate) fn session() -> io::Result<Self> {
            Self::keys()
        }
    }

    impl Drop for Raw {
        fn drop(&mut self) {
            if self.entered {
                // Nothing is left to do about a terminal that does not take its old mode.
                let _ = terminal::disable_raw_mode();
            }
        }
    }

    /// The terminal's keys as it sends them.
    pub(crate) struct Keyboard(Box<dyn Read + Send>);

    impl Keyboard {
        /// The process's terminal, whatever its input is.
        pub(crate) fn device() -> io::Result<Self> {
            Ok(Self(Box::new(File::open("/dev/tty")?)))
        }

        /// The input of a process whose input is its terminal.
        pub(crate) fn input() -> io::Result<Self> {
            Ok(Self(Box::new(io::stdin())))
        }

        /// The next keys, waiting for one; empty when there are no more.
        pub(crate) fn read(&mut self) -> io::Result<Vec<u8>> {
            let mut typed = [0; 4096];
            let read = self.0.read(&mut typed)?;
            Ok(typed[..read].to_vec())
        }
    }

    /// The terminal's screen, whatever the process's output is.
    pub(crate) struct Screen(File);

    impl Screen {
        pub(crate) fn device() -> io::Result<Self> {
            Ok(Self(File::options().write(true).open("/dev/tty")?))
        }
    }

    impl io::Write for Screen {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            self.0.write(data)
        }

        fn flush(&mut self) -> io::Result<()> {
            self.0.flush()
        }
    }
}

/// The console's columns and rows.
pub(crate) fn size() -> Option<(u16, u16)> {
    crossterm::terminal::size()
        .ok()
        .filter(|&(columns, rows)| columns > 0 && rows > 0)
}

/// What a machine prints, as a console or a pipe takes it.
pub(crate) struct Output {
    /// The start of a character, on a console that takes text only.
    held: Option<Vec<u8>>,
}

impl Output {
    pub(crate) fn new(console: bool) -> Self {
        Self {
            held: (console && cfg!(windows)).then(Vec::new),
        }
    }

    pub(crate) fn print(&mut self, out: &mut dyn Write, data: &[u8]) -> io::Result<()> {
        match &mut self.held {
            Some(held) => out.write_all(whole(held, data).as_bytes())?,
            None => out.write_all(data)?,
        }
        out.flush()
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
