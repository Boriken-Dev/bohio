// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What a stream tells beside the picture, and the requests for another size and for everything again.

use bohio_proto::gui::{Done, GuiOutput, Refresh, Resize, Want};
#[cfg(feature = "gui")]
use bohio_proto::gui::{PointerShape, Told};
#[cfg(feature = "gui")]
use bohio_proto::{ErrorBody, ErrorCode};

#[cfg(feature = "gui")]
use super::{Changes, Pointer};
use super::{Reply, Stream, bad};

/// The most notices of one frame; the newest are kept.
#[cfg(feature = "gui")]
const NOTICES: usize = 16;
/// The longest side a display can be asked to have.
const SIDE: u32 = 16_384;

impl Stream<'_> {
    pub(super) fn resize(&mut self, request: &Resize) -> Reply {
        self.need(Want::Input)?;
        if request.width == 0 || request.height == 0 || request.width.max(request.height) > SIDE {
            return Err(bad(&format!("a side is from 1 to {SIDE} pixels")));
        }
        let state = self.state()?;
        let (display, _) = self.target(&state, request.display.as_ref(), None)?;
        let done = self.call(|| {
            self.desktop
                .resize(&display.id, request.width, request.height)
        })?;
        self.answer(&GuiOutput::Done(Done {
            seq: request.seq,
            later: !done,
        }))
    }

    pub(super) fn refresh(&mut self, request: Refresh) -> Reply {
        self.need(Want::View)?;
        self.call(|| self.desktop.refresh())?;
        self.whole_again();
        self.answer(&GuiOutput::Done(Done {
            seq: request.seq,
            later: false,
        }))
    }

    /// Tells the client what of `changes` is not the picture. `false` when the stream ended.
    #[cfg(feature = "gui")]
    pub(super) fn tell(&mut self, changes: &mut Changes) -> Result<bool, ErrorBody> {
        let pointer = if changes.pointer {
            Some(self.call(|| self.desktop.pointer_picture())?)
        } else {
            None
        };
        let notices = std::mem::take(&mut changes.notices);
        let left_out = notices.len().saturating_sub(NOTICES);
        let mut told = Told {
            bell: changes.bell,
            clipboard: changes.clipboard && self.need(Want::Clipboard).is_ok(),
            notices: notices
                .into_iter()
                .skip(left_out)
                .map(crate::access::said)
                .collect(),
            pointer: None,
        };
        let mut picture = Vec::new();
        if let Some(pointer) = pointer {
            let (shape, rgba) = on_the_wire(pointer)?;
            told.pointer = Some(shape);
            picture = rgba;
        }
        if told.is_empty() {
            return Ok(true);
        }
        let sent = self.send(&GuiOutput::Told(told))
            && picture
                .chunks(self.chunk)
                .all(|piece| self.send(&GuiOutput::Data(piece.to_vec())));
        Ok(sent)
    }
}

/// How a pointer is said, and its picture; one larger than the wire carries is not known.
#[cfg(feature = "gui")]
fn on_the_wire(pointer: Option<Pointer>) -> Result<(PointerShape, Vec<u8>), ErrorBody> {
    let Some(pointer) = pointer else {
        return Ok((PointerShape::UNKNOWN, Vec::new()));
    };
    let shape = PointerShape {
        width: pointer.width,
        height: pointer.height,
        hot_x: pointer.hot.0,
        hot_y: pointer.hot.1,
        known: true,
    };
    match shape.length() {
        None => Ok((PointerShape::UNKNOWN, Vec::new())),
        Some(length) if length == pointer.rgba.len() as u64 => Ok((shape, pointer.rgba)),
        Some(_) => Err(ErrorBody::new(
            ErrorCode::Internal,
            "the desktop returned a pointer that does not match its size",
        )),
    }
}
