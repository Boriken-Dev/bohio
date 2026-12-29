//! The tiles of ZRLE (64 by 64, inside a compressed stream) and TRLE (16 by 16, straight from the wire).

use crate::Error;
use crate::picture::{Picture, Rect};
use crate::pixel::{Colour, Pixels};
use crate::wire::{Source, Stop};

/// The colours of a tile, as many as an encoding allows.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Palette {
    colours: [Colour; 128],
    size: usize,
}

impl Default for Palette {
    fn default() -> Self {
        Self {
            colours: [[0, 0, 0, 255]; 128],
            size: 0,
        }
    }
}

impl Palette {
    fn read(source: &mut impl Source, pixels: &Pixels<'_>, size: usize) -> Result<Self, Stop> {
        let mut palette = Self {
            size,
            ..Self::default()
        };
        let data = source.take(size * pixels.size)?;
        for (colour, pixel) in palette
            .colours
            .iter_mut()
            .zip(data.chunks_exact(pixels.size))
        {
            *colour = pixels.colour(pixel);
        }
        Ok(palette)
    }

    fn get(&self, index: u8) -> Result<Colour, Error> {
        self.colours[..self.size]
            .get(usize::from(index))
            .copied()
            .ok_or(Error::Malformed("a colour outside the palette"))
    }
}

/// How one tile is written.
#[derive(Debug, Clone, Copy)]
enum Kind {
    Raw,
    Solid,
    /// Each pixel is an index of 1, 2 or 4 bits.
    Packed(Palette),
    /// A colour and how often it follows.
    Runs,
    /// An index and how often its colour follows.
    IndexRuns(Palette),
}

/// Draws one tile. `kept` is the palette the next tile may use again, where the encoding has that; it changes only once
/// the whole tile has been read.
pub(super) fn tile(
    source: &mut impl Source,
    pixels: &Pixels<'_>,
    tile: Rect,
    mut kept: Option<&mut Palette>,
    target: &mut Picture,
) -> Result<(), Stop> {
    let number = source.byte()?;
    let kind = match (number, kept.as_deref()) {
        (0, _) => Kind::Raw,
        (1, _) => Kind::Solid,
        (2..=16, _) => Kind::Packed(Palette::read(source, pixels, usize::from(number))?),
        (127, Some(palette)) if palette.size > 0 && palette.size <= 16 => Kind::Packed(*palette),
        (128, _) => Kind::Runs,
        (129, Some(palette)) if palette.size > 0 => Kind::IndexRuns(*palette),
        (130.., _) => Kind::IndexRuns(Palette::read(source, pixels, usize::from(number - 128))?),
        _ => return Err(Error::Malformed("a tile of an unknown kind").into()),
    };

    match &kind {
        Kind::Raw => {
            for y in rows(tile) {
                let row = source.take(usize::from(tile.width) * pixels.size)?;
                pixels.draw(row, target.row_mut(tile.x, y, tile.width));
            }
        }
        Kind::Solid => {
            let colour = pixels.colour(source.take(pixels.size)?);
            target.fill(tile, colour);
        }
        Kind::Packed(palette) => packed(source, palette, tile, target)?,
        Kind::Runs => runs(tile, target, || {
            let colour = pixels.colour(source.take(pixels.size)?);
            Ok((colour, length(source)?))
        })?,
        Kind::IndexRuns(palette) => runs(tile, target, || {
            let index = source.byte()?;
            let colour = palette.get(index & 0x7f)?;
            let length = if index & 0x80 == 0 {
                1
            } else {
                length(source)?
            };
            Ok((colour, length))
        })?,
    }

    if let (Some(kept), Kind::Packed(palette) | Kind::IndexRuns(palette)) = (&mut kept, kind) {
        **kept = palette;
    }
    Ok(())
}

fn rows(tile: Rect) -> impl Iterator<Item = u16> {
    (0..tile.height).map(move |row| tile.y.saturating_add(row))
}

fn packed(
    source: &mut impl Source,
    palette: &Palette,
    tile: Rect,
    target: &mut Picture,
) -> Result<(), Stop> {
    let bits: usize = match palette.size {
        ..=2 => 1,
        3 | 4 => 2,
        _ => 4,
    };
    let mask = (1_u8 << bits) - 1;
    for y in rows(tile) {
        let data = source.take((usize::from(tile.width) * bits).div_ceil(8))?;
        let row = target.row_mut(tile.x, y, tile.width);
        for (column, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let bit = column * bits;
            let index = data[bit / 8] >> (8 - bits - bit % 8) & mask;
            pixel.copy_from_slice(&palette.get(index)?);
        }
    }
    Ok(())
}

/// One more than the sum of the bytes up to the first that is not 255.
fn length(source: &mut impl Source) -> Result<usize, Stop> {
    let mut length = 1;
    loop {
        let byte = source.byte()?;
        length += usize::from(byte);
        if length > 64 * 64 {
            return Err(Error::Malformed("a run longer than its tile").into());
        }
        if byte != 255 {
            return Ok(length);
        }
    }
}

/// Fills the tile with runs, each going on from the end of a row to the start of the next.
fn runs(
    tile: Rect,
    target: &mut Picture,
    mut next: impl FnMut() -> Result<(Colour, usize), Stop>,
) -> Result<(), Stop> {
    let (width, area) = (usize::from(tile.width), tile.area());
    let mut at = 0;
    while at < area {
        let (colour, mut left) = next()?;
        if left > area - at {
            return Err(Error::Malformed("a run longer than its tile").into());
        }
        while left > 0 {
            let (row, column) = (at / width, at % width);
            let count = left.min(width - column);
            let x = tile.x.saturating_add(column as u16);
            let y = tile.y.saturating_add(row as u16);
            for pixel in target.row_mut(x, y, count as u16).as_chunks_mut::<4>().0 {
                pixel.copy_from_slice(&colour);
            }
            at += count;
            left -= count;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pixel::{ColourMap, Forms, PixelFormat};
    use crate::wire::Reader;

    /// Two by two pixels of these blues, drawn from `data`, with the palette that was kept.
    fn draw(data: &[u8], kept: Option<&mut Palette>) -> Result<Vec<u8>, Stop> {
        let map = ColourMap::default();
        let forms = Forms::new(&PixelFormat::BGRX, &map);
        let mut target = Picture::new(3, 2);
        let mut reader = Reader::new(data);
        tile(
            &mut reader,
            &forms.compact,
            Rect::new(0, 0, 3, 2),
            kept,
            &mut target,
        )?;
        assert_eq!(reader.taken(), data.len());
        Ok(target
            .pixels()
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| p[0])
            .collect())
    }

    #[test]
    fn every_kind_of_tile_is_drawn() {
        let raw = [0, 1, 0, 0, 2, 0, 0, 3, 0, 0, 4, 0, 0, 5, 0, 0, 6, 0, 0];
        assert_eq!(draw(&raw, None).unwrap(), [1, 2, 3, 4, 5, 6]);
        assert_eq!(draw(&[1, 9, 0, 0], None).unwrap(), [9; 6]);
        let two = [2, 7, 0, 0, 8, 0, 0, 0b0100_0000, 0b1010_0000];
        assert_eq!(draw(&two, None).unwrap(), [7, 8, 7, 8, 7, 8]);
        let three = [3, 7, 0, 0, 8, 0, 0, 9, 0, 0, 0b0001_1000, 0b1001_0000];
        assert_eq!(draw(&three, None).unwrap(), [7, 8, 9, 9, 8, 7]);
        let runs = [128, 7, 0, 0, 3, 8, 0, 0, 1];
        assert_eq!(draw(&runs, None).unwrap(), [7, 7, 7, 7, 8, 8]);
        let index_runs = [130, 7, 0, 0, 8, 0, 0, 0, 0x81, 4];
        assert_eq!(draw(&index_runs, None).unwrap(), [7, 8, 8, 8, 8, 8]);
    }

    #[test]
    fn a_kept_palette_is_used_again() {
        let mut kept = Palette::default();
        assert!(draw(&[127, 0, 0], Some(&mut kept)).is_err());
        let two = [2, 7, 0, 0, 8, 0, 0, 0, 0];
        draw(&two, Some(&mut kept)).unwrap();
        let packed = draw(&[127, 0b0100_0000, 0], Some(&mut kept));
        assert_eq!(packed.unwrap(), [7, 8, 7, 7, 7, 7]);
        let runs = draw(&[129, 1, 0x80, 4], Some(&mut kept));
        assert_eq!(runs.unwrap(), [8, 7, 7, 7, 7, 7]);
        assert!(draw(&[127, 0, 0], None).is_err());
    }

    #[test]
    fn a_tile_that_lies_is_refused() {
        for data in [
            [128, 7, 0, 0, 6].as_slice(),
            &[130, 7, 0, 0, 8, 0, 0, 2],
            &[3, 7, 0, 0, 8, 0, 0, 9, 0, 0, 0xff, 0xff],
            &[17, 0, 0, 0],
        ] {
            assert!(matches!(draw(data, None), Err(Stop::Failed(_))));
        }
        let endless = [&[128, 7, 0, 0][..], &[255; 100]].concat();
        assert!(matches!(draw(&endless, None), Err(Stop::Failed(_))));
        assert!(matches!(draw(&[128, 7, 0], None), Err(Stop::Short(4))));
    }
}
