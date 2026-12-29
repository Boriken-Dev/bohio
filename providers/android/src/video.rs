//! The screen as the video the phone's own encoder makes of it. Each one who watches has a server of their own, which is told
//! their codec.

use std::collections::VecDeque;
use std::io::{BufReader, Write};
use std::net::TcpStream;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use bohio_api::guatiao::Bytes;
use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::model::Ending;
use bohio_api::video::{VideoFormat, VideoPacket, VideoSeen, VideoSession, VideoWanted};
use bohio_api::{unavailable, vocab};

use crate::input::RESET_VIDEO;
use crate::lock;
use crate::screen::Common;
use crate::server::Server;
use crate::stream::{self, Next};

/// The codecs, by their names here and the server's.
const CODECS: [(&str, &str); 5] = [
    (vocab::video::H264, "h264"),
    (vocab::video::HEVC, "h265"),
    (vocab::video::AV1, "av1"),
    (vocab::video::VP8, "vp8"),
    (vocab::video::VP9, "vp9"),
];

/// The most that waits for somebody who is slow to ask.
const KEPT_BYTES: usize = 8 * 1024 * 1024;
const KEPT_PACKETS: usize = 240;

/// The most bytes one answer has, unless one packet alone has more.
const ANSWER: usize = 1024 * 1024;

/// How long a key that was asked for may take before it is asked for again.
const KEY_TAKES: Duration = Duration::from_secs(2);

/// How the video is made.
#[derive(Debug, Clone, Default)]
pub(crate) struct Quality {
    /// The longer side, at most.
    pub(crate) max_size: Option<u64>,
    /// Pictures a second, at most.
    pub(crate) max_fps: Option<u64>,
    /// Bits a second.
    pub(crate) bit_rate: Option<u64>,
}

impl Quality {
    fn options(&self) -> String {
        [
            ("max_size", self.max_size),
            ("max_fps", self.max_fps),
            ("video_bit_rate", self.bit_rate),
        ]
        .into_iter()
        .filter_map(|(name, value)| Some(format!(" {name}={}", value?)))
        .collect()
    }
}

/// What the server is told for the screen in `codec`.
pub(crate) fn options(codec: &str, quality: &Quality) -> String {
    format!(
        "video=true audio=false control=true clipboard_autosync=false power_on=false video_codec={codec}{}",
        quality.options()
    )
}

enum Item {
    Format(VideoFormat),
    Packet(VideoPacket),
}

#[derive(Default)]
struct Waiting {
    items: VecDeque<Item>,
    packets: usize,
    bytes: usize,
    dropped: u64,
    /// Everything up to the next key is left out.
    skipping: bool,
    ended: Option<Ending>,
    /// When a key was asked for that has not come.
    asked: Option<Instant>,
}

/// What one who watches was not given yet.
#[derive(Default)]
pub(crate) struct Roll {
    waiting: Mutex<Waiting>,
    happened: Condvar,
}

impl Waiting {
    fn put(&mut self, format: Option<VideoFormat>, packet: VideoPacket) {
        if packet.key {
            self.asked = None;
        }
        if self.packets >= KEPT_PACKETS || self.bytes + packet.data.0.len() > KEPT_BYTES {
            self.dropped += self.packets as u64;
            self.packets = 0;
            self.bytes = 0;
            let last = self
                .items
                .drain(..)
                .rfind(|item| matches!(item, Item::Format(_)));
            self.items.extend(last);
            self.skipping = true;
        }
        if let Some(format) = format {
            self.items.push_back(Item::Format(format));
        }
        if self.skipping && !packet.key {
            self.dropped += 1;
            return;
        }
        self.skipping = false;
        self.packets += 1;
        self.bytes += packet.data.0.len();
        self.items.push_back(Item::Packet(packet));
    }

    fn take(&mut self) -> VideoSeen {
        let mut seen = VideoSeen::default();
        let mut bytes = 0;
        // A format belongs before the packets of one answer.
        while let Some(item) = self.items.front() {
            let room = match item {
                Item::Format(_) => seen.packets.is_empty(),
                Item::Packet(packet) => {
                    seen.packets.is_empty() || bytes + packet.data.0.len() <= ANSWER
                }
            };
            if !room {
                break;
            }
            match self.items.pop_front() {
                Some(Item::Format(format)) => seen.format = Some(format),
                Some(Item::Packet(packet)) => {
                    bytes += packet.data.0.len();
                    self.packets -= 1;
                    self.bytes -= packet.data.0.len();
                    seen.packets.push(packet);
                }
                None => break,
            }
        }
        seen.dropped = std::mem::take(&mut self.dropped);
        if self.packets == 0 {
            seen.ended.clone_from(&self.ended);
        }
        seen
    }
}

impl Roll {
    fn put(&self, format: Option<VideoFormat>, packet: VideoPacket) {
        lock(&self.waiting).put(format, packet);
        self.happened.notify_all();
    }

    pub(crate) fn end(&self, ending: Ending) {
        lock(&self.waiting).ended.get_or_insert(ending);
        self.happened.notify_all();
    }

    pub(crate) fn is_over(&self) -> bool {
        lock(&self.waiting).ended.is_some()
    }

    /// The first format, once its first packet is there.
    fn first(&self, limit: Duration) -> Option<VideoFormat> {
        let (mut waiting, _) = self
            .happened
            .wait_timeout_while(lock(&self.waiting), limit, |waiting| {
                waiting.packets == 0 && waiting.ended.is_none()
            })
            .unwrap_or_else(PoisonError::into_inner);
        if waiting.packets == 0 {
            return None;
        }
        match waiting.items.pop_front() {
            Some(Item::Format(format)) => Some(format),
            _ => None,
        }
    }
}

/// Turns what the server sends into packets that a decoder takes.
struct Reel {
    codec: &'static str,
    size: (u32, u32),
    setup: Vec<u8>,
    format: Option<VideoFormat>,
    first_us: Option<u64>,
}

impl Reel {
    fn new(codec: &'static str) -> Self {
        Self {
            codec,
            size: (0, 0),
            setup: Vec::new(),
            format: None,
            first_us: None,
        }
    }

    /// Whether the setup is part of the stream.
    fn is_annexb(&self) -> bool {
        [vocab::video::H264, vocab::video::HEVC].contains(&self.codec)
    }

    fn next(&mut self, next: Next) -> Option<(Option<VideoFormat>, VideoPacket)> {
        let (at_us, key, data) = match next {
            Next::Size(width, height) => {
                self.size = (width, height);
                return None;
            }
            Next::Setup(setup) => {
                self.setup = setup;
                return None;
            }
            Next::Packet { at_us, key, data } => (at_us, key, data),
        };
        let first = *self.first_us.get_or_insert(at_us);
        let mut changed = None;
        let mut data = data;
        if key {
            let (width, height) = self.size;
            let mut format = VideoFormat::new(self.codec, width.into(), height.into());
            if self.is_annexb() {
                format.framing = Some(vocab::video::ANNEX_B.to_owned());
                // The encoder says it once, and decoding can begin at every key.
                data.splice(0..0, self.setup.iter().copied());
            } else if !self.setup.is_empty() {
                format.setup = Some(Bytes(self.setup.clone()));
            }
            if self.format.as_ref() != Some(&format) {
                self.format = Some(format.clone());
                changed = Some(format);
            }
        } else if self.format.is_none() {
            // Nothing can be made of it.
            return None;
        }
        let packet = VideoPacket {
            at_us: at_us.saturating_sub(first),
            key,
            data: Bytes(data),
        };
        Some((changed, packet))
    }
}

/// Somebody who watches, until they are let go of.
struct Film {
    roll: Arc<Roll>,
    format: VideoFormat,
    control: Mutex<TcpStream>,
    _server: Server,
}

pub(crate) fn watch(
    common: &Arc<Common>,
    quality: &Quality,
    wanted: &VideoWanted,
) -> Result<(Object<dyn VideoSession>, Arc<Roll>), ProviderError> {
    let mut last =
        ProviderError::unsupported("a phone has its video in H.264, HEVC, AV1, VP8 or VP9");
    let known = |name: &String| CODECS.iter().find(|(own, _)| own == name);
    for (codec, theirs) in wanted.codecs.iter().filter_map(known) {
        match Film::open(common, quality, codec, theirs) {
            Ok(film) => {
                let roll = Arc::clone(&film.roll);
                return Ok((film.into_object(), roll));
            }
            Err(why) => last = why,
        }
    }
    Err(last)
}

impl Film {
    fn open(
        common: &Arc<Common>,
        quality: &Quality,
        codec: &'static str,
        theirs: &str,
    ) -> Result<Self, ProviderError> {
        let (server, streams) =
            Server::start(&common.phone, &common.place, &options(theirs, quality), 2)?;
        let [picture, control] = <[TcpStream; 2]>::try_from(streams)
            .map_err(|_| unavailable("scrcpy's server gave no picture"))?;
        let roll = Arc::new(Roll::default());
        let (shared, told, printed) = (
            Arc::clone(common),
            Arc::clone(&roll),
            Arc::clone(&server.printed),
        );
        std::thread::Builder::new()
            .name("phone video".to_owned())
            .spawn(move || {
                let why = film(&shared, &told, codec, &mut BufReader::new(picture));
                told.end(shared.lost(printed.complaint().unwrap_or(why)));
            })
            .map_err(|why| unavailable(&why.to_string()))?;
        let Some(format) = roll.first(common.phone.limit) else {
            let why = lock(&roll.waiting).ended.clone().and_then(|end| end.text);
            return Err(unavailable(&why.unwrap_or_else(|| {
                format!("the phone sent no picture in {codec}")
            })));
        };
        Ok(Self {
            roll,
            format,
            control: Mutex::new(control),
            _server: server,
        })
    }
}

/// Reads the video until it ends, and says why it did.
fn film(
    common: &Common,
    roll: &Roll,
    codec: &'static str,
    picture: &mut BufReader<TcpStream>,
) -> String {
    let mut read = || {
        stream::name(picture)?;
        if stream::codec(picture)?.is_none() {
            return Ok(());
        }
        let mut reel = Reel::new(codec);
        loop {
            let next = stream::next(picture)?;
            if matches!(next, Next::Size(..)) {
                common.turned();
            }
            if let Some((format, packet)) = reel.next(next) {
                common.changed();
                roll.put(format, packet);
            }
        }
    };
    match read() {
        Ok(()) => format!("the phone has no encoder of {codec}"),
        Err(why) => std::io::Error::to_string(&why),
    }
}

impl Drop for Film {
    fn drop(&mut self) {
        self.roll.end(Ending {
            why: vocab::ending::CLOSED.to_owned(),
            text: None,
        });
    }
}

impl VideoSession for Film {
    fn format(&self) -> Result<VideoFormat, ProviderError> {
        Ok(self.format.clone())
    }

    fn read(&self, wait_ms: u64) -> Result<VideoSeen, ProviderError> {
        let (mut waiting, _) = self
            .roll
            .happened
            .wait_timeout_while(
                lock(&self.roll.waiting),
                Duration::from_millis(wait_ms),
                |waiting| waiting.packets == 0 && waiting.ended.is_none(),
            )
            .unwrap_or_else(PoisonError::into_inner);
        Ok(waiting.take())
    }

    fn want_key(&self) -> Result<(), ProviderError> {
        {
            let mut waiting = lock(&self.roll.waiting);
            if waiting.ended.is_some() {
                return Err(unavailable("the video is over"));
            }
            // The encoder begins anew for each one.
            if waiting
                .asked
                .is_some_and(|asked| asked.elapsed() < KEY_TAKES)
            {
                return Ok(());
            }
            waiting.asked = Some(Instant::now());
        }
        lock(&self.control)
            .write_all(&RESET_VIDEO)
            .map_err(|why| unavailable(&why.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(at_us: u64, key: bool, length: usize) -> VideoPacket {
        VideoPacket {
            at_us,
            key,
            data: Bytes(vec![0; length]),
        }
    }

    fn times(seen: &VideoSeen) -> Vec<u64> {
        seen.packets.iter().map(|packet| packet.at_us).collect()
    }

    #[test]
    fn one_who_is_slow_goes_on_at_a_key() {
        let mut waiting = Waiting::default();
        let format = VideoFormat::new("h264", 4, 2);
        waiting.put(Some(format.clone()), packet(0, true, 1));
        for at in 1..KEPT_PACKETS as u64 {
            waiting.put(None, packet(at, false, 1));
        }
        waiting.put(None, packet(900, false, 1));
        waiting.put(None, packet(901, false, 1));
        waiting.put(None, packet(902, true, 1));
        waiting.put(None, packet(903, false, 1));
        let seen = waiting.take();
        assert_eq!(times(&seen), [902, 903]);
        assert_eq!(seen.dropped, KEPT_PACKETS as u64 + 2);
        // It was not given yet, and is not lost with the packets.
        assert_eq!(seen.format, Some(format));
        assert_eq!((waiting.packets, waiting.bytes), (0, 0));
    }

    #[test]
    fn packets_of_two_sizes_are_two_answers() {
        let mut waiting = Waiting::default();
        waiting.put(None, packet(1, false, 1));
        waiting.put(Some(VideoFormat::new("h264", 2, 4)), packet(2, true, 1));
        waiting.ended = Some(Ending::default());
        let first = waiting.take();
        assert_eq!(
            (times(&first), first.format, first.ended),
            (vec![1], None, None)
        );
        let second = waiting.take();
        assert_eq!(times(&second), [2]);
        assert_eq!(second.format.unwrap().width, 2);
        assert!(second.ended.is_some());
    }

    #[test]
    fn every_key_carries_what_sets_the_decoder_up() {
        let mut reel = Reel::new(vocab::video::H264);
        let next = |at_us, key| Next::Packet {
            at_us,
            key,
            data: vec![9],
        };
        assert!(reel.next(Next::Size(4, 2)).is_none());
        assert!(reel.next(Next::Setup(vec![7, 8])).is_none());
        let (format, first) = reel.next(next(500, true)).unwrap();
        assert_eq!(format.unwrap().framing.as_deref(), Some("annexb"));
        assert_eq!((first.at_us, first.data.0), (0, vec![7, 8, 9]));
        let (format, second) = reel.next(next(700, false)).unwrap();
        assert_eq!((format, second.at_us, second.data.0), (None, 200, vec![9]));
        let (format, third) = reel.next(next(900, true)).unwrap();
        assert_eq!((format, third.data.0), (None, vec![7, 8, 9]));
        reel.next(Next::Size(2, 4));
        assert_eq!(reel.next(next(901, true)).unwrap().0.unwrap().height, 4);
    }

    #[test]
    fn a_codec_with_its_setup_apart_says_it_in_the_format() {
        let mut reel = Reel::new(vocab::video::AV1);
        reel.next(Next::Size(4, 2));
        reel.next(Next::Setup(vec![1]));
        let key = Next::Packet {
            at_us: 0,
            key: true,
            data: vec![2],
        };
        let (format, packet) = reel.next(key).unwrap();
        assert_eq!(format.unwrap().setup, Some(Bytes(vec![1])));
        assert_eq!(packet.data.0, [2]);
    }
}
