// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Pictures in memory: how many bytes a pixel takes, and writing one with rows further apart than they are long.

use guatiao::Status;
use guatiao::library::ProviderError;

use crate::model::FrameHeader;
use crate::vocab::pixels;

/// The bytes a pixel of `format` ([`crate::vocab::pixels`]) takes; `None` for a format nobody here knows.
#[must_use]
pub fn bytes_per_pixel(format: &str) -> Option<usize> {
    match format {
        pixels::RGB8 => Some(3),
        pixels::RGBA8 | pixels::BGRA8 => Some(4),
        _ => None,
    }
}

/// How a picture of `size` in `format`, whose rows begin `stride` bytes apart, lies in a buffer of `room` bytes: the
/// bytes of a pixel, of a row's pixels, and from one row to the next.
///
/// # Errors
///
/// `BAD_VALUE` for a format nobody here knows, rows that overlap and a buffer that ends before the last row does.
pub fn layout(
    size: FrameHeader,
    format: &str,
    stride: u64,
    room: usize,
) -> Result<(usize, usize, usize), ProviderError> {
    let bad = |why: &str| ProviderError::new(Status::GUATIAO_ERR_BAD_VALUE, why);
    let pixel = bytes_per_pixel(format).ok_or_else(|| bad("no such pixel format"))?;
    let large = || bad("the picture does not fit memory");
    let row = usize::try_from(size.width)
        .ok()
        .and_then(|width| width.checked_mul(pixel))
        .ok_or_else(large)?;
    let stride = usize::try_from(stride).map_err(|_| large())?;
    if stride < row {
        return Err(bad("the rows are closer together than they are long"));
    }
    let needed = match usize::try_from(size.height).map_err(|_| large())? {
        0 => 0,
        rows => (rows - 1)
            .checked_mul(stride)
            .and_then(|before| before.checked_add(row))
            .ok_or_else(large)?,
    };
    if room < needed {
        return Err(bad("the buffer is too small"));
    }
    Ok((pixel, row, stride))
}

/// Writes the packed RGB picture `rgb` of `size` into `dst` as `format`, its rows `stride` bytes apart. What lies between
/// two rows is left as it is.
///
/// # Errors
///
/// As [`layout`], and `INTERNAL` when `rgb` is not of that size.
pub fn write_rgb(
    rgb: &[u8],
    size: FrameHeader,
    format: &str,
    stride: u64,
    dst: &mut [u8],
) -> Result<(), ProviderError> {
    let (pixel, row, stride) = layout(size, format, stride, dst.len())?;
    if rgb.len() as u64 != size.len() {
        return Err(ProviderError::new(
            Status::GUATIAO_ERR_INTERNAL,
            "the picture does not match its size",
        ));
    }
    if size.is_empty() {
        return Ok(());
    }
    for (from, to) in rgb
        .chunks_exact(row / pixel * 3)
        .zip(dst.chunks_mut(stride))
    {
        let to = &mut to[..row];
        match format {
            pixels::RGB8 => to.copy_from_slice(from),
            pixels::RGBA8 => {
                for (from, to) in from.as_chunks::<3>().0.iter().zip(to.as_chunks_mut().0) {
                    *to = [from[0], from[1], from[2], u8::MAX];
                }
            }
            _ => {
                for (from, to) in from.as_chunks::<3>().0.iter().zip(to.as_chunks_mut().0) {
                    *to = [from[2], from[1], from[0], u8::MAX];
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{layout, write_rgb};
    use crate::model::FrameHeader;
    use crate::vocab::pixels;

    const SIZE: FrameHeader = FrameHeader {
        width: 2,
        height: 2,
    };
    const RGB: [u8; 12] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];

    #[test]
    fn a_picture_is_written_in_each_format_and_the_gap_is_left() {
        let mut dst = [0; 20];
        write_rgb(&RGB, SIZE, pixels::BGRA8, 12, &mut dst).unwrap();
        assert_eq!(
            dst,
            [
                3, 2, 1, 255, 6, 5, 4, 255, 0, 0, 0, 0, 9, 8, 7, 255, 12, 11, 10, 255
            ]
        );
        let mut dst = [0; 16];
        write_rgb(&RGB, SIZE, pixels::RGBA8, 8, &mut dst).unwrap();
        assert_eq!(dst[8..12], [7, 8, 9, 255]);
        let mut dst = [0; 13];
        write_rgb(&RGB, SIZE, pixels::RGB8, 7, &mut dst).unwrap();
        assert_eq!(dst, [1, 2, 3, 4, 5, 6, 0, 7, 8, 9, 10, 11, 12]);
    }

    #[test]
    fn what_does_not_fit_is_refused() {
        assert!(layout(SIZE, "yuv", 8, 100).is_err());
        assert!(layout(SIZE, pixels::BGRA8, 7, 100).is_err());
        assert!(layout(SIZE, pixels::BGRA8, 8, 15).is_err());
        assert!(layout(SIZE, pixels::BGRA8, 8, 16).is_ok());
        let huge = FrameHeader {
            width: u64::MAX,
            height: u64::MAX,
        };
        assert!(layout(huge, pixels::BGRA8, u64::MAX, 16).is_err());
        assert!(write_rgb(&RGB[..9], SIZE, pixels::RGB8, 6, &mut [0; 12]).is_err());
    }
}
