//! Plays what a desktop sends as its sound.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use bohio_api::guatiao::library::ProviderError;
use bohio_api::guatiao::{Bytes, Status};
use bohio_api::model::Ending;
use bohio_api::sound::{SoundFormat, SoundHeard, SoundPacket, SoundSession};
use bohio_api::vocab;
use bohio_app_sound::{Kept, Plays, Speaker};
use bohio_client::Error;
use bohio_client::gui::{Gui, SoundEvent};
use bohio_proto::gui::SoundBegins;

use crate::desktop::Said;

/// Opens something to play sound on: so many frames a second, so many channels.
pub(crate) type Speakers = Arc<dyn Fn(u32, usize) -> Result<Box<dyn Plays>, String> + Send + Sync>;

/// This computer's own.
pub(crate) fn own() -> Speakers {
    Arc::new(|rate, channels| Ok(Box::new(Speaker::open(rate, channels)?)))
}

/// One that keeps what arrives in `kept`, for the session's caller to read.
pub(crate) fn for_caller(kept: Arc<Kept>) -> Speakers {
    Arc::new(move |rate, channels| Kept::open(&kept, rate, channels))
}

/// How long the machine is waited on before it is seen that nobody listens any more, in milliseconds.
const LOOK: u64 = 100;

/// Plays `sound` until `stop` or its end, and tells when it begins, when it is over, and what went wrong.
pub(crate) fn listen(
    sound: &dyn SoundSession,
    speakers: &Speakers,
    stop: &AtomicBool,
    tell: &impl Fn(Said),
) {
    let played = play(sound, speakers, stop, || tell(Said::Sound(true)));
    tell(Said::Sound(false));
    if let Err(words) = played {
        tell(Said::Wrong(format!("The sound cannot be played: {words}")));
    }
}

fn play(
    sound: &dyn SoundSession,
    speakers: &Speakers,
    stop: &AtomicBool,
    begun: impl Fn(),
) -> Result<(), String> {
    let words = |error: ProviderError| error.message().to_string();
    let mut format = sound.format().map_err(words)?;
    let mut speaker = opened(speakers, &format)?;
    begun();
    while !stop.load(Ordering::Relaxed) {
        let heard = sound.read(LOOK).map_err(words)?;
        if let Some(another) = heard.format {
            format = another;
            speaker = opened(speakers, &format)?;
        } else if speaker.broken().is_some() {
            // The person plugged in or chose another device.
            speaker = opened(speakers, &format)?;
        }
        for packet in &heard.packets {
            if packet.data.0.is_empty() {
                speaker.silence(packet.frames);
            } else {
                speaker.play(&packet.data.0);
            }
        }
        if let Some(ended) = heard.ended {
            return ended.text.map_or(Ok(()), Err);
        }
    }
    Ok(())
}

fn opened(speakers: &Speakers, format: &SoundFormat) -> Result<Box<dyn Plays>, String> {
    if format.codec != vocab::sound::PCM_S16LE {
        return Err(format!(
            "it comes as {}, which is not known here",
            format.codec
        ));
    }
    let rate = u32::try_from(format.rate).map_err(|why| why.to_string())?;
    let channels = usize::try_from(format.channels).map_err(|why| why.to_string())?;
    speakers(rate, channels)
}

/// The most pieces of a node's sound given at once.
const AT_ONCE: usize = 64;

/// How long a node may take to say that it sends no more sound.
const HUSHING: Duration = Duration::from_secs(2);

/// What the desktop of a node plays.
pub(crate) struct NodeSound {
    gui: Arc<Gui>,
    format: Mutex<SoundFormat>,
    /// What came after the pieces that were given last, and is not of their format.
    next: Mutex<Option<SoundEvent>>,
}

impl NodeSound {
    pub(crate) fn open(gui: &Arc<Gui>, wait: Duration) -> Result<Self, Error> {
        let begins = gui.listen(&[vocab::sound::PCM_S16LE], Some(wait))?;
        Ok(Self {
            gui: Arc::clone(gui),
            format: Mutex::new(format_of(begins)),
            next: Mutex::default(),
        })
    }
}

impl Drop for NodeSound {
    fn drop(&mut self) {
        // One that is gone sends nothing either.
        let _ = self.gui.hush(Some(HUSHING));
    }
}

fn format_of(begins: SoundBegins) -> SoundFormat {
    SoundFormat {
        codec: begins.codec,
        rate: begins.rate.into(),
        channels: begins.channels.into(),
        scope: begins.scope,
    }
}

impl SoundSession for NodeSound {
    fn format(&self) -> Result<SoundFormat, ProviderError> {
        let format = self.format.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(format.clone())
    }

    fn read(&self, wait_ms: u64) -> Result<SoundHeard, ProviderError> {
        let mut heard = SoundHeard::default();
        let mut held = self.next.lock().unwrap_or_else(PoisonError::into_inner);
        let mut wait = Duration::from_millis(wait_ms);
        while heard.packets.len() < AT_ONCE {
            let event = match held.take() {
                Some(event) => Ok(event),
                None => self.gui.next_sound(Some(wait)),
            };
            wait = Duration::ZERO;
            match event {
                Ok(SoundEvent::Piece(piece)) => {
                    heard.dropped += u64::from(piece.dropped);
                    heard.packets.push(SoundPacket {
                        at_us: piece.at_us,
                        frames: piece.frames.into(),
                        data: Bytes(piece.data),
                    });
                }
                Ok(another @ SoundEvent::Begins(_)) if !heard.packets.is_empty() => {
                    *held = Some(another);
                    break;
                }
                Ok(SoundEvent::Begins(begins)) => {
                    let format = format_of(begins);
                    *self.format.lock().unwrap_or_else(PoisonError::into_inner) = format.clone();
                    heard.format = Some(format);
                }
                Ok(SoundEvent::Over(text)) => {
                    heard.ended = Some(Ending {
                        why: vocab::ending::CLOSED.to_owned(),
                        text,
                    });
                    break;
                }
                Err(Error::Timeout) => break,
                Err(error) => {
                    return Err(ProviderError::new(
                        Status::GUATIAO_ERR_GONE,
                        &error.to_string(),
                    ));
                }
            }
        }
        Ok(heard)
    }
}
