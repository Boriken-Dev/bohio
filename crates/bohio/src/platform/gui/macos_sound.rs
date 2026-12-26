//! What a Mac plays: ScreenCaptureKit's own sound capture, under the Screen Recording permission the pictures need too.
//! Never a microphone, and never what this process plays itself.
//!
//! This module holds `unsafe`: every call is an Objective-C method its binding declares unsafe (see
//! `tests/unsafe_files.rs`).

#![allow(unsafe_code)]

use std::ptr::NonNull;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use block2::RcBlock;
use bohio_api::model::Ending;
use bohio_api::{SoundSession, vocab};
use bohio_x11::GuiError;
use dispatch2::DispatchQueue;
use guatiao::library::Object;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread as _, DefinedClass as _, define_class, msg_send};
use objc2_core_audio_types::{
    kAudioFormatFlagIsFloat, kAudioFormatFlagIsNonInterleaved, kAudioFormatLinearPCM,
};
use objc2_core_media::{CMAudioFormatDescriptionGetStreamBasicDescription, CMSampleBuffer};
use objc2_foundation::{NSArray, NSError};
use objc2_screen_capture_kit::{
    SCContentFilter, SCShareableContent, SCStream, SCStreamConfiguration, SCStreamDelegate,
    SCStreamOutput, SCStreamOutputType, SCWindow,
};

use super::heard::{CHANNELS, Heard, Listener, RATE};
use super::mac_rules::{Floats, samples_of};
use super::macos::failure;

/// The most bytes of one piece; the system gives a fiftieth of a second.
const PIECE: usize = 1024 * 1024;

define_class!(
    // SAFETY: NSObject asks nothing of a class made from it, and `Ear` has no `Drop`.
    #[unsafe(super(NSObject))]
    #[ivars = Arc<Heard>]
    struct Ear;

    // SAFETY: its superclass is NSObject.
    unsafe impl NSObjectProtocol for Ear {}

    // SAFETY: the method has the selector and the types the protocol gives it.
    unsafe impl SCStreamOutput for Ear {
        // SAFETY: as for the protocol.
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn came(&self, _: &SCStream, piece: &CMSampleBuffer, kind: SCStreamOutputType) {
            if kind == SCStreamOutputType::Audio
                && let Some((frames, data)) = samples(piece)
            {
                self.ivars().give(frames, data);
            }
        }
    }

    // SAFETY: the method has the selector and the types the protocol gives it.
    unsafe impl SCStreamDelegate for Ear {
        // SAFETY: as for the protocol.
        #[unsafe(method(stream:didStopWithError:))]
        fn stopped(&self, _: &SCStream, error: &NSError) {
            self.ivars().end(Ending {
                why: vocab::ending::LOST.to_owned(),
                text: Some(error.localizedDescription().to_string()),
            });
        }
    }
);

impl Ear {
    fn new(heard: Arc<Heard>) -> Retained<Self> {
        let ear = Self::alloc().set_ivars(heard);
        // SAFETY: `init` of NSObject, on an object just allocated with its fields set.
        unsafe { msg_send![super(ear), init] }
    }
}

/// The frames of a piece as this node's samples; `None` for one that cannot be read.
fn samples(piece: &CMSampleBuffer) -> Option<(u64, Vec<u8>)> {
    // SAFETY: plain reads of a buffer the system lends for the call; the description lives as long as `format`.
    let (block, layout) = unsafe {
        let format = piece.format_description()?;
        let layout = CMAudioFormatDescriptionGetStreamBasicDescription(&format).as_ref()?;
        (piece.data_buffer()?, *layout)
    };
    if layout.mFormatID != kAudioFormatLinearPCM
        || layout.mFormatFlags & kAudioFormatFlagIsFloat == 0
        || layout.mBitsPerChannel != 32
    {
        return None;
    }
    // SAFETY: a plain read of the block's length.
    let length = unsafe { block.data_length() };
    if length == 0 || length > PIECE {
        return None;
    }
    let mut bytes = vec![0_u8; length];
    // SAFETY: the block has `length` bytes, and so has `bytes`, which nothing else holds.
    let copied =
        unsafe { block.copy_data_bytes(0, length, NonNull::new(bytes.as_mut_ptr())?.cast()) };
    if copied != 0 {
        return None;
    }
    let floats = Floats {
        channels: usize::try_from(layout.mChannelsPerFrame).ok()?,
        planar: layout.mFormatFlags & kAudioFormatFlagIsNonInterleaved != 0,
    };
    samples_of(&bytes, floats)
}

/// A capture that runs until this is dropped.
struct Capture {
    stream: Retained<SCStream>,
    /// The stream does not keep its delegate.
    _ear: Retained<Ear>,
}

// SAFETY: a stream takes calls from any thread, as its own completion handlers come on queues of the system; an `Ear` holds
// an `Arc<Heard>`, which is `Send` and `Sync`; and the reference counts of both are atomic.
unsafe impl Send for Capture {}
// SAFETY: as for `Send`; and nothing here is reached through a shared `Capture`.
unsafe impl Sync for Capture {}

impl Drop for Capture {
    fn drop(&mut self) {
        // SAFETY: a stream that has not begun or has ended already answers with an error, which nobody waits for.
        unsafe { self.stream.stopCaptureWithCompletionHandler(None) };
    }
}

type Begun = Result<Capture, GuiError>;

/// Makes the capture for the display the content lists first, and sends it once it runs. The sound is the computer's,
/// whichever display it is.
fn on_content(
    content: *mut SCShareableContent,
    error: *mut NSError,
    heard: &Arc<Heard>,
    out: mpsc::Sender<Begun>,
) {
    // SAFETY: the system passes a valid SCShareableContent or null; it is only read while the handler runs.
    let Some(content) = (unsafe { content.as_ref() }) else {
        let _ = out.send(Err(failure(error)));
        return;
    };
    // SAFETY: a plain property read.
    let Some(display) = unsafe { content.displays() }.firstObject() else {
        let _ = out.send(Err(GuiError::unavailable(
            "this Mac has no display, which its sound capture needs",
        )));
        return;
    };
    let nothing: Retained<NSArray<SCWindow>> = NSArray::new();
    let ear = Ear::new(Arc::clone(heard));
    let queue = DispatchQueue::new("bohio.sound", None);
    // SAFETY: the filter is made from a display ScreenCaptureKit listed and an empty list of windows to leave out; the
    // pictures nobody takes are as small and as rare as they can be; the queue is serial, and `Ear` may be called on any.
    let made = unsafe {
        let filter = SCContentFilter::initWithDisplay_excludingWindows(
            SCContentFilter::alloc(),
            &display,
            &nothing,
        );
        let wanted = SCStreamConfiguration::new();
        wanted.setWidth(2);
        wanted.setHeight(2);
        wanted.setCapturesAudio(true);
        wanted.setExcludesCurrentProcessAudio(true);
        wanted.setSampleRate(isize::try_from(RATE).unwrap_or(48_000));
        wanted.setChannelCount(isize::from(CHANNELS.cast_signed()));
        let stream = SCStream::initWithFilter_configuration_delegate(
            SCStream::alloc(),
            &filter,
            &wanted,
            Some(ProtocolObject::from_ref(&*ear)),
        );
        stream
            .addStreamOutput_type_sampleHandlerQueue_error(
                ProtocolObject::from_ref(&*ear),
                SCStreamOutputType::Audio,
                Some(&queue),
            )
            .map(|()| Capture { stream, _ear: ear })
    };
    let capture = match made {
        Ok(capture) => capture,
        Err(error) => {
            let error = GuiError::unavailable(format!(
                "the sound cannot be captured: {}",
                error.localizedDescription()
            ));
            let _ = out.send(Err(error));
            return;
        }
    };
    let stream = capture.stream.clone();
    let capture = Mutex::new(Some(capture));
    let begun = RcBlock::new(move |error: *mut NSError| {
        let capture = capture.lock().ok().and_then(|mut capture| capture.take());
        let answer = match capture {
            Some(capture) if error.is_null() => Ok(capture),
            _ => Err(failure(error)),
        };
        // A capture nobody waits for any more comes back and ends here.
        let _ = out.send(answer);
    });
    // SAFETY: the system copies the block and calls it once, on a queue of its own; what it captured is `Send`.
    unsafe { stream.startCaptureWithCompletionHandler(Some(&begun)) };
}

/// Whether this Mac's system can capture sound; the permission is asked when somebody listens.
pub(super) fn is_there() -> bool {
    AnyClass::get(c"SCScreenshotManager").is_some()
}

/// Listens to what the Mac plays from now on.
pub(super) fn listen(wait: Duration) -> Result<Object<dyn SoundSession>, GuiError> {
    if !is_there() {
        return Err(GuiError::unavailable(
            "capturing the sound needs macOS 14 or later",
        ));
    }
    let heard = Arc::new(Heard::new());
    let (sender, receiver) = mpsc::channel::<Begun>();
    let handler = {
        let heard = Arc::clone(&heard);
        RcBlock::new(
            move |content: *mut SCShareableContent, error: *mut NSError| {
                on_content(content, error, &heard, sender.clone());
            },
        )
    };
    // SAFETY: the system copies the block and calls it on a queue of its own; what it captured is `Send`.
    unsafe { SCShareableContent::getShareableContentWithCompletionHandler(&handler) };
    let capture = match receiver.recv_timeout(wait) {
        Ok(begun) => begun?,
        Err(RecvTimeoutError::Timeout) => {
            return Err(GuiError::unavailable(
                "the sound capture did not answer in time",
            ));
        }
        Err(RecvTimeoutError::Disconnected) => {
            return Err(GuiError::io("the sound capture ended before it began"));
        }
    };
    Ok(Listener {
        heard,
        _capture: capture,
    }
    .into_object())
}
