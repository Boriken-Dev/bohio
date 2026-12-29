//! Shows a desktop by the video it sends, where it has one.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use bohio_api::guatiao::library::ProviderError;
use bohio_api::guatiao::{Bytes, Status};
use bohio_api::model::Ending;
use bohio_api::video::{VideoFormat, VideoPacket, VideoSeen, VideoSession};
use bohio_api::vocab;
use bohio_app_video::{Decoders, Picture};
use bohio_client::Error;
use bohio_client::gui::{Gui, VideoEvent};
use bohio_proto::gui::{DisplayId, VideoBegins};

/// What decodes the videos of every session.
pub(crate) type Videos = Arc<dyn Decoders>;

/// How long the machine is waited on before it is seen that nobody watches any more, in milliseconds.
const LOOK: u64 = 100;

/// How long it is waited on while a picture may still be with the decoder.
const SOON: u64 = 4;

/// How long after a packet its picture may come.
const DECODING: Duration = Duration::from_millis(250);

/// Decodes `video` and gives each picture to `show`, until `stop` or its end.
///
/// # Errors
///
/// Why it goes on no more.
pub(crate) fn watch(
    video: &dyn VideoSession,
    videos: &Videos,
    stop: &AtomicBool,
    show: impl Fn(Picture),
) -> Result<(), String> {
    let words = |error: ProviderError| error.message().to_string();
    let mut decoder = videos.open(&video.format().map_err(words)?)?;
    let mut last = None::<Instant>;
    while !stop.load(Ordering::Relaxed) {
        let decoding = last.is_some_and(|last| last.elapsed() < DECODING);
        let seen = video
            .read(if decoding { SOON } else { LOOK })
            .map_err(words)?;
        if let Some(format) = seen.format {
            decoder = videos.open(&format)?;
        }
        for packet in seen.packets {
            decoder.give(packet)?;
            last = Some(Instant::now());
        }
        if let Some(picture) = decoder.newest(Duration::ZERO)? {
            show(picture);
        }
        if decoder.wants_key() {
            video.want_key().map_err(words)?;
        }
        if let Some(ended) = seen.ended {
            return Err(ended.text.unwrap_or_else(|| "it ended".to_owned()));
        }
    }
    Ok(())
}

/// The most packets of a node's video given at once.
const AT_ONCE: usize = 64;

/// How long a node may take to answer what it is asked about its video.
const ANSWER: Duration = Duration::from_secs(10);

/// How long it may take to say that it sends no more of it.
const ENDING: Duration = Duration::from_secs(2);

/// The video of a node's desktop.
pub(crate) struct NodeVideo {
    gui: Arc<Gui>,
    format: Mutex<VideoFormat>,
    /// What came after the packets that were given last, and is not of their format.
    next: Mutex<Option<VideoEvent>>,
}

impl NodeVideo {
    pub(crate) fn open(
        gui: &Arc<Gui>,
        display: Option<&DisplayId>,
        codecs: &[&str],
    ) -> Result<Self, Error> {
        let begins = gui.view(display, codecs, Some(ANSWER))?;
        Ok(Self {
            gui: Arc::clone(gui),
            format: Mutex::new(format_of(begins)),
            next: Mutex::default(),
        })
    }
}

impl Drop for NodeVideo {
    fn drop(&mut self) {
        // One that is gone sends nothing either.
        let _ = self.gui.stop_viewing(Some(ENDING));
    }
}

fn format_of(begins: VideoBegins) -> VideoFormat {
    let mut format = VideoFormat::new(&begins.codec, begins.width.into(), begins.height.into());
    format.framing = begins.framing;
    format.length_size = begins.length_size.map(u64::from);
    format.setup = (!begins.setup.is_empty()).then_some(Bytes(begins.setup));
    format.rotation = begins.rotation.map(u64::from);
    format.matrix = begins.matrix;
    format.range = begins.range;
    format.primaries = begins.primaries;
    format.transfer = begins.transfer;
    format
}

fn gone(error: &Error) -> ProviderError {
    ProviderError::new(Status::GUATIAO_ERR_GONE, &error.to_string())
}

impl VideoSession for NodeVideo {
    fn format(&self) -> Result<VideoFormat, ProviderError> {
        let format = self.format.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(format.clone())
    }

    fn read(&self, wait_ms: u64) -> Result<VideoSeen, ProviderError> {
        let mut seen = VideoSeen::default();
        let mut held = self.next.lock().unwrap_or_else(PoisonError::into_inner);
        let mut wait = Duration::from_millis(wait_ms);
        while seen.packets.len() < AT_ONCE {
            let event = match held.take() {
                Some(event) => Ok(event),
                None => self.gui.next_video(Some(wait)),
            };
            wait = Duration::ZERO;
            match event {
                Ok(VideoEvent::Packet(packet, data)) => {
                    seen.dropped += u64::from(packet.dropped);
                    seen.packets.push(VideoPacket {
                        at_us: packet.at_us,
                        key: packet.key,
                        data: Bytes(data),
                    });
                }
                Ok(another @ VideoEvent::Begins(_)) if !seen.packets.is_empty() => {
                    *held = Some(another);
                    break;
                }
                Ok(VideoEvent::Begins(begins)) => {
                    let format = format_of(begins);
                    *self.format.lock().unwrap_or_else(PoisonError::into_inner) = format.clone();
                    seen.format = Some(format);
                }
                Ok(VideoEvent::Over(text)) => {
                    seen.ended = Some(Ending {
                        why: vocab::ending::CLOSED.to_owned(),
                        text,
                    });
                    break;
                }
                Ok(_) | Err(Error::Timeout) => break,
                Err(error) => return Err(gone(&error)),
            }
        }
        Ok(seen)
    }

    fn want_key(&self) -> Result<(), ProviderError> {
        self.gui
            .want_key(Some(ANSWER))
            .map_err(|error| gone(&error))
    }
}
