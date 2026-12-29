//! The shape of the pointer, which a server sends so that the client can draw it.

use crate::Error;
use crate::picture::{Picture, Rect};
use crate::pixel::Pixels;
use crate::wire::{Reader, Stop};

/// The longest side of a pointer that is taken.
const LONGEST: u16 = 2048;

/// The shape of the remote pointer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cursor {
    /// The width in pixels. Zero, with the height, where the pointer is hidden.
    pub width: u16,
    /// The height in pixels.
    pub height: u16,
    /// The column of the pixel that points.
    pub hot_x: u16,
    /// The row of the pixel that points.
    pub hot_y: u16,
    /// The pixels in rows: blue, green, red and alpha. The colours are not multiplied by alpha.
    pub pixels: Vec<u8>,
}

impl Cursor {
    fn new(rect: Rect, pixels: Vec<u8>) -> Self {
        let hidden = rect.area() == 0;
        Self {
            width: if hidden { 0 } else { rect.width },
            height: if hidden { 0 } else { rect.height },
            hot_x: rect.x,
            hot_y: rect.y,
            pixels,
        }
    }

    /// Whether the pointer is not to be seen.
    #[must_use]
    pub fn is_hidden(&self) -> bool {
        self.pixels
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| pixel[3] == 0)
    }
}

pub(crate) fn check(rect: Rect) -> Result<(), Error> {
    let side = rect.width.max(rect.height);
    if side <= LONGEST {
        return Ok(());
    }
    Err(Error::TooLarge {
        what: "the pointer",
        size: side.into(),
    })
}

/// Pixels of the session's format, and a bit for each that is to be seen.
pub(crate) fn coloured(
    input: &mut Reader<'_>,
    pixels: &Pixels<'_>,
    rect: Rect,
) -> Result<Cursor, Stop> {
    let data = input.bytes(rect.area() * pixels.size)?;
    let seen = input.bytes(bitmap(rect))?;
    let mut drawn = vec![0; rect.area() * 4];
    pixels.draw(data, &mut drawn);
    for (index, pixel) in drawn.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        if !bit(seen, rect, index) {
            pixel.fill(0);
        }
    }
    Ok(Cursor::new(rect, drawn))
}

/// Two colours, a bit for each pixel that says which, and a bit for each that is to be seen.
pub(crate) fn two_colours(input: &mut Reader<'_>, rect: Rect) -> Result<Cursor, Stop> {
    if rect.area() == 0 {
        return Ok(Cursor::new(rect, Vec::new()));
    }
    let [r1, g1, b1, r2, g2, b2] = input.array()?;
    let first = input.bytes(bitmap(rect))?;
    let seen = input.bytes(bitmap(rect))?;
    let mut drawn = Vec::with_capacity(rect.area() * 4);
    for index in 0..rect.area() {
        drawn.extend(match (bit(seen, rect, index), bit(first, rect, index)) {
            (false, _) => [0; 4],
            (true, true) => [b1, g1, r1, 255],
            (true, false) => [b2, g2, r2, 255],
        });
    }
    Ok(Cursor::new(rect, drawn))
}

/// A picture whose colours are multiplied by its alpha.
pub(crate) fn with_alpha(rect: Rect, mut picture: Picture) -> Cursor {
    for pixel in picture.pixels_mut().as_chunks_mut::<4>().0 {
        let alpha = u16::from(pixel[3]);
        for part in &mut pixel[..3] {
            *part = (u16::from(*part) * 255 + alpha / 2)
                .checked_div(alpha)
                .unwrap_or(0)
                .min(255) as u8;
        }
    }
    Cursor::new(rect, picture.pixels().to_vec())
}

fn bitmap(rect: Rect) -> usize {
    usize::from(rect.width).div_ceil(8) * usize::from(rect.height)
}

fn bit(bitmap: &[u8], rect: Rect, index: usize) -> bool {
    let width = usize::from(rect.width);
    let (row, column) = (index / width, index % width);
    bitmap[row * width.div_ceil(8) + column / 8] >> (7 - column % 8) & 1 != 0
}
