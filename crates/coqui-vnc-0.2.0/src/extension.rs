//! Parts of the protocol that are not built in.

use alloc::collections::VecDeque;
use core::fmt::Debug;

use crate::event::Event;
use crate::picture::{Picture, Rect};
use crate::wire::{Reader, Stop};

/// A part of the protocol that this crate does not know: messages, pseudo-encodings, or a way to write pixels.
///
/// Its encodings are announced with the others. When the server answers with one of them, or sends one of its messages,
/// the extension reads it. It gives results out as [`Event::Extension`] and is spoken to through [`crate::Session::send`].
///
/// A message may arrive in pieces. When a read answers [`Stop::Short`], pass that on with `?`: the method is called again
/// from the start of the message once there is more, and what was sent and emitted in the meantime is forgotten. So an
/// extension changes its own state only after its last read.
///
/// ```
/// use coqui_vnc::{Exchange, Extension, Reader, Rect, Stop};
///
/// /// Tells how warm the machine is, in a message of three bytes.
/// #[derive(Debug)]
/// struct Temperature;
///
/// impl Extension for Temperature {
///     fn name(&self) -> &'static str {
///         "temperature"
///     }
///
///     fn encodings(&self) -> Vec<i32> {
///         vec![-9000]
///     }
///
///     fn has_message(&self, number: u8) -> bool {
///         number == 90
///     }
///
///     fn message(&mut self, _: u8, input: &mut Reader<'_>, exchange: &mut Exchange<'_>) -> Result<(), Stop> {
///         let degrees = input.u16()?;
///         exchange.emit(degrees.to_be_bytes().to_vec());
///         Ok(())
///     }
/// }
/// ```
pub trait Extension: Debug + Send {
    /// Its name, which its events carry.
    fn name(&self) -> &'static str;

    /// The encodings and pseudo-encodings it announces, which are also those it reads.
    fn encodings(&self) -> Vec<i32> {
        Vec::new()
    }

    /// Whether it reads the server's messages of this number. Only numbers that are not built in are asked for.
    fn has_message(&self, number: u8) -> bool {
        let _ = number;
        false
    }

    /// Reads a message, after its number.
    ///
    /// # Errors
    ///
    /// [`Stop`], from the reader or its own.
    fn message(
        &mut self,
        number: u8,
        input: &mut Reader<'_>,
        exchange: &mut Exchange<'_>,
    ) -> Result<(), Stop> {
        let _ = (input, exchange);
        Err(crate::Error::UnknownMessage(number).into())
    }

    /// Reads what a rectangle of one of its encodings holds, after its header. What it draws is told with the update.
    ///
    /// # Errors
    ///
    /// [`Stop`], from the reader or its own.
    fn rectangle(
        &mut self,
        encoding: i32,
        rect: Rect,
        input: &mut Reader<'_>,
        exchange: &mut Exchange<'_>,
    ) -> Result<(), Stop> {
        let _ = (rect, input, exchange);
        Err(crate::Error::UnknownEncoding(encoding).into())
    }
}

/// What an extension can do while it reads.
#[derive(Debug)]
pub struct Exchange<'a> {
    pub(crate) name: &'static str,
    pub(crate) picture: &'a mut Picture,
    pub(crate) output: &'a mut Vec<u8>,
    pub(crate) events: &'a mut VecDeque<Event>,
    pub(crate) drawn: Option<Rect>,
}

impl Exchange<'_> {
    /// Sends `message` to the server.
    pub fn send(&mut self, message: &[u8]) {
        self.output.extend_from_slice(message);
    }

    /// Gives `data` out as an event.
    pub fn emit(&mut self, data: Vec<u8>) {
        self.events.push_back(Event::Extension {
            name: self.name,
            data,
        });
    }

    /// The picture, to draw the pixels of `rect`.
    pub fn draw(&mut self, rect: Rect) -> &mut Picture {
        self.drawn = Some(rect);
        self.picture
    }
}
