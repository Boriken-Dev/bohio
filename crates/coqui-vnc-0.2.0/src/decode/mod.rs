//! What the rectangles of an update hold.
//!
//! A rectangle is drawn in steps. A step that finds too few bytes changes nothing but pixels it will draw again, so it
//! can be repeated from its start once more bytes are there.

mod cursor;
mod hextile;
mod inflate;
mod tight;
mod tile;

pub use cursor::Cursor;
pub(crate) use cursor::{check, coloured, two_colours, with_alpha};
pub(crate) use inflate::Inflate;

use crate::Error;
use crate::picture::{Picture, Rect};
use crate::pixel::Forms;
use crate::wire::{Reader, Source as _, Stop};

/// The most bytes one step may ask to have at once.
const MAX_PAYLOAD: usize = 256 * 1024 * 1024;

/// The next `size` bytes, unless that is more than anybody should send at once.
pub(crate) fn payload<'a>(input: &mut Reader<'a>, size: usize) -> Result<&'a [u8], Stop> {
    if size > MAX_PAYLOAD {
        return Err(Error::TooLarge {
            what: "one piece of data",
            size: size as u64,
        }
        .into());
    }
    input.bytes(size)
}

/// How pixels are written. All of these can be read here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Encoding {
    /// Every pixel as it is.
    Raw,
    /// Pixels that are already somewhere in the picture.
    CopyRect,
    /// Rectangles of one colour.
    Rre,
    /// As RRE, for small rectangles.
    CoRre,
    /// Tiles of 16 by 16 with rectangles of one colour.
    Hextile,
    /// Raw pixels, compressed.
    Zlib,
    /// Filled, filtered or JPEG, mostly compressed.
    Tight,
    /// As ZRLE, with small tiles and without the compression.
    Trle,
    /// Tiles of 64 by 64 with palettes and runs, compressed.
    Zrle,
}

impl Encoding {
    /// Every encoding, with the one that usually takes the fewest bytes first.
    pub const ALL: [Self; 9] = [
        Self::CopyRect,
        Self::Tight,
        Self::Zrle,
        Self::Trle,
        Self::Hextile,
        Self::Zlib,
        Self::CoRre,
        Self::Rre,
        Self::Raw,
    ];

    /// Its number on the wire.
    #[must_use]
    pub const fn number(self) -> i32 {
        match self {
            Self::Raw => 0,
            Self::CopyRect => 1,
            Self::Rre => 2,
            Self::CoRre => 4,
            Self::Hextile => 5,
            Self::Zlib => 6,
            Self::Tight => 7,
            Self::Trle => 15,
            Self::Zrle => 16,
        }
    }

    /// The encoding with this number.
    #[must_use]
    pub fn from_number(number: i32) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|encoding| encoding.number() == number)
    }
}

/// How far the drawing of a rectangle has come.
#[derive(Debug)]
pub(crate) enum Progress {
    Raw {
        row: u16,
    },
    Copy,
    Rre {
        left: Option<u32>,
        small: bool,
    },
    Hextile {
        tile: usize,
        carried: hextile::Carried,
    },
    Zlib,
    Tight,
    Trle {
        tile: usize,
        palette: Box<tile::Palette>,
    },
    Zrle,
}

impl From<Encoding> for Progress {
    fn from(encoding: Encoding) -> Self {
        match encoding {
            Encoding::Raw => Self::Raw { row: 0 },
            Encoding::CopyRect => Self::Copy,
            Encoding::Rre => Self::Rre {
                left: None,
                small: false,
            },
            Encoding::CoRre => Self::Rre {
                left: None,
                small: true,
            },
            Encoding::Hextile => Self::Hextile {
                tile: 0,
                carried: Default::default(),
            },
            Encoding::Zlib => Self::Zlib,
            Encoding::Tight => Self::Tight,
            Encoding::Trle => Self::Trle {
                tile: 0,
                palette: Default::default(),
            },
            Encoding::Zrle => Self::Zrle,
        }
    }
}

/// The compressed streams of a connection.
#[derive(Debug, Default)]
pub(crate) struct Decoders {
    zlib: Inflate,
    zrle: Inflate,
    tight: [Inflate; 4],
}

impl Decoders {
    /// Draws the next piece of `rect`. Answers whether the rectangle is complete.
    pub(crate) fn step(
        &mut self,
        progress: &mut Progress,
        input: &mut Reader<'_>,
        rect: Rect,
        forms: &Forms<'_>,
        target: &mut Picture,
    ) -> Result<bool, Stop> {
        let pixels = &forms.plain;
        let row_size = usize::from(rect.width) * pixels.size;
        match progress {
            Progress::Raw { row } => {
                if row_size > 0 && *row < rect.height {
                    let y = rect.y.saturating_add(*row);
                    let into = target.row_mut(rect.x, y, rect.width);
                    pixels.draw(input.bytes(row_size)?, into);
                    *row += 1;
                }
                return Ok(row_size == 0 || *row >= rect.height);
            }
            Progress::Copy => {
                let (x, y) = (input.u16()?, input.u16()?);
                target.copy(x, y, rect);
            }
            Progress::Rre { left, small } => match left {
                None => {
                    let count = input.u32()?;
                    let background = pixels.colour(input.bytes(pixels.size)?);
                    target.fill(rect, background);
                    *left = Some(count);
                    return Ok(count == 0);
                }
                Some(left) => {
                    if *left > 0 {
                        let (colour, part) = subrectangle(input, forms, rect, *small)?;
                        target.fill(part, colour);
                        *left -= 1;
                    }
                    return Ok(*left == 0);
                }
            },
            Progress::Hextile { tile, carried } => {
                if let Some(part) = rect.tile(hextile::SIDE, *tile) {
                    hextile::tile(input, pixels, part, carried, target)?;
                    *tile += 1;
                }
                return Ok(rect.tile(hextile::SIDE, *tile).is_none());
            }
            Progress::Trle { tile, palette } => {
                if let Some(part) = rect.tile(16, *tile) {
                    tile::tile(input, &forms.compact, part, Some(palette), target)?;
                    *tile += 1;
                }
                return Ok(rect.tile(16, *tile).is_none());
            }
            Progress::Zlib => {
                let mut data = self.zlib.open(compressed(input)?);
                for row in 0..rect.height {
                    let into = target.row_mut(rect.x, rect.y.saturating_add(row), rect.width);
                    pixels.draw(data.take(row_size)?, into);
                }
                data.finish()?;
            }
            Progress::Zrle => {
                let mut data = self.zrle.open(compressed(input)?);
                for part in (0..).map_while(|index| rect.tile(64, index)) {
                    tile::tile(&mut data, &forms.compact, part, None, target)?;
                }
                data.finish()?;
            }
            Progress::Tight => {
                tight::rectangle(input, &forms.tight, rect, &mut self.tight, target)?;
            }
        }
        Ok(true)
    }
}

/// A length and that many compressed bytes.
fn compressed<'a>(input: &mut Reader<'a>) -> Result<&'a [u8], Stop> {
    let size = input.u32()? as usize;
    payload(input, size)
}

/// One rectangle of RRE, or of CoRRE where the numbers are `small`.
fn subrectangle(
    input: &mut Reader<'_>,
    forms: &Forms<'_>,
    rect: Rect,
    small: bool,
) -> Result<([u8; 4], Rect), Stop> {
    let colour = forms.plain.colour(input.bytes(forms.plain.size)?);
    let [x, y, width, height] = if small {
        input.array::<4>()?.map(u16::from)
    } else {
        [input.u16()?, input.u16()?, input.u16()?, input.u16()?]
    };
    let part = Rect::new(
        rect.x.saturating_add(x),
        rect.y.saturating_add(y),
        width.min(rect.width.saturating_sub(x)),
        height.min(rect.height.saturating_sub(y)),
    );
    Ok((colour, part))
}

#[cfg(test)]
mod tests;
