//! Decodes the screen of another machine that comes as video, by the decoders this computer has.
//!
//! The decoders are cibucan's engines. On a system none of them is for there are no codecs, and a screen is then shown by the
//! pictures its machine sends.

mod colour;
mod decoder;
#[cfg(feature = "testing")]
pub mod testing;

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use bohio_api::video::{VideoFormat, VideoPacket};
use bohio_api::vocab::video as codec;
use cibucan_mf::{HARDWARE, MfConfig, MfStep, SOFTWARE};

/// One picture: four bytes a pixel, blue, green, red and 255, in rows with nothing between them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Picture {
    /// Its width in pixels, upright.
    pub width: u32,
    /// Its height in pixels.
    pub height: u32,
    /// Its pixels.
    pub bgra: Vec<u8>,
}

/// One video being decoded.
pub trait Decodes: Send {
    /// Takes the next packet. While the decoder has enough to do this waits for it.
    ///
    /// # Errors
    ///
    /// Why the video cannot be decoded. Nothing more comes of it then.
    fn give(&mut self, packet: VideoPacket) -> Result<(), String>;

    /// The newest picture that was not given yet, waiting up to `wait` for one. Those before it are left out.
    ///
    /// # Errors
    ///
    /// As for [`Decodes::give`].
    fn newest(&mut self, wait: Duration) -> Result<Option<Picture>, String>;

    /// Whether it lost its place since this was asked last: it goes on with the next packet that is a `key`.
    fn wants_key(&mut self) -> bool;
}

/// What decodes video.
pub trait Decoders: Send + Sync {
    /// The codecs it knows ([`bohio_api::vocab::video`]), the best first. The first call may take seconds: the system's
    /// drivers are asked.
    fn codecs(&self) -> Vec<String>;

    /// Begins with a video of `format`.
    ///
    /// # Errors
    ///
    /// Why it cannot be decoded.
    fn open(&self, format: &VideoFormat) -> Result<Box<dyn Decodes>, String>;
}

/// Those of this computer.
#[derive(Default)]
pub struct Own {
    step: OnceLock<Arc<MfStep>>,
}

impl Own {
    fn step(&self) -> &Arc<MfStep> {
        self.step.get_or_init(|| {
            let config = MfConfig {
                low_latency: true,
                ..MfConfig::default()
            };
            Arc::new(MfStep::try_from(config).unwrap_or_default())
        })
    }

    /// The ways `codec` is decoded here, the best first.
    fn ways(&self, codec: &str) -> Vec<&'static str> {
        let decoders = self.step().decoders();
        let has = |hardware: bool| {
            let mut all = decoders.iter();
            all.any(|one| one.codec == codec && one.hardware == hardware && one.why.is_none())
        };
        let ways = [(HARDWARE, has(true)), (SOFTWARE, has(false))];
        ways.into_iter()
            .filter(|way| way.1)
            .map(|way| way.0)
            .collect()
    }
}

impl Decoders for Own {
    fn codecs(&self) -> Vec<String> {
        // One the graphics driver decodes goes before one the processor has to.
        let mut known: Vec<(&str, bool)> = [codec::HEVC, codec::H264, codec::AV1]
            .into_iter()
            .filter_map(|codec| Some((codec, *self.ways(codec).first()? == HARDWARE)))
            .collect();
        known.sort_by_key(|&(_, hardware)| !hardware);
        known
            .into_iter()
            .map(|(codec, _)| codec.to_owned())
            .collect()
    }

    fn open(&self, format: &VideoFormat) -> Result<Box<dyn Decodes>, String> {
        let ways = self.ways(&format.codec);
        let step = Arc::clone(self.step());
        Ok(Box::new(decoder::Decoder::open(step, &ways, format)?))
    }
}
