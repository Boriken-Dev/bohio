//! A phone in the test's own process: adb's server, and scrcpy's behind it. What crosses is written and compared as bytes.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

pub const WAIT: Duration = Duration::from_secs(10);
pub const SERIAL: &str = "R5CX";
/// Three pixels wide and two high, and what it is after it was turned.
pub const SCREEN: (u32, u32) = (3, 2);

/// What a phone is like.
#[derive(Clone, Default)]
pub struct Manner {
    /// What adb says instead of giving the phone.
    pub refuses: Option<&'static str>,
    /// It has no `shell,v2`.
    pub is_old: bool,
    /// The version of scrcpy's server, `4.0` when empty.
    pub version: &'static str,
    /// It has no sound to give.
    pub is_mute: bool,
    /// What adb's server says of its phones, one list after the other.
    pub lists: Vec<&'static str>,
}

#[derive(Default)]
struct Running {
    options: String,
    taken: usize,
}

#[derive(Default)]
pub struct Seen {
    /// Every service that was asked for.
    pub services: Vec<String>,
    /// What scrcpy's server was sent, by what it was started for.
    pub control: HashMap<&'static str, Vec<u8>>,
    /// What the shell was sent, without the packets of what is typed.
    pub shell: Vec<u8>,
    /// The bytes of the last file.
    pub file: Vec<u8>,
    running: HashMap<String, Running>,
    says: Option<TcpStream>,
    film: Option<TcpStream>,
}

pub struct Phone {
    pub port: u16,
    manner: Manner,
    seen: Mutex<Seen>,
    happened: Condvar,
}

impl Phone {
    pub fn new(manner: Manner) -> Arc<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let phone = Arc::new(Self {
            port: listener.local_addr().unwrap().port(),
            manner,
            seen: Mutex::default(),
            happened: Condvar::new(),
        });
        let shared = Arc::clone(&phone);
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let shared = Arc::clone(&shared);
                // One that hangs up is no fault of the phone's.
                thread::spawn(move || shared.serve(stream));
            }
        });
        phone
    }

    pub fn server(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }

    /// Waits until `ready` answers something.
    pub fn until<T>(&self, mut ready: impl FnMut(&mut Seen) -> Option<T>) -> T {
        let mut answer = None;
        let seen = self.seen.lock().unwrap();
        let (seen, _) = self
            .happened
            .wait_timeout_while(seen, WAIT, |seen| {
                answer = ready(seen);
                answer.is_none()
            })
            .unwrap();
        let services = seen.services.clone();
        drop(seen);
        answer.unwrap_or_else(|| panic!("it did not come; asked for were {services:#?}"))
    }

    fn with<T>(&self, act: impl FnOnce(&mut Seen) -> T) -> T {
        let answer = act(&mut self.seen.lock().unwrap());
        self.happened.notify_all();
        answer
    }

    /// Something is copied on the phone.
    pub fn copy(&self, text: &str) {
        let mut says = self.until(|seen| seen.says.as_ref().map(|says| says.try_clone().unwrap()));
        says.write_all(&clipboard(text)).unwrap();
    }

    /// The video goes on with these bytes.
    pub fn film(&self, bytes: &[u8]) {
        let mut film = self.until(|seen| seen.film.as_ref().map(|film| film.try_clone().unwrap()));
        film.write_all(bytes).unwrap();
    }

    /// The phone is unplugged.
    pub fn leave(&self) {
        let says = self.until(|seen| seen.says.take());
        says.shutdown(Shutdown::Both).unwrap();
    }

    fn serve(&self, mut stream: TcpStream) -> std::io::Result<()> {
        loop {
            let mut digits = [0; 4];
            stream.read_exact(&mut digits)?;
            let length = usize::from_str_radix(std::str::from_utf8(&digits).unwrap(), 16).unwrap();
            let mut service = vec![0; length];
            stream.read_exact(&mut service)?;
            let service = String::from_utf8(service).unwrap();
            self.with(|seen| seen.services.push(service.clone()));
            if service.starts_with("host:devices") || service.starts_with("host:track") {
                stream.write_all(b"OKAY")?;
                for list in &self.manner.lists {
                    write!(stream, "{:04x}{list}", list.len())?;
                }
                if service.starts_with("host:track") {
                    let _ = stream.read(&mut [0]);
                    self.with(|seen| seen.services.push("nobody tracks".to_owned()));
                }
                return Ok(());
            }
            if service.starts_with("host:transport") {
                if let Some(words) = self.manner.refuses {
                    return fail(&mut stream, words);
                }
                stream.write_all(b"OKAY")?;
                continue;
            }
            return self.service(stream, &service);
        }
    }

    fn service(&self, mut stream: TcpStream, service: &str) -> std::io::Result<()> {
        if let Some(id) = service.strip_prefix("localabstract:scrcpy_") {
            let role = self.with(|seen| {
                let running = seen.running.get_mut(id)?;
                running.taken += 1;
                let first = running.taken == 1;
                let kind = kind(&running.options);
                Some((first, kind))
            });
            let Some((first, kind)) = role else {
                return fail(&mut stream, "closed");
            };
            stream.write_all(b"OKAY")?;
            if first {
                let mut name = b"Pixel".to_vec();
                name.resize(64, 0);
                stream.write_all(&name)?;
            }
            return match (kind, first) {
                ("video", true) => self.video(stream),
                ("audio", true) => self.audio(stream),
                _ => self.control(stream, kind),
            };
        }
        if service.starts_with("shell,v2") && self.manner.is_old {
            return fail(&mut stream, "unknown service");
        }
        stream.write_all(b"OKAY")?;
        if service.starts_with("shell,v2") {
            self.shell(stream)
        } else if service.starts_with("shell:") {
            std::io::copy(&mut stream.try_clone()?, &mut stream).map(drop)
        } else if service == "sync:" {
            self.sync(stream)
        } else if service.starts_with("exec:dumpsys") {
            let (width, height) = SCREEN;
            writeln!(stream, "    init=2x3 320dpi cur={width}x{height} app=1x1")
        } else if service.starts_with("exec:screencap") {
            let mut picture = Vec::new();
            for number in [SCREEN.0, SCREEN.1, 1, 0] {
                picture.extend(number.to_le_bytes());
            }
            picture.extend(1..=24_u8);
            stream.write_all(&picture)
        } else if service.starts_with("exec:CLASSPATH=") {
            self.scrcpy(stream, service)
        } else {
            Ok(())
        }
    }

    fn scrcpy(&self, mut stream: TcpStream, service: &str) -> std::io::Result<()> {
        let own = if self.manner.version.is_empty() {
            "4.0"
        } else {
            self.manner.version
        };
        let (_, options) = service.split_once("com.genymobile.scrcpy.Server ").unwrap();
        let (version, options) = options.split_once(' ').unwrap();
        if version != own {
            return writeln!(
                stream,
                "[server] ERROR: The server version ({own}) does not match the client ({version})"
            );
        }
        let id = options.split_once("scid=").unwrap().1[..8].to_owned();
        self.with(|seen| {
            let running = Running {
                options: options.to_owned(),
                taken: 0,
            };
            seen.running.insert(id.clone(), running);
        });
        let _ = std::io::copy(&mut stream, &mut std::io::sink());
        self.with(|seen| seen.running.remove(&id));
        Ok(())
    }

    /// Whether a server runs for `kind`.
    pub fn runs(seen: &Seen, wanted: &str) -> bool {
        seen.running
            .values()
            .any(|running| kind(&running.options) == wanted)
    }

    fn video(&self, mut stream: TcpStream) -> std::io::Result<()> {
        stream.write_all(b"h264")?;
        stream.write_all(&size(1080, 2340))?;
        stream.write_all(&packet(1 << 62, &[0, 0, 1, 0x67]))?;
        stream.write_all(&packet((1 << 61) | 1000, &[0, 0, 1, 0x65]))?;
        self.with(|seen| seen.film = Some(stream));
        Ok(())
    }

    fn audio(&self, mut stream: TcpStream) -> std::io::Result<()> {
        if self.manner.is_mute {
            return stream.write_all(&[0; 4]);
        }
        stream.write_all(b"\0raw")?;
        stream.write_all(&packet(500, &[1; 8]))?;
        stream.write_all(&packet(541, &[2; 4]))?;
        let _ = stream.read(&mut [0]);
        Ok(())
    }

    fn control(&self, mut stream: TcpStream, kind: &'static str) -> std::io::Result<()> {
        if kind == "session" {
            let says = stream.try_clone()?;
            self.with(|seen| seen.says = Some(says));
        }
        let mut piece = [0; 1024];
        loop {
            let count = stream.read(&mut piece)?;
            if count == 0 {
                return Ok(());
            }
            self.with(|seen| {
                let all = seen.control.entry(kind).or_default();
                all.extend(&piece[..count]);
            });
            if kind == "copied" && piece[..count] == [8, 0] {
                stream.write_all(&clipboard("from before"))?;
            }
        }
    }

    fn sync(&self, mut stream: TcpStream) -> std::io::Result<()> {
        let mut file = Vec::new();
        loop {
            let mut head = [0; 8];
            stream.read_exact(&mut head)?;
            let length = u32::from_le_bytes(head[4..].try_into().unwrap()) as usize;
            if &head[..4] == b"DONE" {
                self.with(|seen| seen.file = file);
                return stream.write_all(b"OKAY\0\0\0\0");
            }
            let mut body = vec![0; length];
            stream.read_exact(&mut body)?;
            if &head[..4] == b"DATA" {
                file.extend(body);
            }
        }
    }

    /// Says back what is typed, and ends with 3 at an `x`.
    fn shell(&self, mut stream: TcpStream) -> std::io::Result<()> {
        loop {
            let mut head = [0; 5];
            stream.read_exact(&mut head)?;
            let length = u32::from_le_bytes(head[1..].try_into().unwrap()) as usize;
            let mut body = vec![0; length];
            stream.read_exact(&mut body)?;
            if head[0] != 0 {
                self.with(|seen| {
                    seen.shell.extend(head);
                    seen.shell.extend(&body);
                });
                continue;
            }
            head[0] = 1;
            stream.write_all(&head)?;
            stream.write_all(&body)?;
            if body == b"x" {
                return stream.write_all(&[3, 1, 0, 0, 0, 3]);
            }
        }
    }
}

fn kind(options: &str) -> &'static str {
    let has = |option: &str| options.split(' ').any(|each| each == option);
    if has("video=true") {
        "video"
    } else if has("audio=true") {
        "audio"
    } else if has("clipboard_autosync=true") {
        "session"
    } else {
        "copied"
    }
}

fn fail(stream: &mut TcpStream, words: &str) -> std::io::Result<()> {
    write!(stream, "FAIL{:04x}{words}", words.len())
}

fn clipboard(text: &str) -> Vec<u8> {
    let mut message = vec![0];
    message.extend((text.len() as u32).to_be_bytes());
    message.extend(text.as_bytes());
    message
}

pub fn size(width: u32, height: u32) -> Vec<u8> {
    let mut head = vec![0x80, 0, 0, 0];
    head.extend(width.to_be_bytes());
    head.extend(height.to_be_bytes());
    head
}

pub fn packet(head: u64, data: &[u8]) -> Vec<u8> {
    let mut packet = head.to_be_bytes().to_vec();
    packet.extend((data.len() as u32).to_be_bytes());
    packet.extend(data);
    packet
}
