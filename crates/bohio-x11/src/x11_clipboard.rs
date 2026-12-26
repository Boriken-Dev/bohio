//! The X11 clipboard: a selection, as text and as MIME types.
//!
//! Setting the clipboard makes this node the selection's owner, and a thread with a connection of its own answers the
//! programs that ask for it until another program takes the selection or the owner is replaced; the content lives only as
//! long as the node does (X has no clipboard manager of its own). Reading asks the owner, whoever it is, over a connection
//! made for the question. What is larger than one piece goes by the incremental protocol (ICCCM 2.7.2) both ways.

#![forbid(unsafe_code)]

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use bohio_api::vocab::clipboard as mime;
use bohio_api::{ClipboardContents, ClipboardFormat, ClipboardFormats, ClipboardItem};
use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ChangeWindowAttributesAux, ClientMessageEvent, ConnectionExt as _,
    CreateWindowAux, EventMask, PropMode, Property, SELECTION_NOTIFY_EVENT, SelectionNotifyEvent,
    SelectionRequestEvent, Window, WindowClass,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::{COPY_DEPTH_FROM_PARENT, CURRENT_TIME, NONE};

use super::x11::{X11Settings, open_connection};
use crate::desktop::GuiError;

fn failed(what: &str, error: impl std::fmt::Display) -> GuiError {
    GuiError::io(format!("{what}: {error}"))
}

/// How often a read looks for the owner's answer; `clipboard_wait` bounds the wait.
const ANSWER_POLL: Duration = Duration::from_millis(2);

/// How long a content that comes in pieces may take in all.
const TRANSFER: Duration = Duration::from_secs(10);

/// The most bytes of one piece.
const PIECE: usize = 256 * 1024;

/// How many programs may be sent pieces at once; the oldest that did not ask on is given up for one more.
const TRANSFERS: usize = 16;

/// The most targets of an owner that are looked at.
const TARGETS: usize = 256;

/// The target of what a password manager put there; its content is then `secret`.
const HINT: &str = "x-kde-passwordManagerHint";

/// A connection with a window of its own and the atoms the clipboard speaks.
struct Session {
    connection: RustConnection,
    window: Window,
    selection: Atom,
    utf8: Atom,
    targets: Atom,
    incr: Atom,
    timestamp: Atom,
    property: Atom,
}

impl Session {
    fn open(display: &str, settings: &X11Settings) -> Result<Self, GuiError> {
        let selection = settings.selection.as_str();
        let (connection, number) = open_connection(settings, display).map_err(|error| {
            GuiError::unavailable(format!(
                "cannot connect to the X display {display}: {error}"
            ))
        })?;
        let root = connection
            .setup()
            .roots
            .get(number)
            .ok_or_else(|| GuiError::unavailable("the X display has no such screen"))?
            .root;
        let window = connection
            .generate_id()
            .map_err(|error| failed("making the clipboard's window", error))?;
        connection
            .create_window(
                COPY_DEPTH_FROM_PARENT,
                window,
                root,
                0,
                0,
                1,
                1,
                0,
                WindowClass::INPUT_ONLY,
                0,
                &CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE),
            )
            .map_err(|error| failed("making the clipboard's window", error))?;
        let atom = |name: &str| intern(&connection, name);
        Ok(Self {
            selection: atom(selection)?,
            utf8: atom("UTF8_STRING")?,
            targets: atom("TARGETS")?,
            incr: atom("INCR")?,
            timestamp: atom("TIMESTAMP")?,
            property: atom("BOHIO_CLIPBOARD")?,
            connection,
            window,
        })
    }
}

fn intern(connection: &RustConnection, name: &str) -> Result<Atom, GuiError> {
    Ok(connection
        .intern_atom(false, name.as_bytes())
        .map_err(|error| failed("naming the clipboard", error))?
        .reply()
        .map_err(|error| failed("naming the clipboard", error))?
        .atom)
}

/// The owner thread: its stop flag, and the thread, joined when it is dropped. The thread blocks waiting for a request,
/// so ending it sends its window a message to wake it.
struct Owner {
    stop: Arc<AtomicBool>,
    session: Arc<Session>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Owner {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let wake =
            ClientMessageEvent::new(32, self.session.window, self.session.property, [0_u32; 5]);
        // An empty mask sends the event to the client that made the window: the owner thread's own connection.
        let _ = self.session.connection.send_event(
            false,
            self.session.window,
            EventMask::NO_EVENT,
            wake,
        );
        let _ = self.session.connection.flush();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The clipboard of one desktop.
#[derive(Default)]
pub(super) struct Selection {
    owner: Mutex<Option<Owner>>,
}

impl Selection {
    /// Makes `items` the clipboard, and says which formats that took.
    ///
    /// # Errors
    ///
    /// `unsupported` when none of the formats is known; `unavailable` when the display cannot be reached or does not give
    /// the selection.
    pub(super) fn write(
        &self,
        display: &str,
        settings: &X11Settings,
        items: Vec<ClipboardItem>,
    ) -> Result<Vec<String>, GuiError> {
        if !items.iter().any(|item| targets_of(&item.format).is_some()) {
            return Err(GuiError::unsupported("none of these formats is known here"));
        }
        let mut held = self.owner.lock().unwrap_or_else(PoisonError::into_inner);
        // The old owner ends first: it would answer for the old content until it saw the selection change hands.
        *held = None;
        let session = Session::open(display, settings)?;
        let mut taken = Vec::new();
        let mut offers = Vec::new();
        for item in items {
            let Some(names) = targets_of(&item.format) else {
                continue;
            };
            let string = (item.format == mime::TEXT).then(|| latin1(&item.data.0));
            let mut targets = Vec::new();
            for name in names.iter().filter(|name| **name != "STRING") {
                let target = intern(&session.connection, name)?;
                // A text is named by its encoding, whatever it was asked as.
                let kind = if item.format == mime::TEXT {
                    session.utf8
                } else {
                    target
                };
                targets.push((target, kind));
            }
            offers.push(Offer {
                targets,
                data: item.data.0,
            });
            offers.extend(string);
            taken.push(item.format);
        }
        session
            .connection
            .set_selection_owner(session.window, session.selection, CURRENT_TIME)
            .map_err(|error| failed("taking the clipboard", error))?;
        if owner_of(&session)? != session.window {
            return Err(GuiError::unavailable(
                "another program holds the clipboard and did not give it up",
            ));
        }
        let stop = Arc::new(AtomicBool::new(false));
        let session = Arc::new(session);
        let thread = {
            let (stop, session) = (Arc::clone(&stop), Arc::clone(&session));
            thread::Builder::new()
                .name("bohio-x11-clipboard".to_owned())
                .spawn(move || serve(&session, &offers, &stop))
                .map_err(|error| failed("starting the clipboard's owner", error))?
        };
        *held = Some(Owner {
            stop,
            session,
            thread: Some(thread),
        });
        Ok(taken)
    }

    /// Makes `text` the clipboard.
    ///
    /// # Errors
    ///
    /// `bad_request` for text over `clipboard_max_bytes`; else as [`Selection::write`].
    pub(super) fn write_text(
        &self,
        display: &str,
        settings: &X11Settings,
        text: &str,
    ) -> Result<(), GuiError> {
        if text.len() > settings.clipboard_max_bytes {
            return Err(GuiError::bad_request(
                "the clipboard text is longer than this host writes",
            ));
        }
        let text = ClipboardItem::new(mime::TEXT, text.as_bytes().to_vec());
        self.write(display, settings, vec![text]).map(drop)
    }
}

/// The text of the clipboard, empty when nothing owns it.
///
/// # Errors
///
/// `unavailable` when the owner holds no text or did not answer within `clipboard_wait`; `bad_request` for text over
/// `clipboard_max_bytes`.
pub(super) fn text(display: &str, settings: &X11Settings) -> Result<String, GuiError> {
    let session = Session::open(display, settings)?;
    if owner_of(&session)? == NONE {
        return Ok(String::new());
    }
    match fetch_text(&session, settings.clipboard_max_bytes, settings)? {
        Some(Ok(text)) => Ok(text),
        Some(Err(_)) => Err(GuiError::bad_request(
            "the clipboard text is longer than this host reads",
        )),
        None => Err(GuiError::unavailable("the clipboard holds no text")),
    }
}

/// Which formats the clipboard holds.
///
/// # Errors
///
/// `unavailable` when the display cannot be reached or the owner did not answer within `clipboard_wait`.
pub(super) fn formats(display: &str, settings: &X11Settings) -> Result<ClipboardFormats, GuiError> {
    let session = Session::open(display, settings)?;
    let held = Held::look(&session, settings)?;
    let formats = held
        .formats
        .iter()
        .map(|(format, _)| ClipboardFormat::new(format, None))
        .collect();
    let formats = ClipboardFormats::new(held.revision, formats);
    Ok(if held.private {
        formats.private()
    } else {
        formats
    })
}

/// What the clipboard holds in `wanted`, no more than `limit` bytes together.
///
/// # Errors
///
/// As [`formats`].
pub(super) fn contents(
    display: &str,
    settings: &X11Settings,
    wanted: &[String],
    limit: u64,
) -> Result<ClipboardContents, GuiError> {
    let mut session = Session::open(display, settings)?;
    let held = Held::look(&session, settings)?;
    let mut answer = ClipboardContents::default();
    answer.revision = held.revision;
    answer.private = held.private;
    let mut left = usize::try_from(limit).unwrap_or(usize::MAX);
    for format in wanted {
        let Some((_, target)) = held.formats.iter().find(|(held, _)| held == format) else {
            continue;
        };
        let data = if format == mime::TEXT {
            fetch_text(&session, left, settings)?.map(|text| text.map(String::into_bytes))
        } else {
            fetch(&session, *target, left, settings)?.map(|data| {
                data.map(|data| {
                    if format == mime::HTML {
                        utf8_of(data)
                    } else {
                        data
                    }
                })
            })
        };
        match data {
            Some(Ok(data)) if data.len() <= left => {
                left -= data.len();
                answer.items.push(ClipboardItem::new(format, data));
            }
            Some(Ok(data)) => {
                let format = ClipboardFormat::new(format, Some(data.len() as u64));
                answer.left_out.push(format);
            }
            Some(Err(size)) => {
                answer
                    .left_out
                    .push(ClipboardFormat::new(format, Some(size)));
                // The rest of it may still be on its way to the old window.
                session = Session::open(display, settings)?;
            }
            None => {}
        }
    }
    Ok(answer)
}

/// What a clipboard's owner says it holds.
struct Held {
    revision: u64,
    private: bool,
    /// The formats known here, the best first, and the target each is asked for by.
    formats: Vec<(&'static str, Atom)>,
}

impl Held {
    fn look(session: &Session, settings: &X11Settings) -> Result<Self, GuiError> {
        let mut held = Self {
            revision: 0,
            private: false,
            formats: Vec::new(),
        };
        let owner = owner_of(session)?;
        if owner == NONE {
            return Ok(held);
        }
        let numbers = |target| -> Result<Vec<u32>, GuiError> {
            let data = fetch(session, target, TARGETS * 4, settings)?;
            let data = data.and_then(Result::ok).unwrap_or_default();
            Ok(data
                .as_chunks()
                .0
                .iter()
                .map(|word| u32::from_ne_bytes(*word))
                .collect())
        };
        // X counts no changes, but each owner says since when it is one.
        let since = numbers(session.timestamp)?.first().copied().unwrap_or(0);
        held.revision = (u64::from(owner) << 32) | u64::from(since);
        let targets = numbers(session.targets)?;
        let asked: Vec<_> = targets
            .iter()
            .filter(|target| **target != NONE)
            .map(|target| {
                session
                    .connection
                    .get_atom_name(*target)
                    .map(|name| (*target, name))
            })
            .collect::<Result<_, _>>()
            .map_err(|error| failed("asking for the clipboard's formats", error))?;
        let names: Vec<(Atom, Vec<u8>)> = asked
            .into_iter()
            .filter_map(|(target, name)| Some((target, name.reply().ok()?.name)))
            .collect();
        for format in [mime::HTML, mime::RTF, mime::PNG, mime::TEXT] {
            let known = targets_of(format).unwrap_or_default();
            let target = known.iter().find_map(|known| {
                let found = names.iter().find(|(_, name)| name == known.as_bytes());
                found.map(|(target, _)| *target)
            });
            held.formats.extend(target.map(|target| (format, target)));
        }
        if let Some((hint, _)) = names.iter().find(|(_, name)| name == HINT.as_bytes()) {
            let said = fetch(session, *hint, 64, settings)?;
            held.private = matches!(said, Some(Ok(said)) if said.starts_with(b"secret"));
        }
        Ok(held)
    }
}

/// The targets programs know `format` by, the best first; `None` for a format that is not known here.
fn targets_of(format: &str) -> Option<&'static [&'static str]> {
    Some(match format {
        mime::TEXT => &["UTF8_STRING", "text/plain;charset=utf-8", "TEXT", "STRING"][..],
        mime::HTML => &["text/html"],
        mime::RTF => &["text/rtf", "application/rtf"],
        mime::PNG => &["image/png"],
        _ => return None,
    })
}

/// Some programs give HTML in UTF-16, behind its mark.
fn utf8_of(html: Vec<u8>) -> Vec<u8> {
    let Some(units) = html.strip_prefix(&[0xff, 0xfe]) else {
        return html;
    };
    let units: Vec<u16> = units
        .as_chunks()
        .0
        .iter()
        .map(|unit| u16::from_le_bytes(*unit))
        .collect();
    String::from_utf16_lossy(&units).into_bytes()
}

fn owner_of(session: &Session) -> Result<Window, GuiError> {
    Ok(session
        .connection
        .get_selection_owner(session.selection)
        .map_err(|error| failed("asking for the clipboard", error))?
        .reply()
        .map_err(|error| failed("asking for the clipboard", error))?
        .owner)
}

/// What a clipboard gave: the content, or how long it is at least when that is more than was allowed.
type Fetched = Result<Vec<u8>, u64>;

fn fetch_text(
    session: &Session,
    limit: usize,
    settings: &X11Settings,
) -> Result<Option<Result<String, u64>>, GuiError> {
    if let Some(data) = fetch(session, session.utf8, limit, settings)? {
        return Ok(Some(
            data.map(|data| String::from_utf8_lossy(&data).into_owned()),
        ));
    }
    let data = fetch(session, AtomEnum::STRING.into(), limit, settings)?;
    Ok(data.map(|data| data.map(|data| data.iter().map(|byte| char::from(*byte)).collect())))
}

/// Asks the owner for `target`; `None` when it cannot give that. After one that was too long the session is used up.
fn fetch(
    session: &Session,
    target: Atom,
    limit: usize,
    settings: &X11Settings,
) -> Result<Option<Fetched>, GuiError> {
    let connection = &session.connection;
    connection
        .convert_selection(
            session.window,
            session.selection,
            target,
            session.property,
            CURRENT_TIME,
        )
        .map_err(|error| failed("asking for the clipboard", error))?;
    let given = wait_for(session, settings.clipboard_wait, |event| match event {
        Event::SelectionNotify(event) if event.requestor == session.window => Some(event.property),
        _ => None,
    })?;
    if given == NONE {
        return Ok(None);
    }
    // Longer than the limit by one word is how a content over it shows: the reply says how much is left.
    let words = u32::try_from(limit / 4 + 1).unwrap_or(u32::MAX);
    let take = || {
        connection
            .get_property(true, session.window, given, AtomEnum::ANY, 0, words)
            .map_err(|error| failed("reading the clipboard", error))?
            .reply()
            .map_err(|error| failed("reading the clipboard", error))
    };
    let first = take()?;
    if first.type_ != session.incr {
        let length = first.value.len() as u64 + u64::from(first.bytes_after);
        return Ok(Some(if length > limit as u64 {
            Err(length)
        } else {
            Ok(first.value)
        }));
    }
    let until = Instant::now() + TRANSFER;
    let mut data = Vec::new();
    loop {
        let left = until.saturating_duration_since(Instant::now());
        wait_for(
            session,
            settings.clipboard_wait.min(left),
            |event| match event {
                Event::PropertyNotify(event)
                    if event.window == session.window
                        && event.atom == given
                        && event.state == Property::NEW_VALUE =>
                {
                    Some(())
                }
                _ => None,
            },
        )?;
        let piece = take()?;
        if piece.value.is_empty() {
            return Ok(Some(Ok(data)));
        }
        data.extend(piece.value);
        let length = data.len() as u64 + u64::from(piece.bytes_after);
        if length > limit as u64 {
            return Ok(Some(Err(length)));
        }
    }
}

/// The first event `wanted` answers for, within `wait`.
fn wait_for<T>(
    session: &Session,
    wait: Duration,
    wanted: impl Fn(&Event) -> Option<T>,
) -> Result<T, GuiError> {
    let connection = &session.connection;
    connection
        .flush()
        .map_err(|error| failed("asking for the clipboard", error))?;
    let start = Instant::now();
    loop {
        let event = connection
            .poll_for_event()
            .map_err(|error| failed("asking for the clipboard", error))?;
        match event {
            Some(event) => {
                if let Some(found) = wanted(&event) {
                    return Ok(found);
                }
            }
            None if start.elapsed() >= wait => {
                return Err(GuiError::unavailable(
                    "the program that owns the clipboard did not answer in time",
                ));
            }
            None => thread::sleep(ANSWER_POLL),
        }
    }
}

/// One format of what this node put on the clipboard.
struct Offer {
    /// The targets it is given for, each with the type it is given as.
    targets: Vec<(Atom, Atom)>,
    data: Vec<u8>,
}

/// `text`, which is UTF-8, as `STRING`: Latin-1, with `?` for what that cannot hold.
fn latin1(text: &[u8]) -> Offer {
    let string = Atom::from(AtomEnum::STRING);
    Offer {
        targets: vec![(string, string)],
        data: String::from_utf8_lossy(text)
            .chars()
            .map(|c| u8::try_from(u32::from(c)).unwrap_or(b'?'))
            .collect(),
    }
}

/// A content on its way to a program, piece after piece.
struct Transfer<'a> {
    window: Window,
    property: Atom,
    kind: Atom,
    left: &'a [u8],
}

/// Answers the requests for the selection until another program takes it, or `stop` is set and the thread is woken. It
/// waits for an event, so an owner nobody asks costs nothing.
fn serve(session: &Session, offers: &[Offer], stop: &AtomicBool) {
    // Tells one content of this node from the next.
    static CONTENTS: AtomicU32 = AtomicU32::new(1);
    let number = CONTENTS.fetch_add(1, Ordering::Relaxed);
    let connection = &session.connection;
    let piece = PIECE.min(connection.maximum_request_bytes().saturating_sub(64));
    let mut transfers: Vec<Transfer<'_>> = Vec::new();
    let mut owns = true;
    let _ = connection.flush();
    while !stop.load(Ordering::Acquire) && (owns || !transfers.is_empty()) {
        match connection.wait_for_event() {
            Ok(Event::SelectionClear(event)) if event.selection == session.selection => {
                owns = false;
            }
            Ok(Event::SelectionRequest(request)) if request.selection == session.selection => {
                let property = if request.property == NONE {
                    request.target
                } else {
                    request.property
                };
                transfers
                    .retain(|each| (each.window, each.property) != (request.requestor, property));
                let answered = if request.target == session.targets {
                    let targets: Vec<Atom> = [session.targets, session.timestamp]
                        .into_iter()
                        .chain(
                            offers
                                .iter()
                                .flat_map(|offer| &offer.targets)
                                .map(|(target, _)| *target),
                        )
                        .collect();
                    put_numbers(session, &request, property, AtomEnum::ATOM, &targets)
                } else if request.target == session.timestamp {
                    put_numbers(session, &request, property, AtomEnum::INTEGER, &[number])
                } else {
                    give(session, offers, &request, property, piece, &mut transfers)
                };
                let notify = SelectionNotifyEvent {
                    response_type: SELECTION_NOTIFY_EVENT,
                    sequence: 0,
                    time: request.time,
                    requestor: request.requestor,
                    selection: request.selection,
                    target: request.target,
                    property: if answered { property } else { NONE },
                };
                let _ =
                    connection.send_event(false, request.requestor, EventMask::NO_EVENT, notify);
            }
            Ok(Event::PropertyNotify(event)) if event.state == Property::DELETE => {
                let at = transfers
                    .iter()
                    .position(|each| (each.window, each.property) == (event.window, event.atom));
                if let Some(at) = at {
                    let transfer = &mut transfers[at];
                    let (now, rest) = transfer.left.split_at(piece.min(transfer.left.len()));
                    transfer.left = rest;
                    let _ = connection.change_property8(
                        PropMode::REPLACE,
                        transfer.window,
                        transfer.property,
                        transfer.kind,
                        now,
                    );
                    // An empty piece is the end.
                    if now.is_empty() {
                        transfers.remove(at);
                    }
                }
            }
            Ok(_) => {}
            Err(_) => return,
        }
        let _ = connection.flush();
    }
}

fn put_numbers(
    session: &Session,
    request: &SelectionRequestEvent,
    property: Atom,
    kind: AtomEnum,
    numbers: &[u32],
) -> bool {
    session
        .connection
        .change_property32(
            PropMode::REPLACE,
            request.requestor,
            property,
            kind,
            numbers,
        )
        .is_ok()
}

/// Puts what `request` asks for in the requestor's property, or begins to send it in pieces; `false` for a target this owner
/// cannot give.
fn give<'a>(
    session: &Session,
    offers: &'a [Offer],
    request: &SelectionRequestEvent,
    property: Atom,
    piece: usize,
    transfers: &mut Vec<Transfer<'a>>,
) -> bool {
    let connection = &session.connection;
    let found = offers.iter().find_map(|offer| {
        let of = offer
            .targets
            .iter()
            .find(|(target, _)| *target == request.target);
        of.map(|(_, kind)| (*kind, offer.data.as_slice()))
    });
    let Some((kind, data)) = found else {
        return false;
    };
    let window = request.requestor;
    if data.len() <= piece {
        return connection
            .change_property8(PropMode::REPLACE, window, property, kind, data)
            .is_ok();
    }
    if transfers.len() >= TRANSFERS {
        transfers.remove(0);
    }
    transfers.push(Transfer {
        window,
        property,
        kind,
        left: data,
    });
    let length = u32::try_from(data.len()).unwrap_or(u32::MAX);
    let told = ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE);
    connection.change_window_attributes(window, &told).is_ok()
        && connection
            .change_property32(PropMode::REPLACE, window, property, session.incr, &[length])
            .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_becomes_latin1_and_html_utf8() {
        assert_eq!(latin1("añ€".as_bytes()).data, [b'a', 0xf1, b'?']);
        assert_eq!(utf8_of(vec![0xff, 0xfe, b'<', 0, 0xf1, 0]), "<ñ".as_bytes());
        assert_eq!(utf8_of(b"<b>".to_vec()), b"<b>");
        assert_eq!(targets_of("text/x-other"), None);
    }
}
