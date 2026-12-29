//! One run of a decoder, driven by whoever feeds it.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use bohio_api::video::{VideoFormat, VideoPacket};
use cibucan::guatiao::Map;
use cibucan::guatiao::library::ProviderError;
use cibucan::model::{Described, Open};
use cibucan::unit::{flags, unit_of_vec};
use cibucan::{RunHandle, Slots, Step, Unit};
use cibucan_media::formats::medium;
use cibucan_media::forms::{PACKETS, layout, request};
use cibucan_media::{PacketDescription, PictureDescription, PictureLayout, TimeBase};

use crate::colour::{Colours, Planes, Shown, Turn, to_bgra};
use crate::{Decodes, Picture};

/// How many packets wait for a decoder before whoever gives them has to.
const WAITING: usize = 8;

/// How long a decoder may take nothing and give nothing while packets wait for it.
const STUCK: Duration = Duration::from_secs(10);

/// How many packets are kept to begin again with, until the first picture shows that this way of decoding works.
const KEPT: usize = 64;

/// Counts how often the decoder said that there is something to do.
#[derive(Default)]
struct Wakes {
    count: Mutex<u64>,
    more: Condvar,
}

impl Wakes {
    fn count(&self) -> MutexGuard<'_, u64> {
        self.count.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wake(&self) {
        *self.count() += 1;
        self.more.notify_all();
    }

    /// Waits for one after `seen`, until `until`; whether there was one.
    fn wait(&self, seen: u64, until: Instant) -> bool {
        let most = until.saturating_duration_since(Instant::now());
        let waited = self
            .more
            .wait_timeout_while(self.count(), most, |now| *now == seen);
        !waited.unwrap_or_else(PoisonError::into_inner).1.timed_out()
    }
}

/// How the pictures that come now are read.
struct Look {
    layout: PictureLayout,
    deep: bool,
    shown: Shown,
    colours: Colours,
    turn: Turn,
}

impl Look {
    fn of(described: &Map, turned: Option<u64>) -> Result<Self, String> {
        let picture = PictureDescription::of(described)
            .ok_or("its decoder does not describe its pictures")?;
        let deep = match picture.layout.as_str() {
            layout::NV12 => false,
            layout::P010 => true,
            other => return Err(format!("its pictures are {other}, which is not known here")),
        };
        let layout = PictureLayout::of(described).map_err(|why| why.to_string())?;
        let size = |length: u32| length as usize;
        let shown = picture.visible.as_ref().map_or(
            Shown {
                left: 0,
                top: 0,
                width: size(picture.width),
                height: size(picture.height),
            },
            |part| Shown {
                left: size(part.left),
                top: size(part.top),
                width: size(part.width),
                height: size(part.height),
            },
        );
        let degrees = picture.rotation.map(u64::from).or(turned).unwrap_or(0);
        let (matrix, range) = (picture.matrix.as_deref(), picture.range.as_deref());
        Ok(Self {
            layout,
            deep,
            shown,
            colours: Colours::of(matrix, range, shown.height.min(shown.width))?,
            turn: Turn::of(degrees).ok_or_else(|| format!("it is turned by {degrees} degrees"))?,
        })
    }

    fn read(&self, unit: &Unit) -> Result<Picture, String> {
        let view = self.layout.view(unit).map_err(|why| why.to_string())?;
        let view = view.ok_or("its picture is not in memory")?;
        let plane = |at| view.plane(at).ok_or("its picture lacks a part");
        let (luma, luma_stride) = plane(0)?;
        let (chroma, chroma_stride) = plane(1)?;
        let planes = Planes {
            luma,
            luma_stride,
            chroma,
            chroma_stride,
            deep: self.deep,
        };
        let bgra = to_bgra(&planes, self.shown, &self.colours, self.turn)
            .ok_or("its picture is smaller than it says")?;
        let (width, height) = self.turn.size(self.shown.width, self.shown.height);
        let side = |length: usize| u32::try_from(length).map_err(|why| why.to_string());
        Ok(Picture {
            width: side(width)?,
            height: side(height)?,
            bgra,
        })
    }
}

/// A run, and what is on its way in and out.
struct Running {
    run: RunHandle,
    wakes: Arc<Wakes>,
    waiting: VecDeque<Unit>,
    look: Option<Arc<Look>>,
    /// The last picture that came out.
    newest: Option<(Unit, Arc<Look>)>,
    lost: bool,
}

impl Running {
    fn open(step: &dyn Step, way: &str, packets: &Described) -> Result<Self, String> {
        let wakes = Arc::new(Wakes::default());
        let told = Arc::clone(&wakes);
        let open = Open {
            edges: vec![way.to_owned()],
            inputs: vec![packets.clone()],
            ..Open::default()
        };
        let run = step.open(open, cibucan::flow::signal(move || told.wake()));
        Ok(Self {
            run: RunHandle::new(run.map_err(words)?),
            wakes,
            waiting: VecDeque::new(),
            look: None,
            newest: None,
            lost: false,
        })
    }

    /// Hands over what it takes now and takes what it has; whether anything moved.
    fn turn_over(&mut self, turned: Option<u64>) -> Result<bool, String> {
        let mut moved = false;
        while let Some(unit) = self.waiting.pop_front() {
            let mut slot = Slots::new(1);
            // The slot is empty, so it takes it.
            let _ = slot.put(unit);
            self.run.offer(0, &mut slot).map_err(words)?;
            if let Some(unit) = slot.take() {
                self.waiting.push_front(unit);
                break;
            }
            moved = true;
        }
        let mut slots = Slots::new(4);
        let pulled = self.run.pull(0, &mut slots).map_err(words)?;
        if pulled.asks {
            let asks = self.run.asking().map_err(words)?;
            self.lost |= asks.iter().any(|ask| ask.name == request::KEY_FRAME);
        }
        if pulled.changed {
            let described = self.run.describe(0).map_err(words)?;
            self.look = Some(Arc::new(Look::of(&described, turned)?));
        }
        while let Some(unit) = slots.take() {
            let look = self.look.as_ref();
            let look = look.ok_or("its decoder does not describe its pictures")?;
            self.newest = Some((unit, Arc::clone(look)));
            moved = true;
        }
        if pulled.ended {
            return Err("its decoder stopped".to_owned());
        }
        Ok(moved)
    }
}

/// Decodes one video, by the first of several ways that can.
pub(crate) struct Decoder<S> {
    step: Arc<S>,
    ways: VecDeque<&'static str>,
    packets: Described,
    turned: Option<u64>,
    running: Running,
    /// The packets so far, for the next way; `None` once a picture came, or when they are too many.
    begun: Option<Vec<Unit>>,
}

fn words(error: ProviderError) -> String {
    error.message().to_string()
}

fn described(format: &VideoFormat) -> Result<Described, String> {
    let small = |value: Option<u64>| value.map(u32::try_from).transpose();
    let packets = PacketDescription {
        codec: format.codec.clone(),
        medium: medium::PICTURE.to_owned(),
        time_base: TimeBase::of(1, 1_000_000),
        setup: format.setup.clone(),
        framing: format.framing.clone(),
        length_size: small(format.length_size).map_err(|why| why.to_string())?,
        rotation: small(format.rotation).map_err(|why| why.to_string())?,
        matrix: format.matrix.clone(),
        range: format.range.clone(),
        primaries: format.primaries.clone(),
        transfer: format.transfer.clone(),
        ..PacketDescription::default()
    };
    Ok(Described {
        form: PACKETS.to_owned(),
        description: packets.to_map(),
    })
}

impl<S: Step> Decoder<S> {
    /// Begins with a video of `format`, by the first of `ways` that takes it.
    pub(crate) fn open(
        step: Arc<S>,
        ways: &[&'static str],
        format: &VideoFormat,
    ) -> Result<Self, String> {
        let packets = described(format)?;
        let mut ways = VecDeque::from(ways.to_vec());
        let mut why = format!("nothing here decodes {}", format.codec);
        while let Some(way) = ways.pop_front() {
            match Running::open(&*step, way, &packets) {
                Ok(running) => {
                    return Ok(Self {
                        step,
                        ways,
                        packets,
                        turned: format.rotation,
                        running,
                        begun: Some(Vec::new()),
                    });
                }
                Err(words) => why = words,
            }
        }
        Err(why)
    }

    fn turn_over(&mut self) -> Result<bool, String> {
        loop {
            match self.running.turn_over(self.turned) {
                Ok(moved) => {
                    if self.running.newest.is_some() {
                        self.begun = None;
                    }
                    return Ok(moved);
                }
                Err(why) => self.go_another_way(why)?,
            }
        }
    }

    /// Begins again with the next way, where none of the pictures was seen yet; else it is over, for the reason `why`.
    fn go_another_way(&mut self, mut why: String) -> Result<(), String> {
        let Some(begun) = &mut self.begun else {
            return Err(why);
        };
        while let Some(way) = self.ways.pop_front() {
            match Running::open(&*self.step, way, &self.packets) {
                Ok(mut running) => {
                    running.waiting = begun.iter_mut().filter_map(Unit::share).collect();
                    self.running = running;
                    return Ok(());
                }
                Err(words) => why = words,
            }
        }
        Err(why)
    }
}

impl<S: Step> Decodes for Decoder<S> {
    fn give(&mut self, packet: VideoPacket) -> Result<(), String> {
        let mut unit = unit_of_vec(packet.data.0);
        unit.set_place(i64::try_from(packet.at_us).unwrap_or(i64::MAX), 0);
        unit.set_flags(if packet.key { flags::BEGINS } else { 0 });
        match &mut self.begun {
            Some(begun) if begun.len() < KEPT => begun.extend(unit.share()),
            begun => *begun = None,
        }
        self.running.waiting.push_back(unit);
        let mut until = Instant::now() + STUCK;
        loop {
            let seen = *self.running.wakes.count();
            let moved = self.turn_over()?;
            if self.running.waiting.len() < WAITING {
                return Ok(());
            }
            if moved {
                until = Instant::now() + STUCK;
            } else if !self.running.wakes.wait(seen, until) {
                return Err("its decoder does not go on".to_owned());
            }
        }
    }

    fn newest(&mut self, wait: Duration) -> Result<Option<Picture>, String> {
        let until = Instant::now() + wait;
        loop {
            let seen = *self.running.wakes.count();
            if self.turn_over()? {
                continue;
            }
            if let Some((unit, look)) = self.running.newest.take() {
                return look.read(&unit).map(Some);
            }
            if !self.running.wakes.wait(seen, until) {
                return Ok(None);
            }
        }
    }

    fn wants_key(&mut self) -> bool {
        std::mem::take(&mut self.running.lost)
    }
}
