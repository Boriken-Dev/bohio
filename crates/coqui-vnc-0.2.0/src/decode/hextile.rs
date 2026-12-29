//! Hextile: tiles of 16 by 16, each raw or a background with small rectangles on it.

use crate::picture::{Picture, Rect};
use crate::pixel::{Colour, Pixels};
use crate::wire::{Reader, Stop};

pub(super) const SIDE: u16 = 16;

const RAW: u8 = 1;
const BACKGROUND: u8 = 2;
const FOREGROUND: u8 = 4;
const SUBRECTS: u8 = 8;
const COLOURED: u8 = 16;

/// The colours a tile leaves to the next one.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Carried {
    background: Colour,
    foreground: Colour,
}

impl Default for Carried {
    fn default() -> Self {
        Self {
            background: [0, 0, 0, 255],
            foreground: [0, 0, 0, 255],
        }
    }
}

/// Draws one tile. `carried` changes only once the whole tile has been read.
pub(super) fn tile(
    input: &mut Reader<'_>,
    pixels: &Pixels<'_>,
    tile: Rect,
    carried: &mut Carried,
    target: &mut Picture,
) -> Result<(), Stop> {
    let mask = input.u8()?;
    if mask & RAW != 0 {
        let row = usize::from(tile.width) * pixels.size;
        let data = input.bytes(row * usize::from(tile.height))?;
        for (y, row) in (tile.y..).zip(data.chunks_exact(row)) {
            pixels.draw(row, target.row_mut(tile.x, y, tile.width));
        }
        return Ok(());
    }

    let mut colours = *carried;
    if mask & BACKGROUND != 0 {
        colours.background = pixels.colour(input.bytes(pixels.size)?);
    }
    if mask & FOREGROUND != 0 {
        colours.foreground = pixels.colour(input.bytes(pixels.size)?);
    }
    target.fill(tile, colours.background);
    let count = if mask & SUBRECTS != 0 { input.u8()? } else { 0 };
    for _ in 0..count {
        let colour = if mask & COLOURED != 0 {
            pixels.colour(input.bytes(pixels.size)?)
        } else {
            colours.foreground
        };
        let [place, size] = input.array()?;
        let (x, y) = (u16::from(place >> 4), u16::from(place & 15));
        let (width, height) = (u16::from(size >> 4) + 1, u16::from(size & 15) + 1);
        let part = Rect::new(
            tile.x.saturating_add(x),
            tile.y.saturating_add(y),
            width.min(tile.width.saturating_sub(x)),
            height.min(tile.height.saturating_sub(y)),
        );
        target.fill(part, colour);
    }
    *carried = colours;
    Ok(())
}
