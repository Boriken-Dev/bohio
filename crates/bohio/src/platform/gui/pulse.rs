//! What a Linux computer plays: the monitor of the default output, over PulseAudio's protocol, which PipeWire serves too.
//! Never a microphone.

#![forbid(unsafe_code)]

use std::ffi::CString;
use std::io::{BufReader, ErrorKind, Read};
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use bohio_api::{SoundSession, SoundWanted};
use bohio_x11::{GuiError, Speaker};
use guatiao::library::Object;
use pulseaudio::protocol::{self, Command, ProtocolError};

use super::heard::{CHANNELS, FRAME, Heard, Listener, RATE};

/// How long the server may take to answer.
const ANSWER: Duration = Duration::from_secs(1);
/// The bytes of a login's cookie. The server ends a connection that says another number, even where it asks for none.
const COOKIE: usize = 256;
/// How long one read waits, and so how long an end takes.
const TICK: Duration = Duration::from_millis(50);
/// How often it looks whether the sound goes to another output, or whether there is a server again.
const LOOK: Duration = Duration::from_secs(1);
/// The bytes of a piece: a hundredth of a second.
const PIECE: u32 = RATE / 100 * FRAME as u32;
/// The most bytes of one message; the server sends pieces.
const MESSAGE: usize = 1024 * 1024;
/// The bytes of a message's header, which begins with its length and its channel.
const HEADER: usize = 20;
/// The number of the question what the default output is.
const WHICH: u32 = 7;

type Result<T> = std::result::Result<T, ProtocolError>;

/// The messages in what was read so far. A read may end anywhere in one.
#[derive(Default)]
struct Messages {
    bytes: Vec<u8>,
}

impl Messages {
    /// The next whole message: its channel, `u32::MAX` for a command, and its bytes with the header.
    fn next(&mut self) -> Result<Option<(u32, Vec<u8>)>> {
        if self.bytes.len() < HEADER {
            return Ok(None);
        }
        let head = protocol::read_descriptor(&mut &self.bytes[..HEADER])?;
        let length = head.length as usize;
        if length > MESSAGE {
            return Err(ProtocolError::Invalid("a message is too long".to_owned()));
        }
        if self.bytes.len() < HEADER + length {
            return Ok(None);
        }
        let rest = self.bytes.split_off(HEADER + length);
        Ok(Some((
            head.channel,
            std::mem::replace(&mut self.bytes, rest),
        )))
    }
}

/// A connection to the sound server.
struct Server {
    socket: BufReader<UnixStream>,
    version: u16,
}

impl Server {
    fn connect() -> Result<Self> {
        let gone = || std::io::Error::new(ErrorKind::NotFound, "no sound server runs here");
        let path = pulseaudio::socket_path_from_env().ok_or_else(gone)?;
        let socket = UnixStream::connect(path)?;
        socket.set_read_timeout(Some(ANSWER))?;
        socket.set_write_timeout(Some(ANSWER))?;
        let mut server = Self {
            socket: BufReader::new(socket),
            version: protocol::MAX_VERSION,
        };
        let cookie = pulseaudio::cookie_path_from_env().and_then(|path| std::fs::read(path).ok());
        let mut cookie = cookie.unwrap_or_default();
        cookie.resize(COOKIE, 0);
        let hello = Command::Auth(protocol::AuthParams {
            version: protocol::MAX_VERSION,
            supports_shm: false,
            supports_memfd: false,
            cookie,
        });
        let answer: protocol::AuthReply = server.ask(0, &hello)?;
        server.version = protocol::MAX_VERSION.min(answer.version);
        let mut props = protocol::Props::new();
        props.set(protocol::Prop::ApplicationName, c"bohio");
        let _: protocol::SetClientNameReply = server.ask(1, &Command::SetClientName(props))?;
        Ok(server)
    }

    fn tell(&mut self, number: u32, command: &Command) -> Result<()> {
        protocol::write_command_message(self.socket.get_mut(), number, command, self.version)
    }

    fn ask<T: protocol::CommandReply>(&mut self, number: u32, command: &Command) -> Result<T> {
        self.tell(number, command)?;
        Ok(protocol::read_reply_message(&mut self.socket, self.version)?.1)
    }

    fn output(&mut self) -> Result<Option<CString>> {
        let info: protocol::ServerInfo = self.ask(WHICH, &Command::GetServerInfo)?;
        Ok(info.default_sink_name)
    }
}

/// The capture of one output.
struct Tap {
    server: Server,
    output: Option<CString>,
    channel: u32,
    messages: Messages,
    asked: Instant,
}

impl Tap {
    fn open() -> Result<Self> {
        let mut server = Server::connect()?;
        let output = server.output()?;
        let wanted = protocol::RecordStreamParams {
            sample_spec: protocol::SampleSpec {
                format: protocol::SampleFormat::S16Le,
                channels: u8::try_from(CHANNELS).unwrap_or(2),
                sample_rate: RATE,
            },
            channel_map: protocol::ChannelMap::stereo(),
            source_name: Some(c"@DEFAULT_MONITOR@".to_owned()),
            buffer_attr: protocol::stream::BufferAttr {
                fragment_size: PIECE,
                ..Default::default()
            },
            flags: protocol::stream::StreamFlags {
                adjust_latency: true,
                ..Default::default()
            },
            ..Default::default()
        };
        let made: protocol::CreateRecordStreamReply =
            server.ask(2, &Command::CreateRecordStream(wanted))?;
        server.socket.get_ref().set_read_timeout(Some(TICK))?;
        // What came right behind the last answer belongs to the messages.
        let messages = Messages {
            bytes: server.socket.buffer().to_vec(),
        };
        let read = messages.bytes.len();
        std::io::BufRead::consume(&mut server.socket, read);
        Ok(Self {
            server,
            output,
            channel: made.channel,
            messages,
            asked: Instant::now(),
        })
    }

    /// Gives `heard` what comes within a tick; `false` once the sound goes to another output.
    fn fetch(&mut self, heard: &Heard) -> Result<bool> {
        if self.asked.elapsed() >= LOOK {
            self.asked = Instant::now();
            self.server.tell(WHICH, &Command::GetServerInfo)?;
        }
        let mut piece = [0; 16 * 1024];
        match self.server.socket.get_mut().read(&mut piece) {
            Ok(0) => return Err(ProtocolError::Io(ErrorKind::UnexpectedEof.into())),
            Ok(read) => self.messages.bytes.extend_from_slice(&piece[..read]),
            Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) => return Err(error.into()),
        }
        while let Some((channel, message)) = self.messages.next()? {
            if channel == self.channel {
                let data = &message[HEADER..];
                let frames = data.len() / FRAME;
                heard.give(frames as u64, data[..frames * FRAME].to_vec());
            } else if channel == u32::MAX && !self.stays(&message) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Whether a command from the server leaves the capture where it is.
    fn stays(&self, message: &[u8]) -> bool {
        let version = self.server.version;
        let answer = protocol::read_reply_message::<protocol::ServerInfo>(&mut &*message, version);
        if let Ok((WHICH, info)) = answer {
            return info.default_sink_name == self.output;
        }
        let command = Command::read_tag_prefixed(&mut &message[HEADER..], version);
        !matches!(command, Ok((_, Command::RecordStreamKilled(_))))
    }
}

/// Fetches until `stop`, from whatever output the sound goes to.
fn run(first: Tap, heard: &Heard, stop: &AtomicBool) {
    let mut tap = Some(first);
    let mut tried = Instant::now();
    while !stop.load(Ordering::Acquire) {
        if let Some(open) = &mut tap {
            if !open.fetch(heard).unwrap_or(false) {
                tap = None;
            }
        } else if tried.elapsed() >= LOOK {
            tried = Instant::now();
            tap = Tap::open().ok();
        } else {
            thread::sleep(TICK);
        }
    }
}

/// The thread that captures, ended and joined when dropped.
struct Capture {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The sound of the session this process runs in.
#[derive(Debug)]
pub(crate) struct Pulse;

impl Speaker for Pulse {
    fn is_there(&self) -> bool {
        Server::connect().is_ok_and(|mut server| matches!(server.output(), Ok(Some(_))))
    }

    fn listen(&self, _: SoundWanted) -> std::result::Result<Object<dyn SoundSession>, GuiError> {
        // Every listener plays plain samples, whatever else it named.
        let failed = |error: &dyn std::fmt::Display| {
            GuiError::unavailable(format!("the sound cannot be captured: {error}"))
        };
        let tap = Tap::open().map_err(|error| failed(&error))?;
        let heard = Arc::new(Heard::new());
        let stop = Arc::new(AtomicBool::new(false));
        let thread = thread::Builder::new()
            .name("bohio-sound".to_owned())
            .spawn({
                let (heard, stop) = (Arc::clone(&heard), Arc::clone(&stop));
                move || run(tap, &heard, &stop)
            })
            .map_err(|error| failed(&error))?;
        Ok(Listener {
            heard,
            _capture: Capture {
                stop,
                thread: Some(thread),
            },
        }
        .into_object())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(channel: u32, data: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::new();
        let head = protocol::Descriptor {
            length: u32::try_from(data.len()).unwrap(),
            channel,
            offset: 0,
            flags: protocol::DescriptorFlags::empty(),
        };
        protocol::write_descriptor(&mut bytes, &head).unwrap();
        bytes.extend(data);
        bytes
    }

    #[test]
    fn messages_are_whole_wherever_a_read_ends() {
        let sent = [
            message(3, b"sound"),
            message(u32::MAX, &[]),
            message(3, b"more"),
        ]
        .concat();
        for size in 1..sent.len() {
            let mut messages = Messages::default();
            let mut got = Vec::new();
            for read in sent.chunks(size) {
                messages.bytes.extend_from_slice(read);
                while let Some((channel, message)) = messages.next().unwrap() {
                    got.push((channel, message[HEADER..].to_vec()));
                }
            }
            let expected = [
                (3, b"sound".to_vec()),
                (u32::MAX, vec![]),
                (3, b"more".to_vec()),
            ];
            assert_eq!(got, expected, "in reads of {size}");
        }
        let mut bytes = message(3, b"");
        bytes[..4].fill(0xff);
        let mut messages = Messages { bytes };
        assert!(messages.next().is_err(), "a length nobody sends");
    }

    /// Listens to the monitor of the server the environment names; the program that runs the test plays to it.
    #[test]
    fn what_is_played_comes_back() {
        let Ok(wanted) = std::env::var("BOHIO_TEST_SOUND") else {
            println!(
                "SKIPPED: it needs BOHIO_TEST_SOUND=silence|tone and a sound server that plays that"
            );
            return;
        };
        Server::connect().map(drop).expect("the server lets it in");
        assert!(Pulse.is_there());
        let session = Pulse.listen(SoundWanted::default()).expect("it listens");
        // An output that is only pretended plays up to two seconds at once.
        let until = Instant::now() + Duration::from_secs(6);
        let (mut packets, mut frames) = (Vec::new(), 0);
        while frames < u64::from(RATE) && Instant::now() < until {
            let heard = session.read(100).expect("read");
            frames += heard
                .packets
                .iter()
                .map(|packet| packet.frames)
                .sum::<u64>();
            packets.extend(heard.packets);
        }
        assert!(frames >= u64::from(RATE), "{frames} frames came");
        let loud = packets
            .iter()
            .flat_map(|packet| packet.data.0.as_chunks().0)
            .any(|sample| i16::from_le_bytes(*sample).unsigned_abs() > 500);
        assert_eq!(loud, wanted == "tone");
    }
}
