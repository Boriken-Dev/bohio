//! Tight: a filled rectangle, a JPEG picture, or filtered pixels in one of four compressed streams.

use zune_core::bytestream::ZCursor;
use zune_core::colorspace::ColorSpace;
use zune_core::options::DecoderOptions;
use zune_jpeg::JpegDecoder;

use super::{Inflate, payload};
use crate::Error;
use crate::picture::{Picture, Rect};
use crate::pixel::{Colour, Pixels, stretch};
use crate::wire::{Reader, Source, Stop};

/// Filtered data shorter than this is sent as it is.
const SMALLEST_COMPRESSED: usize = 12;

const FILL: u8 = 8;
const JPEG: u8 = 9;
const UNCOMPRESSED: u8 = 10;
const UNCOMPRESSED_FILTERED: u8 = 14;

/// How pixels were prepared for the compression.
enum Filter {
    None,
    /// Indexes into these colours; of one bit where there are two.
    Palette(Vec<Colour>),
    /// Differences from what the pixels around let expect.
    Gradient,
}

/// Draws a whole rectangle.
pub(super) fn rectangle(
    input: &mut Reader<'_>,
    pixels: &Pixels<'_>,
    rect: Rect,
    streams: &mut [Inflate; 4],
    target: &mut Picture,
) -> Result<(), Stop> {
    let control = input.u8()?;
    let method = control >> 4;
    match method {
        FILL => {
            let colour = pixels.colour(input.bytes(pixels.size)?);
            reset(control, streams);
            target.fill(rect, colour);
        }
        JPEG => {
            let size = compact_length(input)?;
            let data = input.bytes(size)?;
            reset(control, streams);
            jpeg(data, rect, target)?;
        }
        0..=7 | UNCOMPRESSED | UNCOMPRESSED_FILTERED => {
            let filter = if method & 4 == 0 {
                Filter::None
            } else {
                filter(input, pixels)?
            };
            let width = usize::from(rect.width);
            let row = match &filter {
                Filter::Palette(colours) if colours.len() <= 2 => width.div_ceil(8),
                Filter::Palette(_) => width,
                Filter::None | Filter::Gradient => width * pixels.size,
            };
            let size = row * usize::from(rect.height);
            if method > 7 || size < SMALLEST_COMPRESSED {
                let mut data = Reader::new(payload(input, size)?);
                reset(control, streams);
                rows(&mut data, row, &filter, pixels, rect, target)?;
            } else {
                let size = compact_length(input)?;
                let data = input.bytes(size)?;
                reset(control, streams);
                let mut data = streams[usize::from(method & 3)].open(data);
                rows(&mut data, row, &filter, pixels, rect, target)?;
                data.finish()?;
            }
        }
        _ => return Err(Error::Malformed("an unknown Tight compression").into()),
    }
    Ok(())
}

fn reset(control: u8, streams: &mut [Inflate; 4]) {
    for (bit, stream) in streams.iter_mut().enumerate() {
        if control >> bit & 1 != 0 {
            stream.reset();
        }
    }
}

/// A length in one to three bytes, seven bits in each but the last.
fn compact_length(input: &mut Reader<'_>) -> Result<usize, Stop> {
    let mut length = 0;
    for shift in [0, 7, 14] {
        let byte = usize::from(input.u8()?);
        if shift == 14 {
            length |= byte << shift;
            break;
        }
        length |= (byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            break;
        }
    }
    Ok(length)
}

fn filter(input: &mut Reader<'_>, pixels: &Pixels<'_>) -> Result<Filter, Stop> {
    match input.u8()? {
        0 => Ok(Filter::None),
        1 => {
            let count = usize::from(input.u8()?) + 1;
            let data = input.bytes(count * pixels.size)?;
            let colours = data.chunks_exact(pixels.size);
            Ok(Filter::Palette(
                colours.map(|pixel| pixels.colour(pixel)).collect(),
            ))
        }
        2 => Ok(Filter::Gradient),
        _ => Err(Error::Malformed("an unknown Tight filter").into()),
    }
}

/// Draws the filtered rows of `size` bytes that `data` holds.
fn rows(
    data: &mut impl Source,
    size: usize,
    filter: &Filter,
    pixels: &Pixels<'_>,
    rect: Rect,
    target: &mut Picture,
) -> Result<(), Stop> {
    let lines = (0..rect.height).map(|row| rect.y.saturating_add(row));
    match filter {
        Filter::None => {
            for y in lines {
                pixels.draw(data.take(size)?, target.row_mut(rect.x, y, rect.width));
            }
        }
        Filter::Palette(colours) => {
            let one_bit = colours.len() <= 2;
            for y in lines {
                let data = data.take(size)?;
                let row = target.row_mut(rect.x, y, rect.width);
                for (column, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    let index = if one_bit {
                        data[column / 8] >> (7 - column % 8) & 1
                    } else {
                        data[column]
                    };
                    let colour = colours
                        .get(usize::from(index))
                        .ok_or(Error::Malformed("a colour outside the palette"))?;
                    pixel.copy_from_slice(colour);
                }
            }
        }
        Filter::Gradient => {
            let maxes = pixels
                .maxes()
                .ok_or(Error::Malformed("a gradient of colour indexes"))?;
            // One more than the row at the front, for what lies left of the first pixel.
            let mut above = vec![[0_u16; 3]; usize::from(rect.width) + 1];
            for y in lines {
                let data = data.take(size)?;
                let mut left = [0_u16; 3];
                let mut corner = [0_u16; 3];
                for (pixel, above) in data.chunks_exact(pixels.size).zip(&mut above[1..]) {
                    let difference = pixels.split(pixel);
                    let value = core::array::from_fn(|part| {
                        let around = i32::from(left[part]) + i32::from(above[part])
                            - i32::from(corner[part]);
                        let expected = around.clamp(0, i32::from(maxes[part])) as u16;
                        expected.wrapping_add(difference[part]) & maxes[part]
                    });
                    corner = *above;
                    left = value;
                    *above = value;
                }
                let row = target.row_mut(rect.x, y, rect.width);
                for (pixel, value) in row.as_chunks_mut::<4>().0.iter_mut().zip(&above[1..]) {
                    pixel.copy_from_slice(&stretch(*value, maxes));
                }
            }
        }
    }
    Ok(())
}

fn jpeg(data: &[u8], rect: Rect, target: &mut Picture) -> Result<(), Error> {
    let options = DecoderOptions::default()
        .jpeg_set_out_colorspace(ColorSpace::BGRA)
        .set_max_width(usize::from(rect.width))
        .set_max_height(usize::from(rect.height));
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(data), options);
    let wrong = Error::Malformed("a JPEG picture");
    let Ok(picture) = decoder.decode() else {
        return Err(wrong);
    };
    if decoder.dimensions() != Some((rect.width.into(), rect.height.into()))
        || picture.len() != rect.area() * 4
    {
        return Err(wrong);
    }
    let lines = (0..rect.height).map(|row| rect.y.saturating_add(row));
    for (y, line) in lines.zip(picture.chunks_exact(usize::from(rect.width) * 4)) {
        let row = target.row_mut(rect.x, y, rect.width);
        row.copy_from_slice(&line[..row.len()]);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pixel::{ColourMap, Forms, PixelFormat};

    fn draw(data: &[u8], width: u16, height: u16, format: PixelFormat) -> Result<Picture, Stop> {
        let map = ColourMap::default();
        let mut target = Picture::new(width, height);
        let mut reader = Reader::new(data);
        rectangle(
            &mut reader,
            &Forms::new(&format, &map).tight,
            Rect::new(0, 0, width, height),
            &mut Default::default(),
            &mut target,
        )?;
        assert_eq!(reader.taken(), data.len());
        Ok(target)
    }

    #[test]
    fn a_length_takes_one_to_three_bytes() {
        for (bytes, length) in [
            ([0x7f].as_slice(), 127),
            (&[0x90, 0x4e], 10_000),
            (&[0xff, 0xff, 0xff], 4_194_303),
        ] {
            let mut reader = Reader::new(bytes);
            assert_eq!(compact_length(&mut reader).unwrap(), length);
            assert_eq!(reader.taken(), bytes.len());
        }
    }

    #[test]
    fn a_fill_is_red_green_and_blue() {
        let picture = draw(&[0x80, 1, 2, 3], 2, 1, PixelFormat::BGRX).unwrap();
        assert_eq!(picture.pixels(), [3, 2, 1, 255, 3, 2, 1, 255]);
    }

    #[test]
    fn small_data_is_not_compressed() {
        let palette = [0x40, 1, 1, 0, 0, 10, 0, 0, 20, 0b0100_0000];
        let picture = draw(&palette, 3, 1, PixelFormat::BGRX).unwrap();
        let blues: Vec<u8> = picture
            .pixels()
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| p[0])
            .collect();
        assert_eq!(blues, [10, 20, 10]);
        assert!(
            draw(
                &[0x40, 1, 0, 0, 0, 10, 0b0100_0000],
                3,
                1,
                PixelFormat::BGRX
            )
            .is_err()
        );
    }

    #[test]
    fn a_gradient_adds_up() {
        // Every difference is one more than what the pixels around let expect.
        let data = [&[0xe0, 2][..], &[1; 12]].concat();
        let picture = draw(&data, 2, 2, PixelFormat::BGRX).unwrap();
        let blues: Vec<u8> = picture
            .pixels()
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| p[0])
            .collect();
        assert_eq!(blues, [1, 2, 2, 4]);
    }

    #[test]
    fn wrong_methods_and_filters_are_refused() {
        for data in [[0xf0, 0, 0, 0], [0x40, 3, 0, 0], [0x90, 2, 0, 0]] {
            let drawn = draw(&data, 1, 1, PixelFormat::BGRX);
            assert!(matches!(drawn, Err(Stop::Failed(Error::Malformed(_)))));
        }
    }
}
