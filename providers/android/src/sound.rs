//! What the phone plays, from Android 11 on. The phone itself is silent while somebody listens.

use std::collections::VecDeque;
use std::io::BufReader;
use std::net::TcpStream;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use bohio_api::guatiao::Bytes;
use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::model::Ending;
use bohio_api::sound::{SoundFormat, SoundHeard, SoundPacket, SoundSession, SoundWanted};
use bohio_api::{unavailable, vocab};

use crate::lock;
use crate::screen::Common;
use crate::server::Server;
use crate::stream::{self, Next};

/// Frames a second, always.
const RATE: u64 = 48_000;
/// The bytes of a frame that is not coded: a sample of the left and one of the right.
const FRAME: usize = 4;

#[derive(Default)]
struct Waiting {
    packets: VecDeque<SoundPacket>,
    frames: u64,
    dropped: u64,
    /// The phone has begun to send, in this codec.
    begun: bool,
    ended: Option<Ending>,
}

impl Waiting {
    fn put(&mut self, packet: SoundPacket) {
        self.frames += packet.frames;
        self.packets.push_back(packet);
        // No more than a second waits.
        while self.frames > RATE
            && let Some(lost) = self.packets.pop_front()
        {
            self.frames -= lost.frames;
            self.dropped += lost.frames;
        }
    }
}

/// What one who listens was not given yet.
#[derive(Default)]
pub(crate) struct Ear {
    waiting: Mutex<Waiting>,
    happened: Condvar,
}

impl Ear {
    fn with(&self, act: impl FnOnce(&mut Waiting)) {
        act(&mut lock(&self.waiting));
        self.happened.notify_all();
    }

    pub(crate) fn end(&self, ending: Ending) {
        self.with(|waiting| {
            waiting.ended.get_or_insert(ending);
        });
    }

    pub(crate) fn is_over(&self) -> bool {
        lock(&self.waiting).ended.is_some()
    }
}

struct Listener {
    ear: Arc<Ear>,
    codec: &'static str,
    _server: Server,
}

pub(crate) fn listen(
    common: &Arc<Common>,
    wanted: &SoundWanted,
) -> Result<(Object<dyn SoundSession>, Arc<Ear>), ProviderError> {
    let known = |name: &String| {
        [vocab::sound::OPUS, vocab::sound::PCM_S16LE]
            .into_iter()
            .find(|own| own == name)
    };
    let codec = wanted
        .codecs
        .iter()
        .find_map(known)
        .unwrap_or(vocab::sound::PCM_S16LE);
    let theirs = if codec == vocab::sound::OPUS {
        "opus"
    } else {
        "raw"
    };
    let options = format!(
        "video=false audio=true control=true clipboard_autosync=false power_on=false audio_codec={theirs}"
    );
    let (server, mut streams) = Server::start(&common.phone, &common.place, &options, 2)?;
    // The other one stays open with the server.
    let sound = streams.swap_remove(0);
    let ear = Arc::new(Ear::default());
    let (shared, told, printed) = (
        Arc::clone(common),
        Arc::clone(&ear),
        Arc::clone(&server.printed),
    );
    std::thread::Builder::new()
        .name("phone sound".to_owned())
        .spawn(move || {
            let why = hear(&told, codec, &mut BufReader::new(sound));
            told.end(shared.lost(printed.complaint().unwrap_or(why)));
        })
        .map_err(|why| unavailable(&why.to_string()))?;
    let (waiting, _) = ear
        .happened
        .wait_timeout_while(lock(&ear.waiting), common.phone.limit, |waiting| {
            !waiting.begun && waiting.ended.is_none()
        })
        .unwrap_or_else(PoisonError::into_inner);
    if !waiting.begun {
        let why = waiting.ended.clone().and_then(|end| end.text);
        return Err(match why {
            Some(why) => ProviderError::unsupported(&why),
            None => unavailable("the phone sent no sound in time"),
        });
    }
    drop(waiting);
    let listener = Listener {
        ear: Arc::clone(&ear),
        codec,
        _server: server,
    };
    Ok((listener.into_object(), ear))
}

/// Reads the sound until it ends, and says why it did.
fn hear(ear: &Ear, codec: &str, sound: &mut BufReader<TcpStream>) -> String {
    let mut read = || {
        stream::name(sound)?;
        if stream::codec(sound)?.is_none() {
            return Ok(());
        }
        ear.with(|waiting| waiting.begun = true);
        let mut first = None;
        loop {
            // The setup says what every Opus of the phone is: 48000 frames a second, two channels.
            let Next::Packet { at_us, data, .. } = stream::next(sound)? else {
                continue;
            };
            let frames = if codec == vocab::sound::OPUS {
                stream::opus_frames(&data)
            } else {
                (data.len() / FRAME) as u64
            };
            let first = *first.get_or_insert(at_us);
            ear.with(|waiting| {
                waiting.put(SoundPacket {
                    at_us: at_us.saturating_sub(first),
                    frames,
                    data: Bytes(data),
                });
            });
        }
    };
    match read() {
        Ok(()) => "the phone gives no sound: Android has that from version 11 on".to_owned(),
        Err(why) => std::io::Error::to_string(&why),
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.ear.end(Ending {
            why: vocab::ending::CLOSED.to_owned(),
            text: None,
        });
    }
}

impl SoundSession for Listener {
    fn format(&self) -> Result<SoundFormat, ProviderError> {
        Ok(SoundFormat {
            codec: self.codec.to_owned(),
            rate: RATE,
            channels: 2,
            scope: Some(vocab::sound::COMPUTER.to_owned()),
        })
    }

    fn read(&self, wait_ms: u64) -> Result<SoundHeard, ProviderError> {
        let (mut waiting, _) = self
            .ear
            .happened
            .wait_timeout_while(
                lock(&self.ear.waiting),
                Duration::from_millis(wait_ms),
                |waiting| waiting.packets.is_empty() && waiting.ended.is_none(),
            )
            .unwrap_or_else(PoisonError::into_inner);
        waiting.frames = 0;
        let mut heard = SoundHeard::default();
        heard.packets = waiting.packets.drain(..).collect();
        heard.dropped = std::mem::take(&mut waiting.dropped);
        heard.ended.clone_from(&waiting.ended);
        Ok(heard)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_more_than_a_second_waits_and_what_is_lost_is_counted() {
        let mut waiting = Waiting::default();
        for at in 0..60 {
            waiting.put(SoundPacket {
                at_us: at * 20_000,
                frames: 960,
                data: Bytes(vec![0]),
            });
        }
        assert_eq!((waiting.packets.len(), waiting.dropped), (50, 9600));
        assert_eq!(waiting.packets[0].at_us, 200_000);
    }
}
