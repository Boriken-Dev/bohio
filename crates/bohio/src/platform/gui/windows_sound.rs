//! What a Windows computer plays: a loopback capture of the default output device, never of a microphone.
//!
//! This module is one of the files that hold `unsafe`.

#![allow(unsafe_code)]

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use bohio_x11::GuiError;
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_LOOPBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioCaptureClient,
    IAudioClient, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, WAVE_FORMAT_PCM,
    WAVEFORMATEX, eConsole, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize,
};
use windows::core::Result;

use super::heard::{CHANNELS, FRAME, Heard, Listener, RATE};

/// How often what was played is fetched.
const FETCH: Duration = Duration::from_millis(10);
/// How often it looks whether the sound goes to another device, or whether there is one again.
const LOOK: Duration = Duration::from_secs(1);
/// What the device keeps for a fetch that comes late, in units of 100 ns: a fifth of a second.
const KEPT: i64 = 2_000_000;

/// COM, on the calling thread until dropped.
struct Com {
    ours: bool,
}

impl Com {
    fn begin() -> Self {
        // SAFETY: a plain call, balanced by `drop` when it succeeds. It fails on a thread that has COM in its other mode,
        // where the calls below work as well.
        let ours = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
        Self { ours }
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.ours {
            // SAFETY: balances the call that succeeded in `begin`, on the same thread.
            unsafe { CoUninitialize() };
        }
    }
}

/// The device programs play to when they name none.
fn output(_: &Com) -> Result<IMMDevice> {
    // SAFETY: plain calls, with COM on this thread as the argument shows.
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        devices.GetDefaultAudioEndpoint(eRender, eConsole)
    }
}

fn id_of(device: &IMMDevice) -> Result<Vec<u16>> {
    // SAFETY: the name ends with a NUL and is freed once, after it was copied.
    unsafe {
        let name = device.GetId()?;
        let copied = name.as_wide().to_vec();
        CoTaskMemFree(Some(name.0.cast()));
        Ok(copied)
    }
}

/// One device's capture, running until dropped.
struct Tap {
    device: Vec<u16>,
    client: IAudioClient,
    capture: IAudioCaptureClient,
}

impl Tap {
    fn open(com: &Com) -> Result<Self> {
        let device = output(com)?;
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: CHANNELS,
            nSamplesPerSec: RATE,
            nAvgBytesPerSec: RATE * FRAME as u32,
            nBlockAlign: FRAME as u16,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        // SAFETY: plain calls, with COM on this thread as the argument shows; `format` outlives the call that reads it.
        unsafe {
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK
                    | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                    | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                KEPT,
                0,
                &raw const format,
                None,
            )?;
            let capture = client.GetService()?;
            client.Start()?;
            Ok(Self {
                device: id_of(&device)?,
                client,
                capture,
            })
        }
    }

    /// Gives `heard` everything that was played since the last call.
    fn fetch(&self, heard: &Heard) -> Result<()> {
        // SAFETY: the buffer is `frames` frames of the format it was opened with, and is not looked at after its release.
        unsafe {
            while self.capture.GetNextPacketSize()? > 0 {
                let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
                self.capture.GetBuffer(
                    &raw mut data,
                    &raw mut frames,
                    &raw mut flags,
                    None,
                    None,
                )?;
                let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
                let piece = if silent || data.is_null() || frames == 0 {
                    Vec::new()
                } else {
                    std::slice::from_raw_parts(data, frames as usize * FRAME).to_vec()
                };
                self.capture.ReleaseBuffer(frames)?;
                heard.give(frames.into(), piece);
            }
        }
        Ok(())
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        // SAFETY: a plain call on a client that was started.
        let _ = unsafe { self.client.Stop() };
    }
}

/// Fetches until `stop`, from whatever device the sound goes to.
fn run(com: &Com, first: Tap, heard: &Heard, stop: &AtomicBool) {
    let mut tap = Some(first);
    let mut looked = Instant::now();
    while !stop.load(Ordering::Acquire) {
        thread::sleep(FETCH);
        // A device that was unplugged fails here.
        if tap.as_ref().is_some_and(|tap| tap.fetch(heard).is_err()) {
            tap = None;
        }
        if looked.elapsed() >= LOOK {
            looked = Instant::now();
            let now = output(com).and_then(|device| id_of(&device)).ok();
            if tap.as_ref().map(|tap| &tap.device) != now.as_ref() {
                // Stopped before the next one starts, so nothing is heard twice.
                drop(tap.take());
                tap = Tap::open(com).ok();
            }
        }
    }
}

/// The thread that captures, ended and joined when dropped.
pub(super) struct Capture {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// There is a device whose sound can be heard.
pub(super) fn is_there() -> bool {
    output(&Com::begin()).is_ok()
}

/// Listens to what the computer plays from now on.
pub(super) fn listen() -> std::result::Result<Listener<Capture>, GuiError> {
    let failed = |error: &dyn std::fmt::Display| {
        GuiError::unavailable(format!("the sound cannot be captured: {error}"))
    };
    let heard = Arc::new(Heard::new());
    let stop = Arc::new(AtomicBool::new(false));
    let (say, said) = mpsc::channel();
    let thread = thread::Builder::new()
        .name("bohio-sound".to_owned())
        .spawn({
            let (heard, stop) = (Arc::clone(&heard), Arc::clone(&stop));
            move || {
                let com = Com::begin();
                match Tap::open(&com) {
                    Ok(tap) => {
                        let _ = say.send(Ok(()));
                        run(&com, tap, &heard, &stop);
                    }
                    Err(error) => {
                        let _ = say.send(Err(error));
                    }
                }
            }
        })
        .map_err(|error| failed(&error))?;
    let capture = Capture {
        stop,
        thread: Some(thread),
    };
    match said.recv() {
        Ok(Ok(())) => Ok(Listener {
            heard,
            _capture: capture,
        }),
        Ok(Err(error)) => Err(failed(&error)),
        Err(error) => Err(failed(&error)),
    }
}

#[cfg(test)]
mod tests {
    use bohio_api::SoundSession;
    use windows::Win32::Media::Audio::IAudioRenderClient;

    use super::*;

    /// Plays a second of silence, which is nothing to hear, and counts what comes back. It opens the computer's own output
    /// device, so it runs only when it is asked for.
    #[test]
    fn what_is_played_comes_back() {
        if std::env::var("BOHIO_TEST_GUI_LIVE").as_deref() != Ok("1") {
            println!("SKIPPED: it needs BOHIO_TEST_GUI_LIVE=1 and an output device");
            return;
        }
        let com = Com::begin();
        assert!(is_there());
        let listener = listen().expect("it listens");
        // SAFETY: plain calls with COM on this thread; the buffer is released as silence and never written.
        unsafe {
            let device = output(&com).expect("a device");
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None).expect("a client");
            let format = client.GetMixFormat().expect("its format");
            client
                .Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 10_000_000, 0, format, None)
                .expect("a stream");
            CoTaskMemFree(Some(format.cast()));
            let player: IAudioRenderClient = client.GetService().expect("a player");
            let frames = client.GetBufferSize().expect("a size");
            player.GetBuffer(frames).expect("a buffer");
            player
                .ReleaseBuffer(frames, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)
                .expect("silence");
            client.Start().expect("it plays");
            thread::sleep(Duration::from_millis(700));
            client.Stop().expect("it stops");
        }
        let heard = listener.read(0).expect("read");
        let frames: u64 = heard.packets.iter().map(|packet| packet.frames).sum();
        assert!(frames > u64::from(RATE) / 4, "{frames} frames came back");
        assert!(heard.ended.is_none());
        for packet in &heard.packets {
            let bytes = packet.data.0.len() as u64;
            assert!(bytes == 0 || bytes == packet.frames * FRAME as u64);
        }
        let started = Instant::now();
        drop(listener);
        assert!(started.elapsed() < Duration::from_secs(1));
    }
}
