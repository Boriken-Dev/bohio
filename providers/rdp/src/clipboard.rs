//! The text of the clipboard, both ways (MS-RDPECLIP). Each side only says what it has; the text itself crosses when it
//! is wanted.

use std::sync::{Arc, Mutex, PoisonError};

use ironrdp_cliprdr::backend::CliprdrBackend;
use ironrdp_cliprdr::pdu::{
    ClipboardFormat, ClipboardFormatId, ClipboardGeneralCapabilityFlags, FileContentsRequest,
    FileContentsResponse, FormatDataRequest, FormatDataResponse, LockDataId,
};

/// The longest message of the clipboard that is put together, which is eight million letters.
pub(crate) const LONGEST: usize = 16 * 1024 * 1024;

/// What the channel heard, for the thread to act on.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Heard {
    /// The channel wants to know what there is on this side.
    ListWanted,
    /// The far side has something new: text, or nothing that is taken.
    Offered { text: bool },
    /// The far side asks for what was offered to it, as text or as something else.
    Wanted { text: bool },
    /// The text that was asked for, or that there is none.
    Arrived(Option<String>),
}

#[derive(Debug, Default, Clone)]
pub(crate) struct Inbox(Arc<Mutex<Vec<Heard>>>);

impl Inbox {
    fn put(&self, heard: Heard) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(heard);
    }

    pub(crate) fn take(&self) -> Vec<Heard> {
        std::mem::take(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// The format list that says there is text, or none.
pub(crate) fn formats(text: bool) -> Vec<ClipboardFormat> {
    if text {
        vec![ClipboardFormat::new(ClipboardFormatId::CF_UNICODETEXT)]
    } else {
        Vec::new()
    }
}

/// Text as Windows keeps it: its lines end with a return and a line feed.
pub(crate) fn outgoing(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\n', "\r\n")
}

#[derive(Debug)]
pub(crate) struct Backend(pub(crate) Inbox);

ironrdp_core::impl_as_any!(Backend);

impl CliprdrBackend for Backend {
    fn max_message_size(&self) -> Option<usize> {
        Some(LONGEST)
    }

    /// Only files would be put there, and none are.
    fn temporary_directory(&self) -> &str {
        "."
    }

    fn client_capabilities(&self) -> ClipboardGeneralCapabilityFlags {
        ClipboardGeneralCapabilityFlags::USE_LONG_FORMAT_NAMES
    }

    fn on_ready(&mut self) {}

    fn on_request_format_list(&mut self) {
        self.0.put(Heard::ListWanted);
    }

    fn on_process_negotiated_capabilities(&mut self, _: ClipboardGeneralCapabilityFlags) {}

    fn on_remote_copy(&mut self, available: &[ClipboardFormat]) {
        let text = available
            .iter()
            .any(|format| format.id() == ClipboardFormatId::CF_UNICODETEXT);
        self.0.put(Heard::Offered { text });
    }

    fn on_format_data_request(&mut self, request: FormatDataRequest) {
        let text = request.format == ClipboardFormatId::CF_UNICODETEXT;
        self.0.put(Heard::Wanted { text });
    }

    fn on_format_data_response(&mut self, response: FormatDataResponse<'_>) {
        let text = (!response.is_error())
            .then(|| response.to_unicode_string().ok())
            .flatten()
            .map(|text| text.replace("\r\n", "\n"));
        self.0.put(Heard::Arrived(text));
    }

    fn on_file_contents_request(&mut self, _: FileContentsRequest) {}

    fn on_file_contents_response(&mut self, _: FileContentsResponse<'_>) {}

    fn on_lock(&mut self, _: LockDataId) {}

    fn on_unlock(&mut self, _: LockDataId) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_cross_as_each_side_keeps_them() {
        assert_eq!(outgoing("a\nb\r\nc"), "a\r\nb\r\nc");
        let inbox = Inbox::default();
        let mut backend = Backend(inbox.clone());
        backend.on_format_data_response(FormatDataResponse::new_unicode_string("a\r\nb"));
        backend.on_format_data_response(FormatDataResponse::new_error());
        assert_eq!(
            inbox.take(),
            [
                Heard::Arrived(Some("a\nb".to_owned())),
                Heard::Arrived(None)
            ]
        );
    }
}
