//! A node to try the app with: a shell, and a screen in memory that the pointer draws on and that hums.
//!
//! `cargo run -p bohio-app --example node -- PORT KEY_FILE` listens on loopback, and lets the app whose key is in KEY_FILE
//! do everything there. The app starts with that key when `BOHIO_APP_HOME` is its folder. For an app on another device,
//! give the id it shows in place of the file. What is done to the screen is printed, a line for each event. On the port
//! after it listens another node, which leads to the first as `sheet`.

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use bohio::config::{GuiConfig, ListenConfig, NodeConfig};
use bohio::gateway::{Gateway, Machine, NoWay, Way};
use bohio::gui::{Capabilities, Desktop, DesktopState, Frame, GuiError};
use bohio::listen;
use bohio::node::{MemoryGrants, MemoryKeys, Node};
use bohio::policy::{Grant, Permission};
use bohio_api::guatiao::Bytes;
use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::sound::{SoundFormat, SoundHeard, SoundPacket, SoundSession, SoundWanted};
use bohio_api::vocab;
use bohio_app::BohioApp;
use bohio_app::model::Settings;
use bohio_client::dial::Address;
use bohio_proto::gui::{Button, ButtonAction, Display, DisplayId, InputEvent, Rect};
use cabuya::auth::{Identity, Method};
use coqui_peer::PeerId;

const WIDE: u32 = 1280;
const HIGH: u32 = 800;
const INK: [u8; 3] = [217, 119, 87];

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut arguments = std::env::args().skip(1);
    let (Some(port), Some(key)) = (arguments.next(), arguments.next()) else {
        return Err("node PORT KEY_FILE|APP_ID".into());
    };
    let app = match key.parse::<PeerId>() {
        Ok(id) => id,
        Err(_) => BohioApp::new(&Settings::new(PathBuf::from(key)))?.client_id(),
    };
    let (keys, grants) = (Arc::new(MemoryKeys::new()), Arc::new(MemoryGrants::new()));
    keys.accept(app);
    grants.set(
        app,
        Grant::allowing([
            Permission::Shell,
            Permission::GuiView,
            Permission::GuiInput,
            Permission::GuiClipboard,
            Permission::GuiSound,
        ]),
    );
    let config = NodeConfig {
        gui: GuiConfig {
            enabled: true,
            ..GuiConfig::default()
        },
        ..NodeConfig::default()
    };
    let identity = Identity::generate(Method::DEFAULT)?;
    let id = identity.peer_id();
    let settings = config.link.settings();
    let node = Node::new(config, identity, keys, grants)?
        .with_path(std::env::var_os("PATH").unwrap_or_default())
        .with_desktop(Arc::new(Sheet::new()));
    let entry = ListenConfig {
        endpoint: format!("tcp://127.0.0.1:{port}"),
        ..ListenConfig::default()
    };
    let listening = listen::bind(&entry, &settings, None)?;
    let bound = listening.address().clone();
    lead(&port, app, id)?;
    println!("listening {bound} {id}");
    Arc::new(node).serve_listening(&listening, &AtomicBool::new(false))?;
    Ok(())
}

/// Leads to the node `id` on `port`, as the machine `sheet`.
struct ToSheet {
    port: String,
    id: PeerId,
}

impl Gateway for ToSheet {
    fn machines(&self, _: &PeerId) -> Result<Vec<Machine>, String> {
        let mut sheet = Machine::new("sheet", "The sheet");
        sheet.group = vec!["Attic".to_owned()];
        sheet.kind = Some("bohio".to_owned());
        Ok(vec![sheet])
    }

    fn offers(&self, _: &PeerId, id: &str) -> Result<(), NoWay> {
        if id == "sheet" {
            Ok(())
        } else {
            Err(NoWay::Unknown)
        }
    }

    fn way(&self, peer: &PeerId, id: &str) -> Result<Way, NoWay> {
        self.offers(peer, id)?;
        let endpoint = Address::parse(&format!("tcp://127.0.0.1:{}", self.port))
            .map_err(|why| NoWay::Away(why.to_string()))?;
        Ok(Way::far(endpoint, self.id))
    }
}

/// Has a node on the port after `port` lead `app` to the node `id` on `port`.
fn lead(port: &str, app: PeerId, id: PeerId) -> Result<(), Box<dyn std::error::Error>> {
    let (keys, grants) = (Arc::new(MemoryKeys::new()), Arc::new(MemoryGrants::new()));
    keys.accept(app);
    grants.set(app, Grant::allowing([Permission::Machines]));
    let config = NodeConfig::default();
    let settings = config.link.settings();
    let node = Node::new(config, Identity::generate(Method::DEFAULT)?, keys, grants)?.with_gateway(
        Arc::new(ToSheet {
            port: port.to_owned(),
            id,
        }),
    );
    let entry = ListenConfig {
        endpoint: format!("tcp://127.0.0.1:{}", port.parse::<u16>()? + 1),
        ..ListenConfig::default()
    };
    let listening = listen::bind(&entry, &settings, None)?;
    let bound = listening.address().clone();
    println!("leading {bound}");
    thread::spawn(move || Arc::new(node).serve_listening(&listening, &AtomicBool::new(false)));
    Ok(())
}

/// A sheet with a pattern on it, which a held button draws on.
struct Sheet(Mutex<Drawn>);

struct Drawn {
    rgb: Vec<u8>,
    at: (i32, i32),
    held: bool,
    clipboard: String,
}

impl Sheet {
    fn new() -> Self {
        let mut rgb = Vec::new();
        for y in 0..HIGH {
            for x in 0..WIDE {
                let line = x % 80 == 0 || y % 80 == 0;
                let shade = (x * 60 / WIDE + y * 40 / HIGH) as u8;
                rgb.extend(if line {
                    [70, 90, 100]
                } else {
                    [20 + shade / 2, 30 + shade, 40 + shade]
                });
            }
        }
        Self(Mutex::new(Drawn {
            rgb,
            at: (0, 0),
            held: false,
            clipboard: String::new(),
        }))
    }
}

impl Drawn {
    fn dot(&mut self) {
        let (x, y) = self.at;
        for row in (y - 4).max(0)..(y + 5).min(HIGH as i32) {
            for column in (x - 4).max(0)..(x + 5).min(WIDE as i32) {
                let start = (row * WIDE as i32 + column) as usize * 3;
                self.rgb[start..start + 3].copy_from_slice(&INK);
            }
        }
    }
}

impl Desktop for Sheet {
    fn state(&self) -> Result<DesktopState, GuiError> {
        let display = Display {
            id: DisplayId("0".to_owned()),
            name: Some("Sheet".to_owned()),
            primary: true,
            x: 0,
            y: 0,
            width: WIDE,
            height: HIGH,
            scale: 1.0,
            rotation: None,
        };
        Ok(DesktopState::new(true, Some(false), vec![display]))
    }

    fn capture(&self, _: &DisplayId, region: Option<Rect>) -> Result<Frame, GuiError> {
        let part = region.unwrap_or(Rect::new(0, 0, WIDE, HIGH));
        let drawn = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let mut rgb = Vec::with_capacity((part.width * part.height * 3) as usize);
        for y in part.y..part.y + part.height {
            let start = (y * WIDE + part.x) as usize * 3;
            rgb.extend_from_slice(&drawn.rgb[start..start + part.width as usize * 3]);
        }
        Frame::new(part.width, part.height, rgb)
    }

    fn input(&self, events: &[InputEvent]) -> Result<u32, GuiError> {
        let mut drawn = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        for event in events {
            println!("{event:?}");
            match event {
                InputEvent::Move { x, y, .. } => drawn.at = (*x, *y),
                InputEvent::Button {
                    button: Button::Left,
                    action,
                    ..
                } => drawn.held = matches!(action, ButtonAction::Press),
                _ => {}
            }
            if drawn.held {
                drawn.dot();
            }
        }
        Ok(events.len() as u32)
    }

    fn cursor(&self) -> Option<(DisplayId, i32, i32)> {
        None
    }

    fn clipboard_text(&self) -> Result<String, GuiError> {
        let drawn = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(drawn.clipboard.clone())
    }

    fn set_clipboard_text(&self, text: &str) -> Result<(), GuiError> {
        println!("clipboard {text}");
        let mut drawn = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        text.clone_into(&mut drawn.clipboard);
        Ok(())
    }

    fn capabilities(&self) -> Capabilities {
        let mut can = Capabilities::new("sheet", true, true, true);
        can.sound = true;
        can
    }

    fn sound(&self, _: SoundWanted) -> Result<Object<dyn SoundSession>, GuiError> {
        let hum = Hum(Mutex::new((Instant::now(), 0)));
        Ok(hum.into_object())
    }
}

const RATE: u32 = 48_000;
/// How many frames are sent at once: 20 ms.
const PIECE: u32 = RATE / 50;

/// A soft tone of 440 Hz for as long as somebody listens: when it began, and how many pieces were sent.
struct Hum(Mutex<(Instant, u32)>);

impl SoundSession for Hum {
    fn format(&self) -> Result<SoundFormat, ProviderError> {
        Ok(SoundFormat {
            codec: vocab::sound::PCM_S16LE.to_owned(),
            rate: RATE.into(),
            channels: 1,
            scope: None,
        })
    }

    fn read(&self, wait_ms: u64) -> Result<SoundHeard, ProviderError> {
        let mut sent = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let (began, pieces) = &mut *sent;
        let next = Duration::from_millis(20) * *pieces;
        let early = next.saturating_sub(began.elapsed());
        thread::sleep(early.min(Duration::from_millis(wait_ms)));
        let level = |frame: u32| {
            let turns = f64::from(frame) * 440.0 / f64::from(RATE);
            ((turns * std::f64::consts::TAU).sin() * 3000.0) as i16
        };
        let mut heard = SoundHeard::default();
        while Duration::from_millis(20) * *pieces <= began.elapsed() {
            let first = *pieces * PIECE;
            let frames = first..first + PIECE;
            heard.packets.push(SoundPacket {
                at_us: u64::from(first) * 1_000_000 / u64::from(RATE),
                frames: PIECE.into(),
                data: Bytes(frames.flat_map(|at| level(at).to_le_bytes()).collect()),
            });
            *pieces += 1;
        }
        Ok(heard)
    }
}
