// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What a desktop's clipboard holds, in more formats than text.
//!
//! A format is a MIME type ([`crate::vocab::clipboard`]). The source does the wrapping of its system: the header Windows puts
//! around HTML stays with it, and a bitmap is given as PNG. HTML and RTF come from another machine: whoever shows them
//! treats them as such.

use guatiao::{Bytes, FromValue, Schema, ToValue};

/// One format the clipboard holds.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Default, PartialEq, Eq)]
#[map(crate = ::guatiao)]
pub struct ClipboardFormat {
    /// Its MIME type.
    pub format: String,
    /// How many bytes it is, when the source knows before it is asked for.
    pub size: Option<u64>,
}

impl ClipboardFormat {
    /// `format`, of `size` bytes where that is known.
    #[must_use]
    pub fn new(format: &str, size: Option<u64>) -> Self {
        Self {
            format: format.to_owned(),
            size,
        }
    }
}

/// Which formats the clipboard holds.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Default, PartialEq, Eq)]
#[map(crate = ::guatiao)]
#[non_exhaustive]
pub struct ClipboardFormats {
    /// Another number whenever the clipboard holds something else.
    pub revision: u64,
    /// Whoever copied it asked that it is not kept, as password managers do. A host does not hand it out by itself.
    #[map(default)]
    pub private: bool,
    /// The formats, the source's best first. None when it is empty.
    #[map(default)]
    pub formats: Vec<ClipboardFormat>,
}

impl ClipboardFormats {
    /// These `formats` at `revision`.
    #[must_use]
    pub fn new(revision: u64, formats: Vec<ClipboardFormat>) -> Self {
        Self {
            revision,
            private: false,
            formats,
        }
    }

    /// The same, marked as not to be kept.
    #[must_use]
    pub fn private(mut self) -> Self {
        self.private = true;
        self
    }
}

/// The clipboard's content in one format.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Default, PartialEq, Eq)]
#[map(crate = ::guatiao)]
pub struct ClipboardItem {
    /// Its MIME type.
    pub format: String,
    /// The content.
    pub data: Bytes,
}

impl ClipboardItem {
    /// `data` as `format`.
    #[must_use]
    pub fn new(format: &str, data: Vec<u8>) -> Self {
        Self {
            format: format.to_owned(),
            data: Bytes(data),
        }
    }
}

/// What the clipboard holds, as it was at one moment.
#[derive(ToValue, FromValue, Schema, Debug, Clone, Default, PartialEq, Eq)]
#[map(crate = ::guatiao)]
#[non_exhaustive]
pub struct ClipboardContents {
    /// The number [`ClipboardFormats::revision`] had at that moment.
    pub revision: u64,
    /// As [`ClipboardFormats::private`].
    #[map(default)]
    pub private: bool,
    /// The formats asked for that it holds.
    #[map(default)]
    pub items: Vec<ClipboardItem>,
    /// Those that did not fit the limit.
    #[map(default)]
    pub left_out: Vec<ClipboardFormat>,
}

impl ClipboardContents {
    /// What of `items` is wanted in `formats` and fits `limit` bytes together, in the order of `formats`.
    #[must_use]
    pub fn within(revision: u64, items: &[ClipboardItem], formats: &[String], limit: u64) -> Self {
        let mut answer = Self {
            revision,
            ..Self::default()
        };
        let mut left = limit;
        for format in formats {
            let Some(item) = items.iter().find(|item| item.format == *format) else {
                continue;
            };
            let size = item.data.0.len() as u64;
            if size <= left {
                left -= size;
                answer.items.push(item.clone());
            } else {
                let format = ClipboardFormat::new(format, Some(size));
                answer.left_out.push(format);
            }
        }
        answer
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vocab::clipboard::{HTML, PNG, TEXT};

    #[test]
    fn a_large_picture_does_not_take_the_text_with_it() {
        let items = [
            ClipboardItem::new(TEXT, b"abc".to_vec()),
            ClipboardItem::new(PNG, vec![0; 100]),
        ];
        let formats = [PNG, HTML, TEXT].map(str::to_owned);
        let answer = ClipboardContents::within(7, &items, &formats, 10);
        assert_eq!(answer.revision, 7);
        assert_eq!(answer.items, items[..1]);
        assert_eq!(answer.left_out, [ClipboardFormat::new(PNG, Some(100))]);
        let answer = ClipboardContents::within(7, &items, &formats, 103);
        assert_eq!(answer.items.len(), 2);
        assert!(answer.left_out.is_empty());
    }
}
