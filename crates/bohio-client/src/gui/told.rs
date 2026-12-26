// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What a desktop tells beside its picture, and the requests for another size and for everything again.

use std::time::Duration;

use bohio_proto::gui::{
    DisplayId, GuiInput, GuiOutput, PointerShape, REFRESH, RESIZE, Refresh, Resize, Told,
};
use bohio_proto::notice::Notice;

use super::{Gui, Item};
use crate::Error;

/// The most notices that wait together; the oldest are left out.
const NOTICES: usize = 64;

/// What happened beside the picture, of a watch that asked for it with [`Watch::tell`](bohio_proto::gui::Watch::tell).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ToldInfo {
    /// The bell rang.
    pub bell: bool,
    /// The clipboard holds something else.
    pub clipboard: bool,
    /// What a person should be told, the oldest first.
    pub notices: Vec<Notice>,
    /// The pointer looks another way now.
    pub pointer: Option<PointerPicture>,
}

/// How the pointer looks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PointerPicture {
    /// Its size, the pixel that points, and whether the host knows how it looks at all.
    pub shape: PointerShape,
    /// `width * height * 4` bytes: red, green, blue and opacity, rows from the top.
    pub rgba: Vec<u8>,
}

impl ToldInfo {
    pub(super) fn new(told: Told, rgba: Vec<u8>) -> Self {
        Self {
            bell: told.bell,
            clipboard: told.clipboard,
            notices: told.notices,
            pointer: told.pointer.map(|shape| PointerPicture { shape, rgba }),
        }
    }

    /// Joins what came later.
    pub(super) fn and(&mut self, later: Self) {
        self.bell |= later.bell;
        self.clipboard |= later.clipboard;
        self.notices.extend(later.notices);
        let too_many = self.notices.len().saturating_sub(NOTICES);
        self.notices.drain(..too_many);
        if later.pointer.is_some() {
            self.pointer = later.pointer;
        }
    }
}

impl Gui {
    /// Asks for a display (the primary one when `None`) to be `width` by `height` pixels, and answers whether it is so
    /// already. When it is not, [`Gui::state`] and the watch tell once it is; it may never be.
    ///
    /// # Errors
    ///
    /// As [`Gui::snapshot`]; `denied` without `gui.input` or by the desktop, `unsupported` where the size cannot be asked
    /// for.
    pub fn resize(
        &self,
        display: Option<&DisplayId>,
        width: u32,
        height: u32,
        timeout: Option<Duration>,
    ) -> Result<bool, Error> {
        self.must_serve(RESIZE)?;
        let seq = self.seq();
        let frame = GuiInput::Resize(Resize {
            seq,
            display: display.cloned(),
            width,
            height,
        });
        self.done(seq, &frame, timeout)
    }

    /// Has the desktop fetch everything again, and the watch send its whole frame.
    ///
    /// # Errors
    ///
    /// As [`Gui::snapshot`]; `unsupported` from a host that does not serve it.
    pub fn refresh(&self, timeout: Option<Duration>) -> Result<(), Error> {
        self.must_serve(REFRESH)?;
        let seq = self.seq();
        self.done(seq, &GuiInput::Refresh(Refresh { seq }), timeout)
            .map(drop)
    }

    fn done(&self, seq: u64, frame: &GuiInput, timeout: Option<Duration>) -> Result<bool, Error> {
        self.ask(seq, frame, timeout, |item| match item {
            Item::Frame(GuiOutput::Done(done)) => Some(!done.later),
            _ => None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_nobody_took_is_joined_and_stays_small() {
        let notice = |number: usize| Notice {
            text: number.to_string(),
            ..Notice::default()
        };
        let mut told = ToldInfo::default();
        for number in 0..=NOTICES {
            told.and(ToldInfo {
                bell: number == 3,
                notices: vec![notice(number)],
                ..ToldInfo::default()
            });
        }
        assert!(told.bell && !told.clipboard);
        assert_eq!(told.notices.len(), NOTICES);
        assert_eq!(told.notices[0], notice(1));
    }
}
