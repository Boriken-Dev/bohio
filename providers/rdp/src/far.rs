//! The far end while it is connected: what it sends, and what reaches it. All of it happens on the connection's thread.

use std::collections::VecDeque;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use bohio_api::model::{Ending, KeyLocks, PointerModel};
use bohio_api::vocab::{ending, severity};
use ironrdp_cliprdr::pdu::{ClipboardFormatId, FormatDataResponse};
use ironrdp_cliprdr::{CliprdrClient, CliprdrSvcMessages};
use ironrdp_connector::connection_activation::{
    ConnectionActivationFactory, ConnectionActivationState,
};
use ironrdp_core::WriteBuf;
use ironrdp_graphics::image_processing::PixelFormat;
use ironrdp_graphics::pointer::DecodedPointer;
use ironrdp_pdu::input::fast_path::{FastPathInputEvent, KeyboardFlags};
use ironrdp_pdu::input::mouse::PointerFlags;
use ironrdp_pdu::input::mouse_x::PointerXFlags;
use ironrdp_pdu::rdp::server_error_info::{ErrorInfo, ProtocolIndependentCode};
use ironrdp_pdu::rdp::server_notifications::KeyboardIndicators;
use ironrdp_pdu::{Action, PduResult};
use ironrdp_session::image::DecodedImage;
use ironrdp_session::{
    ActiveStage, ActiveStageBuilder, ActiveStageOutput, GracefulDisconnectReason,
};
use ironrdp_tokio::FramedWrite as _;
use tokio::sync::{Notify, mpsc};
use tokio::time::Instant;

use crate::SIDES;
use crate::bounds::Guard;
use crate::clipboard::{self, Heard, Inbox};
use crate::connect::{Connected, Wire};
use crate::graphics::H264;
use crate::input::Hands;
use crate::screen::{Clip, Screen};
use crate::sound::Ears;

/// How long the server may take to read what is written to it.
const WRITE: Duration = Duration::from_secs(30);

/// How long the server may take to set the desktop up anew.
const ACTIVATION: Duration = Duration::from_secs(30);

/// How many events of the keyboard and the pointer go at once. Windows holds 100 of each and drops what comes beyond, from
/// the middle of a text too.
const PORTION: usize = 32;

/// How long after that many the next go.
const PAUSE: Duration = Duration::from_millis(10);

/// How many events wait to go before the session's next wish is looked at.
const HELD: usize = 8192;

/// How many of the events that wait are still sent as the session closes.
const LAST: usize = 1024;

/// How long letting go of the keys and saying goodbye may take.
const GOODBYE: Duration = Duration::from_secs(1);

/// The largest side of a pointer's picture that the protocol has.
const POINTER: u16 = 384;

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the session asks of the thread.
pub(crate) enum Command {
    Input(Vec<FastPathInputEvent>),
    /// The text now on this side's clipboard is to be announced.
    Offer,
    /// The far side's text is wanted.
    Paste,
    Resize(u16, u16),
    Refresh,
}

/// What the thread and the session share. No two of its locks are taken at once, but for `picture` and then `screen`
/// when the desktop gets another size.
pub(crate) struct Shared {
    pub(crate) screen: Mutex<Screen>,
    /// Something in `screen` changed.
    pub(crate) changed: Condvar,
    /// Blue, green, red and a fourth byte that says nothing.
    pub(crate) picture: Mutex<DecodedImage>,
    /// What is held down.
    pub(crate) hands: Mutex<Hands>,
    /// Whoever listens to its sound.
    pub(crate) ears: Ears,
    /// Whether the server drew with what is not decoded here.
    pub(crate) h264: H264,
    /// The session was let go of.
    pub(crate) left: Notify,
}

fn blank(width: u16, height: u16) -> DecodedImage {
    DecodedImage::new(PixelFormat::BgrA32, width, height)
}

impl Shared {
    pub(crate) fn new() -> Self {
        Self {
            screen: Mutex::default(),
            changed: Condvar::new(),
            picture: Mutex::new(blank(0, 0)),
            hands: Mutex::default(),
            ears: Ears::default(),
            h264: H264::default(),
            left: Notify::new(),
        }
    }

    /// Changes the screen and wakes whoever waits for news.
    pub(crate) fn with(&self, change: impl FnOnce(&mut Screen)) {
        change(&mut lock(&self.screen));
        self.changed.notify_all();
    }

    fn resize(&self, width: u16, height: u16) {
        let mut picture = lock(&self.picture);
        *picture = blank(width, height);
        self.with(|screen| screen.resize(width, height));
    }
}

/// Whether a desktop the server sets up may have this size.
fn taken(width: u16, height: u16) -> bool {
    let sides = 1..=*SIDES.end();
    sides.contains(&width) && sides.contains(&height)
}

fn over(why: &str, text: &str) -> Ending {
    Ending {
        why: why.to_owned(),
        text: Some(text.to_owned()),
    }
}

/// Leaves of `events` what can still go as the session closes: the first [`LAST`], and of the rest what lets go of a key
/// or a button.
fn shorten(events: &mut VecDeque<FastPathInputEvent>) {
    let rest = events.split_off(events.len().min(LAST));
    let mut released = Vec::new();
    for event in rest {
        let releases = match &event {
            FastPathInputEvent::KeyboardEvent(flags, _)
            | FastPathInputEvent::UnicodeKeyboardEvent(flags, _) => {
                flags.contains(KeyboardFlags::RELEASE)
            }
            FastPathInputEvent::MouseEvent(mouse) => {
                let buttons = PointerFlags::LEFT_BUTTON
                    | PointerFlags::RIGHT_BUTTON
                    | PointerFlags::MIDDLE_BUTTON_OR_WHEEL;
                mouse.flags.intersects(buttons) && !mouse.flags.contains(PointerFlags::DOWN)
            }
            FastPathInputEvent::MouseEventEx(mouse) => !mouse.flags.contains(PointerXFlags::DOWN),
            _ => false,
        };
        if releases && !released.contains(&event) {
            released.push(event);
        }
    }
    events.extend(released);
}

/// The end of a session for which the server gave its reason.
fn ended(told: ErrorInfo) -> Ending {
    use ProtocolIndependentCode as Code;
    let ErrorInfo::ProtocolIndependentCode(code) = told else {
        return lost(told.description());
    };
    match code {
        Code::LogoffByUser => over(ending::EXITED, "the session was signed out"),
        Code::RpcInitiatedLogoff => over(ending::EXITED, "an administrator signed the session out"),
        Code::RpcInitiatedDisconnect => {
            over(ending::CLOSED, "an administrator disconnected the session")
        }
        Code::RpcInitiatedDisconnectByuser => over(
            ending::CLOSED,
            "it was disconnected from within, and goes on there",
        ),
        Code::DisconnectedByOtherconnection => over(
            ending::CLOSED,
            "somebody connected to the same session from elsewhere",
        ),
        Code::IdleTimeout => over(ending::CLOSED, "nothing was done in it for too long"),
        Code::LogonTimeout => over(
            ending::CLOSED,
            "it was open for as long as the server allows",
        ),
        Code::ServerDeniedConnection => over(ending::REFUSED, "the server refuses the connection"),
        Code::ServerInsufficientPrivileges => over(
            ending::REFUSED,
            "the account may not sign in to this machine from afar",
        ),
        Code::ServerShutdown => over(ending::STOPPED, "the machine is shutting down"),
        Code::ServerReboot => over(ending::STOPPED, "the machine is restarting"),
        Code::SessionLocked => over(ending::CLOSED, "the session was locked"),
        other => lost(other.description()),
    }
}

fn lost(why: impl std::fmt::Display) -> Ending {
    over(ending::LOST, &why.to_string())
}

pub(crate) struct Far {
    framed: Wire,
    stage: ActiveStage,
    guard: Guard,
    activation: ConnectionActivationFactory,
    io_channel: u16,
    user_channel: u16,
    refresh_rect: bool,
    suppress_output: bool,
    inbox: Inbox,
    /// The clipboard channel has asked what there is, before which nothing is announced to it.
    listed: bool,
    sound: Option<bool>,
    /// The events that wait to go, and when the next do.
    waiting: VecDeque<FastPathInputEvent>,
    due: Instant,
}

/// What wakes the thread: a frame, something the session wants, or the time for the next events.
enum Woken<F> {
    Frame(std::io::Result<F>),
    Command(Option<Command>),
    Due,
}

impl Far {
    pub(crate) fn new(connected: Connected, inbox: Inbox, shared: &Shared) -> Self {
        let Connected { framed, result, .. } = connected;
        shared.resize(result.desktop_size.width, result.desktop_size.height);
        let stage = ActiveStageBuilder {
            static_channels: result.static_channels,
            user_channel_id: result.user_channel_id,
            io_channel_id: result.io_channel_id,
            message_channel_id: result.message_channel_id,
            share_id: result.share_id,
            compression_type: result.compression_type,
            enable_server_pointer: result.enable_server_pointer,
            pointer_software_rendering: result.pointer_software_rendering,
        }
        .build();
        Self {
            framed,
            stage,
            guard: Guard::new(result.io_channel_id),
            activation: result.activation_factory,
            io_channel: result.io_channel_id,
            user_channel: result.user_channel_id,
            refresh_rect: result.refresh_rect_support,
            suppress_output: result.suppress_output_support,
            inbox,
            listed: false,
            sound: None,
            waiting: VecDeque::new(),
            due: Instant::now(),
        }
    }

    /// Serves the connection until it ends, which the answer says why.
    pub(crate) async fn attend(
        &mut self,
        shared: &Shared,
        commands: &mut mpsc::Receiver<Command>,
    ) -> Ending {
        loop {
            let woken = tokio::select! {
                frame = self.framed.read_pdu() => Woken::Frame(frame),
                command = commands.recv(), if self.waiting.len() < HELD => Woken::Command(command),
                () = tokio::time::sleep_until(self.due), if !self.waiting.is_empty() => Woken::Due,
            };
            let done = match woken {
                Woken::Frame(Ok((action, frame))) => self.frame(shared, action, &frame).await,
                Woken::Frame(Err(why)) => Err(lost(format!("the connection broke: {why}"))),
                Woken::Command(Some(command)) => self.command(shared, command).await,
                Woken::Command(None) => Err(over(ending::CLOSED, "the session was closed")),
                Woken::Due => self.portion(shared).await,
            };
            if let Err(ending) = done {
                return ending;
            }
            if let Err(ending) = self.after(shared).await {
                return ending;
            }
        }
    }

    /// Lets go of everything that is held down and says goodbye, as far as the server still takes it.
    pub(crate) async fn leave(&mut self, shared: &Shared, commands: &mut mpsc::Receiver<Command>) {
        // What the session holds down counts on these having gone.
        while let Ok(command) = commands.try_recv() {
            if let Command::Input(more) = command {
                self.waiting.extend(more);
            }
        }
        shorten(&mut self.waiting);
        self.waiting.extend(lock(&shared.hands).let_go());
        let goodbye = async {
            while !self.waiting.is_empty() {
                tokio::time::sleep_until(self.due).await;
                self.portion(shared).await?;
            }
            let outputs = self.stage.graceful_shutdown().map_err(lost)?;
            for output in outputs {
                if let ActiveStageOutput::ResponseFrame(frame) = output {
                    self.send(&frame).await?;
                }
            }
            Ok::<_, Ending>(())
        };
        // There is nobody left to tell of a failure.
        let _ = tokio::time::timeout(GOODBYE, goodbye).await;
    }

    async fn send(&mut self, frame: &[u8]) -> Result<(), Ending> {
        if frame.is_empty() {
            return Ok(());
        }
        tokio::time::timeout(WRITE, self.framed.write_all(frame))
            .await
            .map_err(|_| lost("the server takes nothing any more"))?
            .map_err(|why| lost(format!("the connection broke: {why}")))
    }

    async fn frame(&mut self, shared: &Shared, action: Action, frame: &[u8]) -> Result<(), Ending> {
        self.guard.check(action, frame).map_err(lost)?;
        let outputs = {
            let mut picture = lock(&shared.picture);
            let outputs =
                self.stage
                    .process(&mut picture, action, frame, self.framed.last_read_at());
            // The graphics pipeline gives the picture another size by itself, with no new setting up.
            if let Some((width, height)) = self.stage.take_graphics_output_reset() {
                if !taken(width, height) {
                    return Err(lost("it has a desktop of a size that is not taken"));
                }
                shared.with(|screen| screen.resize(width, height));
            }
            outputs
        };
        if shared.h264.arrived() {
            return Err(lost(
                "the server drew with H.264, which is not decoded here; the setting `graphics` turns its channel off",
            ));
        }
        let outputs =
            outputs.map_err(|why| lost(format!("the server sent what cannot be read: {why}")))?;
        self.outputs(shared, outputs).await
    }

    /// Sends the next of the events that wait.
    async fn portion(&mut self, shared: &Shared) -> Result<(), Ending> {
        let count = self.waiting.len().min(PORTION);
        let events: Vec<_> = self.waiting.drain(..count).collect();
        self.due = Instant::now() + PAUSE;
        self.input(shared, &events).await
    }

    async fn input(
        &mut self,
        shared: &Shared,
        events: &[FastPathInputEvent],
    ) -> Result<(), Ending> {
        let outputs = {
            let mut picture = lock(&shared.picture);
            self.stage.process_fastpath_input(&mut picture, events)
        };
        for output in outputs.map_err(lost)? {
            if let ActiveStageOutput::ResponseFrame(frame) = output {
                self.send(&frame).await?;
            }
        }
        Ok(())
    }

    async fn outputs(
        &mut self,
        shared: &Shared,
        outputs: Vec<ActiveStageOutput>,
    ) -> Result<(), Ending> {
        for output in outputs {
            match output {
                ActiveStageOutput::ResponseFrame(frame) => self.send(&frame).await?,
                ActiveStageOutput::GraphicsUpdate(part) => shared.with(|screen| {
                    screen.updated(part.left, part.top, part.right, part.bottom);
                }),
                ActiveStageOutput::PointerDefault => point(shared, None),
                ActiveStageOutput::PointerHidden => point(shared, Some(hidden())),
                ActiveStageOutput::PointerBitmap(pointer) => {
                    if let Some(picture) = pictured(&pointer) {
                        point(shared, Some(picture));
                    }
                }
                ActiveStageOutput::KeyboardIndicators(lit) => shared.with(|screen| {
                    screen.locks = Some(KeyLocks {
                        caps: lit.contains(KeyboardIndicators::CAPS_LOCK),
                        num: lit.contains(KeyboardIndicators::NUM_LOCK),
                        scroll: lit.contains(KeyboardIndicators::SCROLL_LOCK),
                    });
                    screen.news.state = true;
                }),
                ActiveStageOutput::PlaySound(_) => shared.with(|screen| screen.news.bell = true),
                ActiveStageOutput::DeactivateAll => self.reactivate(shared).await?,
                ActiveStageOutput::Terminate(reason) => {
                    if let Some(told) = self.stage.take_server_error_info() {
                        return Err(ended(told));
                    }
                    let why = match reason {
                        GracefulDisconnectReason::Other(_) => ending::LOST,
                        _ => ending::EXITED,
                    };
                    return Err(over(why, &reason.description()));
                }
                ActiveStageOutput::ServerRedirection(_) => {
                    return Err(lost(
                        "it sends this client on to another machine, which is not supported",
                    ));
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// The server sets the desktop up anew, as it does for another size or when somebody signs in to the session.
    async fn reactivate(&mut self, shared: &Shared) -> Result<(), Ending> {
        let mut sequence = self.activation.create();
        let framed = &mut self.framed;
        let activated = async {
            let mut buffer = WriteBuf::new();
            loop {
                ironrdp_tokio::single_sequence_step(framed, &mut sequence, &mut buffer)
                    .await
                    .map_err(lost)?;
                if let ConnectionActivationState::Finalized {
                    desktop_size,
                    share_id,
                    static_channel_chunk_size,
                    enable_server_pointer,
                    pointer_software_rendering,
                    ..
                } = sequence.connection_activation_state()
                {
                    return Ok::<_, Ending>((
                        desktop_size,
                        share_id,
                        static_channel_chunk_size,
                        enable_server_pointer,
                        pointer_software_rendering,
                    ));
                }
            }
        };
        let (size, share, chunk, server_pointer, software) =
            tokio::time::timeout(ACTIVATION, activated)
                .await
                .map_err(|_| lost("the server did not finish setting the desktop up"))??;
        if !taken(size.width, size.height) {
            return Err(lost("it has a desktop of a size that is not taken"));
        }
        if !self.stage.reactivate(
            self.io_channel,
            self.user_channel,
            share,
            server_pointer,
            software,
            chunk,
        ) {
            return Err(lost("the desktop could not be set up anew"));
        }
        self.guard = Guard::new(self.io_channel);
        shared.resize(size.width, size.height);
        self.redraw(shared).await
    }

    /// Asks the server for the whole picture, where it takes such a wish.
    async fn redraw(&mut self, shared: &Shared) -> Result<(), Ending> {
        if !self.refresh_rect && !self.suppress_output {
            return Ok(());
        }
        let (width, height) = {
            let picture = lock(&shared.picture);
            (picture.width(), picture.height())
        };
        let frames = self
            .stage
            .request_full_redraw(width, height, self.refresh_rect, self.suppress_output)
            .map_err(lost)?;
        for frame in frames {
            self.send(&frame).await?;
        }
        Ok(())
    }

    async fn command(&mut self, shared: &Shared, command: Command) -> Result<(), Ending> {
        match command {
            Command::Input(events) => {
                self.waiting.extend(events);
                Ok(())
            }
            Command::Offer => {
                if self.listed {
                    self.announce(shared).await?;
                }
                Ok(())
            }
            Command::Paste => {
                let asked = self
                    .clipboard(|channel| channel.initiate_paste(ClipboardFormatId::CF_UNICODETEXT))
                    .await?;
                if !asked {
                    shared.with(|screen| screen.clipboard = Clip::Empty);
                }
                Ok(())
            }
            Command::Resize(width, height) => {
                // None while the channel is not open, which the state says.
                let Some(encoded) =
                    self.stage
                        .encode_resize(width.into(), height.into(), None, None)
                else {
                    return Ok(());
                };
                let frame = encoded.map_err(lost)?;
                self.send(&frame).await
            }
            Command::Refresh => self.redraw(shared).await,
        }
    }

    /// Sends on the clipboard channel what `make` has for it, and answers whether it had something.
    async fn clipboard(
        &mut self,
        make: impl FnOnce(&mut CliprdrClient) -> PduResult<CliprdrSvcMessages<ironrdp_cliprdr::Client>>,
    ) -> Result<bool, Ending> {
        let Some(channel) = self.stage.get_svc_processor_mut::<CliprdrClient>() else {
            return Ok(false);
        };
        // A channel that is not ready refuses, and then there is nothing to send.
        let Ok(messages) = make(channel) else {
            return Ok(false);
        };
        let frame = self
            .stage
            .process_svc_processor_messages(messages)
            .map_err(lost)?;
        self.send(&frame).await?;
        Ok(true)
    }

    /// Tells the far side whether there is text here for it.
    async fn announce(&mut self, shared: &Shared) -> Result<(), Ending> {
        let text = matches!(lock(&shared.screen).clipboard, Clip::Held(_));
        self.clipboard(|channel| channel.initiate_copy(&clipboard::formats(text)))
            .await?;
        Ok(())
    }

    /// What the channels heard meanwhile, and what has become true of them.
    async fn after(&mut self, shared: &Shared) -> Result<(), Ending> {
        for heard in self.inbox.take() {
            match heard {
                Heard::ListWanted => {
                    self.listed = true;
                    self.announce(shared).await?;
                }
                Heard::Offered { text } => shared.with(|screen| {
                    screen.clipboard = if text { Clip::There } else { Clip::Empty };
                    screen.news.clipboard = true;
                }),
                Heard::Wanted { text } => {
                    let held = match &lock(&shared.screen).clipboard {
                        Clip::Held(held) if text => Some(clipboard::outgoing(held)),
                        _ => None,
                    };
                    let response = match &held {
                        Some(held) => FormatDataResponse::new_unicode_string(held),
                        None => FormatDataResponse::new_error(),
                    };
                    self.clipboard(|channel| channel.submit_format_data(response))
                        .await?;
                }
                Heard::Arrived(text) => shared.with(|screen| {
                    // Something newer may have been put there since it was asked for.
                    if screen.clipboard == Clip::Awaited {
                        screen.clipboard = text.map_or(Clip::Empty, Clip::Held);
                    }
                }),
            }
        }
        let resizable = self.stage.display_control_ready() == Some(true);
        let sound = shared.ears.agreed();
        let newly_silent = sound == Some(false) && self.sound != sound;
        let changed = self.sound != sound || lock(&shared.screen).resizable != resizable;
        self.sound = sound;
        if changed {
            shared.with(|screen| {
                screen.resizable = resizable;
                screen.news.state = true;
                if newly_silent {
                    screen.notice(
                        severity::WARNING,
                        "sound_format",
                        "The machine has no sound in a form that is taken here.",
                    );
                }
            });
        }
        Ok(())
    }
}

fn point(shared: &Shared, pointer: Option<(PointerModel, Vec<u8>)>) {
    shared.with(|screen| {
        screen.pointer = pointer;
        screen.news.pointer = true;
    });
}

fn hidden() -> (PointerModel, Vec<u8>) {
    let none = PointerModel {
        width: 0,
        height: 0,
        hot_x: 0,
        hot_y: 0,
    };
    (none, Vec::new())
}

/// The picture of a pointer, when its size is one a pointer has and its bytes are those of that size.
fn pictured(pointer: &DecodedPointer) -> Option<(PointerModel, Vec<u8>)> {
    if pointer.width == 0 || pointer.height == 0 {
        return Some(hidden());
    }
    let model = PointerModel {
        width: pointer.width.into(),
        height: pointer.height.into(),
        hot_x: pointer.hotspot_x.into(),
        hot_y: pointer.hotspot_y.into(),
    };
    let fits = pointer.width <= POINTER
        && pointer.height <= POINTER
        && pointer.bitmap_data.len() as u64 == model.len();
    fits.then(|| (model, pointer.bitmap_data.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_waits_as_a_session_closes_lets_go_of_every_key() {
        let key = |flags, code| FastPathInputEvent::KeyboardEvent(flags, code);
        let down = KeyboardFlags::empty();
        let mut events = VecDeque::from([key(down, 0x2A)]);
        for _ in 0..LAST {
            events.push_back(key(down, 0x1E));
            events.push_back(key(KeyboardFlags::RELEASE, 0x1E));
        }
        events.push_back(key(KeyboardFlags::RELEASE, 0x2A));
        shorten(&mut events);
        assert_eq!(events.len(), LAST + 2);
        assert_eq!(events.pop_back(), Some(key(KeyboardFlags::RELEASE, 0x2A)));
        assert_eq!(events.pop_back(), Some(key(KeyboardFlags::RELEASE, 0x1E)));
    }

    #[test]
    fn the_servers_reason_says_how_a_session_ended() {
        let of = |code: u32| ended(ErrorInfo::from(code));
        for (code, why) in [
            (0x0C, ending::EXITED),
            (0x02, ending::EXITED),
            (0x05, ending::CLOSED),
            (0x0B, ending::CLOSED),
            (0x09, ending::REFUSED),
            (0x1A, ending::STOPPED),
            (0x06, ending::LOST),
            (0x10C9, ending::LOST),
            (0xFFFF_FF00, ending::LOST),
        ] {
            let ended = of(code);
            assert_eq!(ended.why, why, "{code:#x}");
            assert!(ended.text.is_some_and(|text| !text.is_empty()));
        }
    }
}
