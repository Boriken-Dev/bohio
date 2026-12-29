//! A shell on the phone, over adb's `shell,v2` service: packets of an id, a length with the low byte first, and bytes. A phone
//! before Android 7 has only `shell`, which is the bytes alone.

use std::collections::VecDeque;
use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use bohio_api::guatiao::library::ProviderError;
use bohio_api::model::{Ending, TerminalExit, TerminalOpen};
use bohio_api::{Terminal, unavailable, vocab};

use crate::adb::{Fault, Phone};
use crate::refuse;

const STDIN: u8 = 0;
const STDOUT: u8 = 1;
const STDERR: u8 = 2;
const EXIT: u8 = 3;
const SIZE: u8 = 5;

/// The most bytes in one packet: adb's own limit.
const PACKET: usize = 1024 * 1024;

/// The most bytes sent in one.
const TYPED: usize = 4096;

/// The longest one read waits, so that a terminal let go of is noticed.
const LOOK: Duration = Duration::from_millis(100);

/// The terminal's type when the request names none.
const TERM: &str = "xterm-256color";

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Arriving {
    stream: TcpStream,
    /// Read and not yet understood.
    raw: Vec<u8>,
    /// Printed and not yet taken.
    ready: VecDeque<u8>,
    exit: Option<i64>,
    ended: bool,
}

pub(crate) struct Shell {
    phone: String,
    /// Its bytes come in packets.
    packets: bool,
    arriving: Mutex<Arriving>,
    leaving: Mutex<TcpStream>,
    closed: AtomicBool,
}

impl Shell {
    pub(crate) fn open(phone: &Phone, request: &TerminalOpen) -> Result<Self, ProviderError> {
        let command = command(request)?;
        let term = request
            .env
            .iter()
            .find(|each| each.name == "TERM")
            .and_then(|each| each.value.as_deref())
            // It stands between commas and a colon.
            .filter(|term| !term.is_empty() && term.bytes().all(is_plain))
            .unwrap_or(TERM);
        let (stream, packets) = match phone.open(&format!("shell,v2,TERM={term},pty:{command}")) {
            Ok(stream) => (stream, true),
            Err(Fault::Service(_)) => (phone.open(&format!("shell:{command}"))?, false),
            Err(fault) => return Err(fault.into()),
        };
        let gone = |why: std::io::Error| unavailable(&format!("{}: {why}", phone.name()));
        let shell = Self {
            phone: phone.name().to_owned(),
            packets,
            leaving: Mutex::new(stream.try_clone().map_err(gone)?),
            arriving: Mutex::new(Arriving {
                stream,
                raw: Vec::new(),
                ready: VecDeque::new(),
                exit: None,
                ended: false,
            }),
            closed: AtomicBool::new(false),
        };
        if packets {
            shell.resize(request.cols, request.rows)?;
        }
        Ok(shell)
    }

    fn send(&self, bytes: &[u8]) -> Result<(), ProviderError> {
        if self.closed.load(Ordering::Acquire) {
            return Err(unavailable("the shell is over"));
        }
        let sent = lock(&self.leaving).write_all(bytes);
        sent.map_err(|why| {
            // A packet cut short would be taken for something else.
            self.close();
            unavailable(&format!("{}: {why}", self.phone))
        })
    }

    fn close(&self) {
        self.closed.store(true, Ordering::Release);
        let _ = lock(&self.leaving).shutdown(Shutdown::Both);
    }

    /// Reads once, waiting up to `left` and no longer than [`LOOK`].
    fn fill(&self, arriving: &mut Arriving, left: Duration) -> Result<(), ProviderError> {
        let mut read = [0; 16 * 1024];
        // A time of zero would wait for ever.
        let wait = left.clamp(Duration::from_millis(1), LOOK);
        let taken = arriving
            .stream
            .set_read_timeout(Some(wait))
            .and_then(|()| arriving.stream.read(&mut read));
        match taken {
            Ok(0) => arriving.ended = true,
            Ok(count) if self.packets => {
                arriving.raw.extend_from_slice(&read[..count]);
                if let Err(why) = arriving.understand() {
                    arriving.ended = true;
                    return Err(unavailable(&format!("{}: {why}", self.phone)));
                }
            }
            Ok(count) => arriving.ready.extend(&read[..count]),
            Err(why) => match why.kind() {
                ErrorKind::TimedOut | ErrorKind::WouldBlock | ErrorKind::Interrupted => {}
                _ => arriving.ended = true,
            },
        }
        Ok(())
    }
}

impl Arriving {
    fn understand(&mut self) -> Result<(), &'static str> {
        let mut at = 0;
        while let Some(&[id, a, b, c, d]) = self.raw[at..].first_chunk() {
            let length = u32::from_le_bytes([a, b, c, d]) as usize;
            if length > PACKET {
                return Err("adb sent something that is no shell");
            }
            let Some(body) = self.raw.get(at + 5..at + 5 + length) else {
                break;
            };
            match id {
                STDOUT | STDERR => self.ready.extend(body),
                EXIT => self.exit = body.first().map(|code| i64::from(*code)),
                _ => {}
            }
            at += 5 + length;
        }
        self.raw.drain(..at);
        Ok(())
    }
}

fn packet(id: u8, body: &[u8]) -> Vec<u8> {
    let mut packet = vec![id];
    packet.extend_from_slice(&u32::try_from(body.len()).unwrap_or(u32::MAX).to_le_bytes());
    packet.extend_from_slice(body);
    packet
}

fn is_plain(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"-_.+".contains(&byte)
}

/// `word` as the phone's shell takes it for one word.
fn quoted(word: &str) -> String {
    if !word.is_empty() && word.bytes().all(|byte| is_plain(byte) || byte == b'/') {
        word.to_owned()
    } else {
        format!("'{}'", word.replace('\'', "'\\''"))
    }
}

/// What the phone's shell is given: nothing for a shell to type in.
fn command(request: &TerminalOpen) -> Result<String, ProviderError> {
    let mut words = String::new();
    if let Some(folder) = &request.cwd {
        words = format!("cd {} && ", quoted(folder));
    }
    for each in request.env.iter().filter(|each| each.name != "TERM") {
        let name = &each.name;
        if name.is_empty()
            || name.starts_with(|first: char| first.is_ascii_digit())
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        {
            return Err(refuse("the phone's shell has no variable of that name"));
        }
        words += &match &each.value {
            Some(value) => format!("export {name}={}; ", quoted(value)),
            None => format!("unset {name}; "),
        };
    }
    let argv = match &request.program {
        None => &[][..],
        Some(program) if program.argv.is_empty() => match program.kind.as_deref() {
            None | Some("sh") => &[],
            Some(kind) => {
                return Err(ProviderError::unsupported(&format!(
                    "a phone has no {kind}"
                )));
            }
        },
        Some(program) => &program.argv,
    };
    if argv.is_empty() {
        if !words.is_empty() {
            words += "exec sh";
        }
    } else {
        let argv: Vec<String> = argv.iter().map(|word| quoted(word)).collect();
        words += &format!("exec {}", argv.join(" "));
    }
    if words.contains('\0') {
        return Err(refuse("a command has no zero byte"));
    }
    Ok(words)
}

impl Terminal for Shell {
    fn read(&self, dst: &mut [u8], wait_ms: u64) -> Result<i64, ProviderError> {
        if dst.is_empty() {
            return Ok(0);
        }
        let end = Instant::now().checked_add(Duration::from_millis(wait_ms));
        let mut arriving = lock(&self.arriving);
        loop {
            if !arriving.ready.is_empty() {
                let count = dst.len().min(arriving.ready.len());
                for (slot, byte) in dst.iter_mut().zip(arriving.ready.drain(..count)) {
                    *slot = byte;
                }
                return Ok(i64::try_from(count).unwrap_or(i64::MAX));
            }
            if arriving.ended || self.closed.load(Ordering::Acquire) {
                arriving.ended = true;
                return Ok(-1);
            }
            let left = end.map_or(LOOK, |end| end.saturating_duration_since(Instant::now()));
            self.fill(&mut arriving, left)?;
            if left.is_zero() && arriving.ready.is_empty() && !arriving.ended {
                return Ok(0);
            }
        }
    }

    fn write(&self, data: &[u8]) -> Result<u64, ProviderError> {
        if self.packets {
            for piece in data.chunks(TYPED) {
                self.send(&packet(STDIN, piece))?;
            }
        } else {
            self.send(data)?;
        }
        Ok(data.len() as u64)
    }

    fn resize(&self, cols: u16, rows: u16) -> Result<(), ProviderError> {
        if !self.packets {
            return Err(ProviderError::unsupported(
                "a phone as old as this one is not told the terminal's size",
            ));
        }
        self.send(&packet(SIZE, format!("{rows}x{cols},0x0\0").as_bytes()))
    }

    fn kill(&self) -> Result<TerminalExit, ProviderError> {
        self.close();
        Ok(TerminalExit::default())
    }

    fn exit(&self) -> Result<Option<TerminalExit>, ProviderError> {
        let arriving = lock(&self.arriving);
        Ok(arriving.exit.map(|code| TerminalExit {
            code: Some(code),
            signal: None,
        }))
    }

    fn ending(&self) -> Result<Option<Ending>, ProviderError> {
        let arriving = lock(&self.arriving);
        let lost = arriving.ended
            && self.packets
            && arriving.exit.is_none()
            && !self.closed.load(Ordering::Acquire);
        Ok(lost.then(|| Ending {
            why: vocab::ending::LOST.to_owned(),
            text: Some(format!("the connection to {} was lost", self.phone)),
        }))
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use bohio_api::model::{EnvVar, ProgramSpec};

    use super::*;

    #[test]
    fn a_word_stays_one_word() {
        assert_eq!(quoted("/system/bin/sh"), "/system/bin/sh");
        assert_eq!(quoted("it's $HOME"), "'it'\\''s $HOME'");
        assert_eq!(quoted(""), "''");
    }

    #[test]
    fn a_request_becomes_a_command() {
        let mut request = TerminalOpen::default();
        assert_eq!(command(&request).unwrap(), "");
        request.cwd = Some("/sdcard/My Files".to_owned());
        request.env = vec![EnvVar {
            name: "A".to_owned(),
            value: Some("b c".to_owned()),
        }];
        assert_eq!(
            command(&request).unwrap(),
            "cd '/sdcard/My Files' && export A='b c'; exec sh"
        );
        request.program = Some(ProgramSpec {
            argv: vec!["ls".to_owned(), "-l; reboot".to_owned()],
            ..ProgramSpec::default()
        });
        assert!(command(&request).unwrap().ends_with("exec ls '-l; reboot'"));
        request.env[0].name = "A;reboot".to_owned();
        assert!(command(&request).is_err());
    }
}
