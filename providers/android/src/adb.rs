//! adb's own protocol: one server on this machine talks to the phones, and every request is a connection to it.
//!
//! A request is its length in four hexadecimal digits and its words. The answer is `OKAY`, or `FAIL` with words. After
//! `host:transport:SERIAL` the same connection is the phone's, and the next request goes to it.

use std::io::{ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use bohio_api::guatiao::library::ProviderError;
use bohio_api::unavailable;

/// The longest answer in words that is read.
const WORDS: usize = 4096;

/// The most bytes in one piece of a file (`SYNC_DATA_MAX`).
const PIECE: usize = 64 * 1024;

/// Which phone, and the adb it is reached with.
#[derive(Debug, Clone)]
pub(crate) struct Phone {
    /// What `adb -s` takes; empty for the only one there is.
    pub(crate) serial: String,
    /// The adb program, when it is named.
    pub(crate) adb: Option<String>,
    /// Where its server listens.
    pub(crate) server: String,
    /// How long one request may take.
    pub(crate) limit: Duration,
}

/// Why a request came to nothing.
#[derive(Debug)]
pub(crate) enum Fault {
    /// The phone cannot be reached.
    Phone(ProviderError),
    /// It has no such service, or nothing listens there.
    Service(String),
}

impl From<Fault> for ProviderError {
    fn from(fault: Fault) -> Self {
        match fault {
            Fault::Phone(error) => error,
            Fault::Service(words) => unavailable(&format!("the phone refused: {words}")),
        }
    }
}

impl Phone {
    /// The phone as a person reads it.
    pub(crate) fn name(&self) -> &str {
        if self.serial.is_empty() {
            "the phone"
        } else {
            &self.serial
        }
    }

    fn broke(&self, why: &std::io::Error) -> Fault {
        let words = match why.kind() {
            ErrorKind::TimedOut | ErrorKind::WouldBlock => "adb gave no answer in time".to_owned(),
            ErrorKind::UnexpectedEof => "adb hung up".to_owned(),
            _ => why.to_string(),
        };
        Fault::Phone(unavailable(&format!("{}: {words}", self.name())))
    }

    /// Asks adb's server itself for `service`.
    pub(crate) fn host(&self, service: &str) -> Result<TcpStream, ProviderError> {
        let mut stream = self.connect()?;
        match ask(&mut stream, service).map_err(|why| self.broke(&why))? {
            Some(words) => Err(unavailable(&format!("adb's server refused: {words}"))),
            None => Ok(stream),
        }
    }

    /// Opens `service` of the phone. What is read and written then is the service's own, with no time limit.
    pub(crate) fn open(&self, service: &str) -> Result<TcpStream, Fault> {
        let mut stream = self.connect().map_err(Fault::Phone)?;
        let transport = if self.serial.is_empty() {
            "host:transport-any".to_owned()
        } else {
            format!("host:transport:{}", self.serial)
        };
        if let Some(words) = ask(&mut stream, &transport).map_err(|why| self.broke(&why))? {
            return Err(Fault::Phone(unavailable(&format!(
                "{}: {}",
                self.name(),
                advice(&words)
            ))));
        }
        match ask(&mut stream, service).map_err(|why| self.broke(&why))? {
            Some(words) => Err(Fault::Service(words)),
            None => {
                stream
                    .set_read_timeout(None)
                    .map_err(|why| self.broke(&why))?;
                Ok(stream)
            }
        }
    }

    /// Runs `command` in the phone's shell and answers all it printed, no more than `most` bytes.
    pub(crate) fn run(&self, command: &str, most: u64) -> Result<Vec<u8>, Fault> {
        let stream = self.open(&format!("exec:{command}"))?;
        let end = Instant::now() + self.limit;
        let mut printed = Vec::new();
        let mut piece = vec![0; PIECE];
        let mut reader = &stream;
        while printed.len() as u64 <= most {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(self.broke(&ErrorKind::TimedOut.into()));
            }
            let read = stream
                .set_read_timeout(Some(left))
                .and_then(|()| reader.read(&mut piece));
            match read {
                Ok(0) => return Ok(printed),
                Ok(count) => printed.extend_from_slice(&piece[..count]),
                Err(why) if why.kind() == ErrorKind::Interrupted => {}
                Err(why) => return Err(self.broke(&why)),
            }
        }
        Err(Fault::Phone(unavailable(&format!(
            "{}: `{command}` printed more than was expected",
            self.name()
        ))))
    }

    /// Writes `data` to `path` on the phone, readable by everybody there.
    pub(crate) fn push(&self, data: &[u8], path: &str) -> Result<(), Fault> {
        let mut stream = self.open("sync:")?;
        let put = |stream: &mut TcpStream| {
            stream.set_read_timeout(Some(self.limit))?;
            let to = format!("{path},33188");
            stream.write_all(&sync(b"SEND", to.len(), to.as_bytes()))?;
            for piece in data.chunks(PIECE) {
                stream.write_all(&sync(b"DATA", piece.len(), piece))?;
            }
            // The number is the time the file is from.
            stream.write_all(&sync(b"DONE", 0, &[]))?;
            let mut head = [0; 8];
            stream.read_exact(&mut head)?;
            let [a, b, c, d, length @ ..] = head;
            if [a, b, c, d] == *b"OKAY" {
                return Ok(None);
            }
            let length = u32::from_le_bytes(length) as usize;
            words(stream, length).map(Some)
        };
        match put(&mut stream).map_err(|why| self.broke(&why))? {
            Some(words) => Err(Fault::Service(words)),
            None => Ok(()),
        }
    }

    /// A connection to adb's server, which is started when it is not there.
    fn connect(&self) -> Result<TcpStream, ProviderError> {
        let first = match self.reach() {
            Ok(stream) => return Ok(stream),
            Err(why) => why,
        };
        if first.kind() != ErrorKind::ConnectionRefused {
            return Err(unavailable(&format!(
                "adb's server at {}: {first}",
                self.server
            )));
        }
        self.start()?;
        self.reach().map_err(|why| {
            unavailable(&format!(
                "adb's server was started and does not answer at {}: {why}",
                self.server
            ))
        })
    }

    fn reach(&self) -> std::io::Result<TcpStream> {
        let mut last = std::io::Error::new(ErrorKind::NotFound, "it has no address");
        for place in self.server.as_str().to_socket_addrs()? {
            match TcpStream::connect_timeout(&place, self.limit) {
                Ok(stream) => {
                    stream.set_nodelay(true)?;
                    stream.set_read_timeout(Some(self.limit))?;
                    stream.set_write_timeout(Some(self.limit))?;
                    return Ok(stream);
                }
                Err(why) => last = why,
            }
        }
        Err(last)
    }

    fn start(&self) -> Result<(), ProviderError> {
        let programs = match &self.adb {
            Some(named) => vec![PathBuf::from(named)],
            None => programs(),
        };
        for program in &programs {
            let mut command = Command::new(program);
            // Its server keeps what it was given open, so it is given nothing.
            command
                .arg("start-server")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                command.creation_flags(CREATE_NO_WINDOW);
            }
            let mut child = match command.spawn() {
                Ok(child) => child,
                Err(why) if why.kind() == ErrorKind::NotFound => continue,
                Err(why) => return Err(unavailable(&format!("{}: {why}", program.display()))),
            };
            let end = Instant::now() + self.limit;
            loop {
                match child.try_wait() {
                    Ok(Some(status)) if status.success() => return Ok(()),
                    Ok(Some(status)) => {
                        return Err(unavailable(&format!(
                            "`{} start-server` ended with {status}",
                            program.display()
                        )));
                    }
                    Ok(None) if Instant::now() < end => {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    Ok(None) | Err(_) => {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(unavailable("adb did not start its server in time"));
                    }
                }
            }
        }
        Err(unavailable(&match &self.adb {
            Some(named) => format!("there is no program {named}: name the adb of this machine"),
            None => "adb is not installed on this machine, or not where it is looked for: name it with `adb`".to_owned(),
        }))
    }
}

/// Where adb is looked for: on the search path, and where Android's tools are put.
fn programs() -> Vec<PathBuf> {
    let mut all = vec![PathBuf::from("adb")];
    all.extend(tools().into_iter().map(|folder| folder.join("adb")));
    all
}

/// The folders Android's tools are put in.
pub(crate) fn tools() -> Vec<PathBuf> {
    let folder = |name: &str, below: &str| {
        std::env::var_os(name)
            .filter(|value| !value.is_empty())
            .map(|value| PathBuf::from(value).join(below))
    };
    [
        folder("ANDROID_HOME", "platform-tools"),
        folder("ANDROID_SDK_ROOT", "platform-tools"),
        folder("LOCALAPPDATA", "Android/Sdk/platform-tools"),
        folder("HOME", "Library/Android/sdk/platform-tools"),
        folder("HOME", "Android/Sdk/platform-tools"),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// Asks, and answers the words of a refusal.
fn ask(stream: &mut TcpStream, request: &str) -> std::io::Result<Option<String>> {
    if request.len() > 0xffff {
        return Err(std::io::Error::new(
            ErrorKind::InvalidInput,
            "the request is too long for adb",
        ));
    }
    stream.write_all(format!("{:04x}{request}", request.len()).as_bytes())?;
    let mut answer = [0; 4];
    stream.read_exact(&mut answer)?;
    match &answer {
        b"OKAY" => Ok(None),
        b"FAIL" => {
            let mut digits = [0; 4];
            stream.read_exact(&mut digits)?;
            let length = std::str::from_utf8(&digits)
                .ok()
                .and_then(|digits| usize::from_str_radix(digits, 16).ok())
                .unwrap_or(0);
            words(stream, length).map(Some)
        }
        _ => Err(std::io::Error::new(
            ErrorKind::InvalidData,
            "what listens there is not adb",
        )),
    }
}

/// Reads `length` bytes of words, or as many as are kept.
fn words(stream: &mut TcpStream, length: usize) -> std::io::Result<String> {
    let mut read = vec![0; length.min(WORDS)];
    stream.read_exact(&mut read)?;
    Ok(String::from_utf8_lossy(&read).trim().to_owned())
}

/// A message of the file service: a name, a number with the low byte first, and what follows.
fn sync(name: &[u8; 4], number: usize, body: &[u8]) -> Vec<u8> {
    let mut message = Vec::with_capacity(8 + body.len());
    message.extend_from_slice(name);
    message.extend_from_slice(&u32::try_from(number).unwrap_or(u32::MAX).to_le_bytes());
    message.extend_from_slice(body);
    message
}

/// adb's words for a phone that cannot be used, with what helps.
fn advice(words: &str) -> String {
    let first = words.lines().next().unwrap_or_default();
    if words.contains("unauthorized") {
        "it does not trust this machine yet: unlock it and allow USB debugging when it asks"
            .to_owned()
    } else if words.contains("offline") {
        "it is there and does not answer: unplug it and plug it in, or turn wireless debugging off and on"
            .to_owned()
    } else if words.contains("more than one") {
        "there is more than one phone: name the serial of the one that is meant".to_owned()
    } else if words.contains("no devices") {
        "no phone is attached".to_owned()
    } else {
        first.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_message_has_its_number_with_the_low_byte_first() {
        assert_eq!(sync(b"DATA", 0x0102, b"x"), *b"DATA\x02\x01\0\0x");
    }

    #[test]
    fn what_to_do_about_a_phone_is_said() {
        assert!(advice("device unauthorized.\nThis adb server's keys").contains("unlock it"));
        assert!(advice("device offline").contains("does not answer"));
        assert!(advice("more than one device/emulator").contains("serial"));
        assert_eq!(advice("device 'x' not found"), "device 'x' not found");
    }
}
