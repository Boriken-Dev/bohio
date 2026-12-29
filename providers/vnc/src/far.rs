//! The far end while it is connected: what it tells, and what reaches it.

use std::sync::{Condvar, Mutex};
use std::time::Duration;

use bohio_api::model::{Ending, KeyLocks, PointerModel};
use bohio_api::vocab::{ending, severity};
use coqui_idrac_console::{Console as IdracConsole, ConsoleEvent};
use coqui_vnc::{
    Client, Clipboard, ClipboardItem, Event, Feature, ResizeAnswer, Session as Desktop, Sound,
};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio::sync::Notify;

use crate::screen::Screen;
use crate::session::{PIXEL, lock};
use crate::sound::Ears;

/// How long nothing may come before the picture is asked for again: some servers forget a request.
pub(crate) const QUIET: Duration = Duration::from_secs(5);

/// What the thread and the session share.
#[derive(Default)]
pub(crate) struct Shared {
    pub(crate) screen: Mutex<Screen>,
    /// Something in it changed.
    pub(crate) changed: Condvar,
    /// Whoever listens to its sound.
    pub(crate) ears: Ears,
    /// The session was let go of.
    pub(crate) left: Notify,
}

impl Shared {
    /// Changes the screen and wakes whoever waits for news.
    pub(crate) fn with(&self, change: impl FnOnce(&mut Screen)) {
        change(&mut lock(&self.screen));
        self.changed.notify_all();
    }
}

/// A stream that somebody else made.
pub(crate) trait Duplex: AsyncRead + AsyncWrite + Unpin + Send {}

impl<S: AsyncRead + AsyncWrite + Unpin + Send> Duplex for S {}

pub(crate) type Wire = Box<dyn Duplex>;

/// The far end of a connection.
pub(crate) enum Far {
    Vnc(Client<TcpStream>),
    /// VNC on a stream that the caller of [`open_over`](crate::open_over) made, encrypted by whoever made it.
    Over(Client<Wire>),
    /// The console of a server, which has no clipboard and one size, and is taken until it hears a goodbye.
    Idrac(Box<IdracConsole>),
}

/// What the far end tells.
enum Told {
    Desktop(Event),
    Console(ConsoleEvent),
    /// It closed the connection.
    Closed,
}

impl Far {
    /// Waits for the next thing it tells, and sends meanwhile what there is to send.
    async fn next(&mut self) -> Result<Told, String> {
        match self {
            Self::Vnc(client) => desktop(client.next_event().await),
            Self::Over(client) => desktop(client.next_event().await),
            Self::Idrac(console) => match console.next_event().await {
                Ok(Some(ConsoleEvent::Desktop(event))) => Ok(Told::Desktop(event)),
                Ok(event) => Ok(event.map_or(Told::Closed, Told::Console)),
                Err(why) => Err(why.to_string()),
            },
        }
    }

    pub(crate) fn hand(&self) -> Hand {
        match self {
            Self::Vnc(client) => Hand::Vnc(client.controls()),
            Self::Over(client) => Hand::Vnc(client.controls()),
            Self::Idrac(console) => Hand::Idrac(console.controls()),
        }
    }

    pub(crate) fn is_encrypted(&self) -> bool {
        match self {
            Self::Vnc(client) => client.is_encrypted(),
            Self::Over(_) | Self::Idrac(_) => true,
        }
    }

    pub(crate) async fn close(self) {
        match self {
            Self::Vnc(client) => drop(client.close().await),
            Self::Over(client) => drop(client.close().await),
            Self::Idrac(console) => drop(console.close().await),
        }
    }
}

fn desktop(told: Result<Option<Event>, coqui_vnc::Error>) -> Result<Told, String> {
    match told {
        Ok(event) => Ok(event.map_or(Told::Closed, Told::Desktop)),
        Err(why) => Err(why.to_string()),
    }
}

/// What reaches the desktop from outside the thread that reads it.
#[derive(Clone)]
pub(crate) enum Hand {
    Vnc(coqui_vnc::Controls),
    Idrac(coqui_idrac_console::Controls),
}

impl Hand {
    /// Whether it is the console of a server.
    pub(crate) fn is_console(&self) -> bool {
        matches!(self, Self::Idrac(_))
    }

    /// Nobody holds the screen when this is called: whoever holds the desktop may wait for it.
    pub(crate) fn act<T>(&self, act: impl FnOnce(&mut Desktop) -> T) -> T {
        match self {
            Self::Vnc(controls) => controls.act(act),
            Self::Idrac(controls) => controls.act(act),
        }
    }
}

/// Takes in what a console tells beside its desktop. Answers why it is over, when it is.
fn heed(event: &ConsoleEvent) -> Option<(&'static str, String)> {
    match event {
        // A second one gets no picture and no word about why.
        ConsoleEvent::SessionShared => Some((
            ending::REFUSED,
            "somebody else has this console open, and a second one gets no picture".to_owned(),
        )),
        ConsoleEvent::ShuttingDown(reason) if !reason.is_recoverable() => Some((
            ending::LOST,
            format!("the controller ended the console (reason {})", reason.0),
        )),
        _ => None,
    }
}

/// Reads the picture and sends what is typed until either side ends, and answers which and why.
async fn attend(far: &mut Far, hand: &Hand, shared: &Shared) -> (&'static str, String) {
    loop {
        let Ok(told) = tokio::time::timeout(QUIET, far.next()).await else {
            hand.act(|desktop| desktop.request_update(true));
            continue;
        };
        match told {
            Ok(Told::Desktop(event)) => take(shared, hand, event),
            Ok(Told::Console(event)) => {
                if let Some(end) = heed(&event) {
                    return end;
                }
            }
            Ok(Told::Closed) => {
                return (ending::LOST, "the machine closed the connection".to_owned());
            }
            Err(why) => return (ending::LOST, why),
        }
    }
}

pub(crate) async fn run(mut far: Far, shared: &Shared) {
    let hand = far.hand();
    let (why, text) = tokio::select! {
        () = shared.left.notified() => (ending::CLOSED, None),
        (why, text) = attend(&mut far, &hand, shared) => (why, Some(text)),
    };
    far.close().await;
    let ending = Ending {
        why: why.to_owned(),
        text,
    };
    shared.with(|screen| screen.ended = Some(ending.clone()));
    shared.ears.end(&ending);
}

/// Takes in what the server said.
fn take(shared: &Shared, hand: &Hand, event: Event) {
    match event {
        Event::Updated(parts) => shared.with(|screen| screen.updated(&parts)),
        Event::Resized { width, height, .. } => {
            let mut another = false;
            shared.with(|screen| another = screen.resize(width, height));
            if another {
                hand.act(|desktop| desktop.request_update(false));
            }
        }
        Event::ResizeAnswered(answer) => {
            let words = match answer {
                ResizeAnswer::Done | ResizeAnswer::Forwarded => return,
                ResizeAnswer::Prohibited => {
                    "The machine does not let the size of its desktop be changed."
                }
                ResizeAnswer::OutOfResources => {
                    "The machine has no room for a desktop of that size."
                }
                _ => "The machine did not change the size of its desktop.",
            };
            shared.with(|screen| screen.notice(severity::WARNING, "resize_refused", words));
        }
        Event::Cursor(mut cursor) => shared.with(|screen| {
            let model = PointerModel {
                width: cursor.width.into(),
                height: cursor.height.into(),
                hot_x: cursor.hot_x.into(),
                hot_y: cursor.hot_y.into(),
            };
            // It is wanted with red first.
            for pixel in cursor.pixels.as_chunks_mut::<PIXEL>().0 {
                pixel.swap(0, 2);
            }
            if cursor.pixels.len() as u64 == model.len() {
                screen.pointer = Some((model, cursor.pixels));
                screen.news.pointer = true;
            }
        }),
        Event::Supports(Feature::Sound) => {
            shared.ears.hush(hand);
            shared.with(|screen| screen.news.state = true);
        }
        Event::Sound(Sound::Samples(samples)) => shared.ears.hear(&samples),
        Event::Bell => shared.with(|screen| screen.news.bell = true),
        Event::Clipboard(Clipboard::Arrived(items)) => {
            let text = items.into_iter().find_map(|item| match item {
                ClipboardItem::Text(text) => Some(text),
                _ => None,
            });
            if let Some(text) = text {
                shared.with(|screen| {
                    screen.clipboard = Some(text);
                    screen.news.clipboard = true;
                });
            }
        }
        Event::Name(name) => shared.with(|screen| {
            screen.name = Some(name).filter(|name| !name.is_empty());
            screen.news.state = true;
        }),
        Event::Lamps(lit) => shared.with(|screen| {
            screen.locks = Some(KeyLocks {
                scroll: lit.scroll_lock,
                num: lit.num_lock,
                caps: lit.caps_lock,
            });
            screen.news.state = true;
        }),
        _ => {}
    }
}
