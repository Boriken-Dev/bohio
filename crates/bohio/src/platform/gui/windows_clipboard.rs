//! The Windows clipboard: its text, and its content as MIME types.
//!
//! This module is one of the files that hold `unsafe`.

#![allow(unsafe_code)]

use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
use windows::Win32::System::DataExchange::{
    CloseClipboard, CountClipboardFormats, EmptyClipboard, GetClipboardData,
    IsClipboardFormatAvailable, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::Ole::CF_UNICODETEXT;

use super::session;
use bohio_x11::GuiError;

const TEXT: u32 = CF_UNICODETEXT.0 as u32;

fn io(what: &str, error: &windows::core::Error) -> GuiError {
    GuiError::io(format!("{what}: {error}"))
}

/// How long the clipboard waits before it is opened again while another program holds it open.
const RETRY: Duration = Duration::from_millis(10);

/// The clipboard, open for the calling thread until dropped.
struct Clipboard;

impl Clipboard {
    /// Opens it, trying again for up to `wait` while another program holds it. While the screen is locked nobody can.
    fn open(wait: Duration) -> Result<Self, GuiError> {
        let start = Instant::now();
        loop {
            // SAFETY: a plain call; no window owns the clipboard while it is open.
            match unsafe { OpenClipboard(None) } {
                Ok(()) => return Ok(Self),
                Err(error) if start.elapsed() >= wait => {
                    return Err(GuiError::unavailable(format!(
                        "another program holds the clipboard: {error}"
                    )));
                }
                Err(_) if super::windows::is_locked() == Some(true) => {
                    return Err(GuiError::unavailable(
                        "the clipboard cannot be used while the screen is locked",
                    ));
                }
                Err(_) => thread::sleep(RETRY),
            }
        }
    }

    #[allow(
        clippy::unused_self,
        reason = "the call is about the clipboard this value holds open"
    )]
    fn is_empty(&self) -> bool {
        // SAFETY: a plain call.
        unsafe { CountClipboardFormats() == 0 }
    }

    /// Gives the block it holds as `format` to `read`; an error for one of more than `limit` bytes.
    fn read<T>(
        &self,
        format: u32,
        limit: usize,
        read: impl FnOnce(&[u8]) -> T,
    ) -> Result<T, GuiError> {
        // SAFETY: the clipboard is open for the calling thread, as `self` shows. The block is `GlobalSize` bytes long, stays
        // as it is while it is locked, and nothing keeps a reference to it past `read`.
        unsafe {
            let handle =
                GetClipboardData(format).map_err(|error| io("reading the clipboard", &error))?;
            let memory = HGLOBAL(handle.0);
            let length = GlobalSize(memory);
            if length > limit {
                return Err(GuiError::bad_request(
                    "the clipboard holds more than this host reads",
                ));
            }
            let pointer = GlobalLock(memory);
            if pointer.is_null() {
                return Err(GuiError::io("the clipboard's memory could not be locked"));
            }
            let answer = read(std::slice::from_raw_parts(pointer.cast::<u8>(), length));
            let _ = GlobalUnlock(memory);
            Ok(answer)
        }
    }

    /// Replaces everything it holds by `blocks`, which are one content in several formats.
    fn replace(&self, blocks: &[(u32, Vec<u8>)]) -> Result<(), GuiError> {
        // SAFETY: the clipboard is open for the calling thread, as `self` shows.
        unsafe { EmptyClipboard() }.map_err(|error| io("emptying the clipboard", &error))?;
        blocks
            .iter()
            .try_for_each(|(format, block)| self.put(*format, block))
    }

    #[allow(
        clippy::unused_self,
        reason = "the call is about the clipboard this value holds open"
    )]
    fn put(&self, format: u32, block: &[u8]) -> Result<(), GuiError> {
        // SAFETY: the memory is `block.len()` bytes long, at least one, and written inside its length; it is the clipboard's
        // once `SetClipboardData` succeeds, and freed here when it does not.
        unsafe {
            let memory = GlobalAlloc(GMEM_MOVEABLE, block.len().max(1))
                .map_err(|error| io("allocating the clipboard's memory", &error))?;
            let pointer = GlobalLock(memory);
            if pointer.is_null() {
                let _ = GlobalFree(Some(memory));
                return Err(GuiError::io("the clipboard's memory could not be locked"));
            }
            std::ptr::copy_nonoverlapping(block.as_ptr(), pointer.cast::<u8>(), block.len());
            let _ = GlobalUnlock(memory);
            if let Err(error) = SetClipboardData(format, Some(HANDLE(memory.0))) {
                let _ = GlobalFree(Some(memory));
                return Err(io("writing the clipboard", &error));
            }
        }
        Ok(())
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        // SAFETY: the clipboard was opened by `open` on this thread.
        let _ = unsafe { CloseClipboard() };
    }
}

fn has(format: u32) -> bool {
    // SAFETY: a plain call.
    unsafe { IsClipboardFormatAvailable(format) }.is_ok()
}

fn text_of(block: &[u8]) -> String {
    let units: Vec<u16> = block
        .as_chunks()
        .0
        .iter()
        .map(|unit| u16::from_le_bytes(*unit))
        .collect();
    session::text_of_clipboard(&units)
}

fn block_of(text: &str) -> Result<Vec<u8>, GuiError> {
    let units = session::clipboard_of_text(text)?;
    Ok(units.into_iter().flat_map(u16::to_le_bytes).collect())
}

/// The clipboard's text, when it is not longer than `limit` bytes; empty for an empty clipboard.
pub(super) fn text(wait: Duration, limit: usize) -> Result<String, GuiError> {
    let clipboard = Clipboard::open(wait)?;
    if clipboard.is_empty() {
        return Ok(String::new());
    }
    if !has(TEXT) {
        return Err(GuiError::unavailable("the clipboard holds no text"));
    }
    // Every UTF-16 unit is at least one byte of UTF-8: more units than the limit are more bytes than it.
    let most = limit.saturating_add(1).saturating_mul(2);
    clipboard.read(TEXT, most, text_of)
}

/// Replaces what the clipboard holds by `text`.
pub(super) fn set_text(text: &str, wait: Duration) -> Result<(), GuiError> {
    let block = block_of(text)?;
    Clipboard::open(wait)?.replace(&[(TEXT, block)])
}

#[cfg(feature = "gui")]
pub(super) use formats::{contents, holds, replace};

/// The content as MIME types. A picture needs the image encoders.
#[cfg(feature = "gui")]
mod formats {
    use std::sync::OnceLock;
    use std::time::Duration;

    use bohio_api::vocab::clipboard as mime;
    use bohio_api::{ClipboardContents, ClipboardFormat, ClipboardFormats, ClipboardItem};
    use windows::Win32::System::DataExchange::{
        GetClipboardSequenceNumber, RegisterClipboardFormatW,
    };
    use windows::Win32::System::Ole::{CF_DIB, CF_DIBV5};
    use windows::core::{PCWSTR, w};

    use super::super::clipping;
    use super::{Clipboard, TEXT, block_of, has, text_of};
    use bohio_x11::GuiError;

    const BITMAP: u32 = CF_DIB.0 as u32;
    const BITMAP_V5: u32 = CF_DIBV5.0 as u32;
    /// The most bytes a picture without compression may take on the clipboard.
    const PICTURE: usize = 512 * 1024 * 1024;

    /// The formats programs agree on by name.
    struct Named {
        html: u32,
        rtf: u32,
        png: u32,
        /// Marks what monitors of the clipboard are asked to leave alone.
        excluded: u32,
        /// Holds a 0 for what the clipboard's history is not to keep.
        history: u32,
    }

    fn named() -> &'static Named {
        static NAMED: OnceLock<Named> = OnceLock::new();
        // SAFETY: each name is a constant that ends with a NUL.
        let number = |name: PCWSTR| unsafe { RegisterClipboardFormatW(name) };
        NAMED.get_or_init(|| Named {
            html: number(w!("HTML Format")),
            rtf: number(w!("Rich Text Format")),
            png: number(w!("PNG")),
            excluded: number(w!("ExcludeClipboardContentFromMonitorProcessing")),
            history: number(w!("CanIncludeInClipboardHistory")),
        })
    }

    fn revision() -> u64 {
        // SAFETY: a plain call.
        unsafe { GetClipboardSequenceNumber() }.into()
    }

    /// What it holds that is known here, the best first.
    fn known() -> impl Iterator<Item = &'static str> {
        let named = named();
        [
            (mime::HTML, has(named.html)),
            (mime::RTF, has(named.rtf)),
            (mime::PNG, has(named.png) || has(BITMAP_V5) || has(BITMAP)),
            (mime::TEXT, has(TEXT)),
        ]
        .into_iter()
        .filter_map(|(format, there)| there.then_some(format))
    }

    impl Clipboard {
        fn is_private(&self) -> bool {
            let named = named();
            let kept = || self.read(named.history, 64, |flag| flag.iter().any(|byte| *byte != 0));
            has(named.excluded) || (has(named.history) && kept().is_ok_and(|kept| !kept))
        }

        /// What it holds as `format`; `None` when it holds none, and the size of what is more than `limit`.
        fn item(
            &self,
            format: &str,
            limit: usize,
        ) -> Result<Option<Result<Vec<u8>, u64>>, GuiError> {
            let named = named();
            let data = match format {
                // UTF-16 takes at most twice the bytes, and the end of the text a unit more.
                mime::TEXT if has(TEXT) => {
                    let most = limit.saturating_add(1).saturating_mul(2);
                    match self.read(TEXT, most, text_of) {
                        Ok(text) => text.into_bytes(),
                        Err(_) => return Ok(Some(Err(limit as u64 + 1))),
                    }
                }
                mime::HTML if has(named.html) => {
                    match self.read(named.html, PICTURE, clipping::html_of_clipboard)? {
                        Some(html) => html.into_bytes(),
                        None => return Ok(None),
                    }
                }
                mime::RTF if has(named.rtf) => self.read(named.rtf, PICTURE, |block| {
                    let end = block.iter().position(|byte| *byte == 0);
                    block[..end.unwrap_or(block.len())].to_vec()
                })?,
                mime::PNG if has(named.png) => self.read(named.png, PICTURE, <[u8]>::to_vec)?,
                mime::PNG if has(BITMAP_V5) => {
                    self.read(BITMAP_V5, PICTURE, clipping::png_of_bitmap)??
                }
                mime::PNG if has(BITMAP) => {
                    self.read(BITMAP, PICTURE, clipping::png_of_bitmap)??
                }
                _ => return Ok(None),
            };
            Ok(Some(if data.len() > limit {
                Err(data.len() as u64)
            } else {
                Ok(data)
            }))
        }
    }

    /// Which formats the clipboard holds.
    pub(in super::super) fn holds(wait: Duration) -> Result<ClipboardFormats, GuiError> {
        let clipboard = Clipboard::open(wait)?;
        let formats = known()
            .map(|format| ClipboardFormat::new(format, None))
            .collect();
        let formats = ClipboardFormats::new(revision(), formats);
        Ok(if clipboard.is_private() {
            formats.private()
        } else {
            formats
        })
    }

    /// What the clipboard holds in `formats`, no more than `limit` bytes together.
    pub(in super::super) fn contents(
        formats: &[String],
        limit: u64,
        wait: Duration,
    ) -> Result<ClipboardContents, GuiError> {
        let clipboard = Clipboard::open(wait)?;
        let mut answer = ClipboardContents::default();
        answer.revision = revision();
        answer.private = clipboard.is_private();
        let mut left = usize::try_from(limit).unwrap_or(usize::MAX);
        for format in formats {
            match clipboard.item(format, left)? {
                Some(Ok(data)) => {
                    left -= data.len();
                    answer.items.push(ClipboardItem::new(format, data));
                }
                Some(Err(size)) => answer
                    .left_out
                    .push(ClipboardFormat::new(format, Some(size))),
                None => {}
            }
        }
        Ok(answer)
    }

    /// Replaces everything the clipboard holds by `items`, and says which formats it took.
    pub(in super::super) fn replace(
        items: &[ClipboardItem],
        wait: Duration,
    ) -> Result<Vec<String>, GuiError> {
        let named = named();
        let words = |item: &ClipboardItem| {
            String::from_utf8(item.data.0.clone())
                .map_err(|_| GuiError::bad_request(format!("the {} is not UTF-8", item.format)))
        };
        let mut blocks = Vec::new();
        let mut taken = Vec::new();
        for item in items {
            match item.format.as_str() {
                mime::TEXT => blocks.push((TEXT, block_of(&words(item)?)?)),
                mime::HTML => {
                    blocks.push((named.html, clipping::clipboard_of_html(&words(item)?)));
                }
                mime::RTF => blocks.push((named.rtf, [&item.data.0[..], &[0]].concat())),
                mime::PNG => {
                    blocks.push((named.png, item.data.0.clone()));
                    // Programs that know no PNG take this.
                    blocks.push((BITMAP, clipping::bitmap_of_png(&item.data.0)?));
                }
                _ => continue,
            }
            taken.push(item.format.clone());
        }
        if blocks.is_empty() {
            return Err(GuiError::unsupported("none of these formats is known here"));
        }
        Clipboard::open(wait)?.replace(&blocks)?;
        Ok(taken)
    }

    #[cfg(test)]
    mod tests {
        use windows::Win32::System::StationsAndDesktops::{
            CreateWindowStationW, GetProcessWindowStation, GetUserObjectInformationW,
            SetProcessWindowStation, UOI_NAME,
        };

        use super::*;
        use crate::platform::gui::windows_clipboard::{HANDLE, set_text, text};

        const WAIT: Duration = Duration::from_secs(5);

        /// Moves this process from the desktop's window station, and so from its clipboard, to the one that programs of the
        /// same logon without a desktop share, and empties the clipboard there. One test at a time holds what it returns.
        /// `None` while the screen is locked, when no program has a clipboard.
        fn other_clipboard() -> Option<std::fs::File> {
            let mut name = [0_u16; 64];
            // SAFETY: plain calls; the station is this process's until it ends, and `name` is written inside its length.
            unsafe {
                let station =
                    CreateWindowStationW(PCWSTR::null(), 0, 0x37f, None).expect("a window station");
                SetProcessWindowStation(station).expect("this process moves to it");
                let station = GetProcessWindowStation().expect("the station it is in");
                let bytes = u32::try_from(size_of_val(&name)).expect("a length");
                let buffer = Some(name.as_mut_ptr().cast());
                GetUserObjectInformationW(HANDLE(station.0), UOI_NAME, buffer, bytes, None)
                    .expect("its name");
            }
            let name = String::from_utf16_lossy(&name);
            assert!(name.starts_with("Service-"), "still on the desktop: {name}");
            let path = std::env::temp_dir().join("bohio-test-clipboard.lock");
            let alone = std::fs::File::create(path).expect("a lock");
            alone.lock().expect("its turn");
            // Every background program of this logon shares the station and may hold its clipboard.
            let clipboard = match Clipboard::open(WAIT * 6) {
                Err(error) if error.message.contains("locked") => {
                    println!("SKIPPED: {error}");
                    return None;
                }
                opened => opened.expect("open"),
            };
            clipboard.replace(&[]).expect("emptied");
            Some(alone)
        }

        /// Runs alone, in a process of its own: a window station is a process's.
        #[test]
        fn content_goes_to_the_clipboard_and_back() {
            const MARK: &str = "BOHIO_TEST_OWN_CLIPBOARD";
            if std::env::var_os(MARK).is_none() {
                let name = std::thread::current().name().expect("a name").to_owned();
                let run = std::process::Command::new(std::env::current_exe().expect("this test"))
                    .args([name.as_str(), "--exact", "--nocapture"])
                    .env(MARK, "1")
                    .output()
                    .expect("it runs");
                let said = [run.stdout, run.stderr].concat();
                let said = String::from_utf8_lossy(&said);
                assert!(run.status.success(), "{said}");
                assert!(said.contains("1 passed"), "{said}");
                if let Some(at) = said.find("SKIPPED") {
                    println!("{}", said[at..].lines().next().unwrap_or_default());
                }
                return;
            }
            let Some(_alone) = other_clipboard() else {
                return;
            };
            assert_eq!(text(WAIT, 100).expect("empty"), "");
            assert!(holds(WAIT).expect("empty").formats.is_empty());

            let mut picture = image::RgbaImage::new(2, 2);
            picture.put_pixel(1, 0, image::Rgba([9, 8, 7, 255]));
            let mut png = Vec::new();
            picture
                .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
                .expect("a picture");
            let items = [
                ClipboardItem::new(mime::TEXT, "one\ntwo ñ".into()),
                ClipboardItem::new(mime::HTML, b"<b>one</b>".to_vec()),
                ClipboardItem::new(mime::RTF, br"{\rtf1 one}".to_vec()),
                ClipboardItem::new(mime::PNG, png.clone()),
                ClipboardItem::new("text/x-other", b"?".to_vec()),
            ];
            let all = [mime::TEXT, mime::HTML, mime::RTF, mime::PNG].map(str::to_owned);
            assert_eq!(replace(&items, WAIT).expect("taken"), all);
            let held = holds(WAIT).expect("held");
            assert_eq!(held.formats.len(), 4);
            assert!(!held.private);
            let there = contents(&all, 1 << 20, WAIT).expect("content");
            assert_eq!(there.revision, held.revision);
            assert_eq!(there.items[0], items[0]);
            assert!(
                String::from_utf8_lossy(&there.items[1].data.0).contains("<b>one</b>"),
                "{:?}",
                there.items[1]
            );
            assert_eq!(there.items[2..], items[2..4]);
            assert_eq!(text(WAIT, 100).expect("text"), "one\ntwo ñ");
            assert!(text(WAIT, 3).is_err());

            // A picture that does not fit leaves the text.
            let wanted = [mime::PNG, mime::TEXT].map(str::to_owned);
            let there = contents(&wanted, 12, WAIT).expect("content");
            assert_eq!(there.items, items[..1]);
            assert_eq!(there.left_out[0].size, Some(png.len() as u64));

            // Programs that put only a bitmap there, and what a password manager marks.
            let bitmap = clipping::bitmap_of_png(&png).expect("a bitmap");
            let marked = [(BITMAP, bitmap), (named().excluded, vec![0])];
            let clipboard = Clipboard::open(WAIT).expect("open");
            clipboard.replace(&marked).expect("put");
            drop(clipboard);
            let held = holds(WAIT).expect("held");
            assert!(held.private && held.revision != there.revision);
            assert_eq!(held.formats, [ClipboardFormat::new(mime::PNG, None)]);
            let there = contents(&wanted, 1 << 20, WAIT).expect("content");
            let back = image::load_from_memory(&there.items[0].data.0).expect("a picture");
            assert_eq!(back.to_rgba8().get_pixel(1, 0).0, [9, 8, 7, 255]);

            set_text("last", WAIT).expect("taken");
            assert_eq!(holds(WAIT).expect("held").formats.len(), 1);
            assert!(replace(&items[4..], WAIT).is_err());
            assert_eq!(text(WAIT, 100).expect("text"), "last");
        }
    }
}
