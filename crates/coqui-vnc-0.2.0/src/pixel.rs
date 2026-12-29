//! How a pixel looks on the wire, and how it becomes one of the picture.

use crate::wire::{Reader, Stop};

/// The layout of one pixel on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PixelFormat {
    /// The size of a pixel: 8, 16 or 32 bits.
    pub bits_per_pixel: u8,
    /// How many of those bits mean something.
    pub depth: u8,
    /// Whether the most significant byte comes first.
    pub big_endian: bool,
    /// Whether a pixel is its colour. Otherwise it is an index into the colour map.
    pub true_colour: bool,
    /// The largest value of red.
    pub red_max: u16,
    /// The largest value of green.
    pub green_max: u16,
    /// The largest value of blue.
    pub blue_max: u16,
    /// How far red is shifted to the left.
    pub red_shift: u8,
    /// How far green is shifted to the left.
    pub green_shift: u8,
    /// How far blue is shifted to the left.
    pub blue_shift: u8,
}

impl PixelFormat {
    /// Four bytes: blue, green, red and an unused one. A [`crate::Picture`] holds the same, so it is the cheapest.
    pub const BGRX: Self = Self::bytes(16, 8, 0);
    /// Four bytes: red, green, blue and an unused one.
    pub const RGBX: Self = Self::bytes(0, 8, 16);

    const fn bytes(red_shift: u8, green_shift: u8, blue_shift: u8) -> Self {
        Self {
            bits_per_pixel: 32,
            depth: 24,
            big_endian: false,
            true_colour: true,
            red_max: 255,
            green_max: 255,
            blue_max: 255,
            red_shift,
            green_shift,
            blue_shift,
        }
    }

    /// Reads the 16 bytes of a format.
    pub(crate) fn read(input: &mut Reader<'_>) -> Result<Self, Stop> {
        let format = Self {
            bits_per_pixel: input.u8()?,
            depth: input.u8()?,
            big_endian: input.u8()? != 0,
            true_colour: input.u8()? != 0,
            red_max: input.u16()?,
            green_max: input.u16()?,
            blue_max: input.u16()?,
            red_shift: input.u8()?,
            green_shift: input.u8()?,
            blue_shift: input.u8()?,
        };
        input.bytes(3)?;
        Ok(format)
    }

    pub(crate) fn write(self, out: &mut Vec<u8>) {
        out.extend([
            self.bits_per_pixel,
            self.depth,
            u8::from(self.big_endian),
            u8::from(self.true_colour),
        ]);
        for max in self.maxes() {
            out.extend(max.to_be_bytes());
        }
        out.extend(self.shifts());
        out.extend([0; 3]);
    }

    /// Whether pixels of this format can be read here.
    #[must_use]
    pub fn is_supported(&self) -> bool {
        let inside = |shift: &u8| *shift < self.bits_per_pixel;
        matches!(self.bits_per_pixel, 8 | 16 | 32)
            && (!self.true_colour || self.shifts().iter().all(inside))
    }

    fn maxes(&self) -> [u16; 3] {
        [self.red_max, self.green_max, self.blue_max]
    }

    fn shifts(&self) -> [u8; 3] {
        [self.red_shift, self.green_shift, self.blue_shift]
    }
}

/// A pixel in the picture's order: blue, green, red, alpha.
pub(crate) type Colour = [u8; 4];

/// The colours that pixels stand for when they are indexes.
#[derive(Debug, Clone, Default)]
pub(crate) struct ColourMap(Vec<Colour>);

impl ColourMap {
    pub(crate) fn set(&mut self, index: usize, rgb: [u16; 3]) {
        if self.0.len() <= index {
            self.0.resize(index + 1, [0, 0, 0, 255]);
        }
        let [red, green, blue] = rgb.map(|part| part.to_be_bytes()[0]);
        self.0[index] = [blue, green, red, 255];
    }

    fn get(&self, index: usize) -> Colour {
        self.0.get(index).copied().unwrap_or([0, 0, 0, 255])
    }
}

#[derive(Debug, Clone, Copy)]
enum Layout {
    /// Each part is a whole byte, at these places. Alpha, where there is one, too.
    Bytes {
        red: usize,
        green: usize,
        blue: usize,
        alpha: Option<usize>,
    },
    /// The parts are bits of one number.
    Bits { maxes: [u16; 3], shifts: [u8; 3] },
    /// The number is an index into the colour map.
    Index,
}

/// Reads pixels of one format and size.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Pixels<'a> {
    /// The bytes one pixel takes.
    pub(crate) size: usize,
    big_endian: bool,
    layout: Layout,
    map: &'a ColourMap,
}

/// The three ways one format is written, depending on the encoding.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Forms<'a> {
    /// As the format describes a pixel.
    pub(crate) plain: Pixels<'a>,
    /// The shorter pixels of ZRLE and TRLE: the unused byte of a 32-bit pixel is left out.
    pub(crate) compact: Pixels<'a>,
    /// The shorter pixels of Tight: red, green and blue, whatever their order in the format.
    pub(crate) tight: Pixels<'a>,
}

impl<'a> Forms<'a> {
    pub(crate) fn new(format: &PixelFormat, map: &'a ColourMap) -> Self {
        Self {
            plain: Pixels::plain(format, map),
            compact: Pixels::compact(format, map),
            tight: Pixels::tight(format, map),
        }
    }

    /// The pixels of a cursor with alpha: red, green, blue and alpha, whatever the format is.
    pub(crate) fn with_alpha(map: &'a ColourMap) -> Self {
        let pixels = Pixels {
            size: 4,
            big_endian: false,
            layout: Layout::Bytes {
                red: 0,
                green: 1,
                blue: 2,
                alpha: Some(3),
            },
            map,
        };
        Self {
            plain: pixels,
            compact: pixels,
            tight: pixels,
        }
    }
}

impl<'a> Pixels<'a> {
    fn plain(format: &PixelFormat, map: &'a ColourMap) -> Self {
        Self::parts(format, map, usize::from(format.bits_per_pixel / 8), 0)
    }

    fn compact(format: &PixelFormat, map: &'a ColourMap) -> Self {
        let plain = Self::plain(format, map);
        if !format.true_colour || format.bits_per_pixel != 32 || format.depth > 24 {
            return plain;
        }
        let used = format
            .maxes()
            .into_iter()
            .zip(format.shifts())
            .fold(0_u64, |used, (max, shift)| used | u64::from(max) << shift);
        if used < 1 << 24 {
            Self::parts(format, map, 3, 0)
        } else if used & 0xff == 0 && used < 1 << 32 {
            Self::parts(format, map, 3, 8)
        } else {
            plain
        }
    }

    fn tight(format: &PixelFormat, map: &'a ColourMap) -> Self {
        let short = format.true_colour
            && format.bits_per_pixel == 32
            && format.depth == 24
            && format.maxes() == [255; 3];
        if !short {
            return Self::plain(format, map);
        }
        Self {
            size: 3,
            big_endian: false,
            layout: Layout::Bytes {
                red: 0,
                green: 1,
                blue: 2,
                alpha: None,
            },
            map,
        }
    }

    /// Pixels of `size` bytes, from which the lowest `dropped` bits are left out.
    fn parts(format: &PixelFormat, map: &'a ColourMap, size: usize, dropped: u8) -> Self {
        let shifts = format.shifts().map(|shift| shift.saturating_sub(dropped));
        let whole = |shift: u8| shift.is_multiple_of(8) && usize::from(shift / 8) < size;
        let layout = if !format.true_colour {
            Layout::Index
        } else if format.maxes() == [255; 3] && shifts.into_iter().all(whole) {
            let [red, green, blue] = shifts.map(|shift| {
                let place = usize::from(shift / 8);
                if format.big_endian {
                    size - 1 - place
                } else {
                    place
                }
            });
            Layout::Bytes {
                red,
                green,
                blue,
                alpha: None,
            }
        } else {
            Layout::Bits {
                maxes: format.maxes(),
                shifts,
            }
        };
        Self {
            size,
            big_endian: format.big_endian,
            layout,
            map,
        }
    }

    fn number(&self, pixel: &[u8]) -> u32 {
        let add = |number: u32, byte: &u8| number << 8 | u32::from(*byte);
        if self.big_endian {
            pixel.iter().fold(0, add)
        } else {
            pixel.iter().rev().fold(0, add)
        }
    }

    /// The colour of one pixel, which is `size` bytes.
    pub(crate) fn colour(&self, pixel: &[u8]) -> Colour {
        match self.layout {
            Layout::Bytes {
                red,
                green,
                blue,
                alpha,
            } => [
                pixel[blue],
                pixel[green],
                pixel[red],
                alpha.map_or(255, |alpha| pixel[alpha]),
            ],
            Layout::Bits { maxes, .. } => stretch(self.split(pixel), maxes),
            Layout::Index => self.map.get(self.number(pixel) as usize),
        }
    }

    /// The pixels of `from`, drawn into a row of the picture. The shorter of the two decides.
    pub(crate) fn draw(&self, from: &[u8], row: &mut [u8]) {
        let pairs = from.chunks_exact(self.size).zip(row.as_chunks_mut::<4>().0);
        match self.layout {
            Layout::Bytes {
                red: 2,
                green: 1,
                blue: 0,
                alpha: None,
            } => {
                for (from, into) in pairs {
                    into.copy_from_slice(&[from[0], from[1], from[2], 255]);
                }
            }
            _ => {
                for (from, into) in pairs {
                    into.copy_from_slice(&self.colour(from));
                }
            }
        }
    }

    /// The largest red, green and blue. `None` where pixels are indexes.
    pub(crate) fn maxes(&self) -> Option<[u16; 3]> {
        match self.layout {
            Layout::Bytes { .. } => Some([255; 3]),
            Layout::Bits { maxes, .. } => Some(maxes),
            Layout::Index => None,
        }
    }

    /// Red, green and blue as they are on the wire, before they are stretched to a byte.
    pub(crate) fn split(&self, pixel: &[u8]) -> [u16; 3] {
        match self.layout {
            Layout::Bytes {
                red, green, blue, ..
            } => [red, green, blue].map(|place| u16::from(pixel[place])),
            Layout::Bits { maxes, shifts } => {
                let number = self.number(pixel);
                core::array::from_fn(|part| (number >> shifts[part]) as u16 & maxes[part])
            }
            Layout::Index => [0; 3],
        }
    }
}

/// Red, green and blue out of `maxes`, as a colour of the picture.
pub(crate) fn stretch(parts: [u16; 3], maxes: [u16; 3]) -> Colour {
    let [red, green, blue] = core::array::from_fn(|part| {
        let max = u32::from(maxes[part]).max(1);
        ((u32::from(parts[part]) * 255 + max / 2) / max).min(255) as u8
    });
    [blue, green, red, 255]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgb565(big_endian: bool) -> PixelFormat {
        PixelFormat {
            bits_per_pixel: 16,
            depth: 16,
            big_endian,
            true_colour: true,
            red_max: 31,
            green_max: 63,
            blue_max: 31,
            red_shift: 11,
            green_shift: 5,
            blue_shift: 0,
        }
    }

    #[test]
    fn a_format_survives_the_wire() {
        for format in [PixelFormat::BGRX, PixelFormat::RGBX, rgb565(true)] {
            let mut bytes = Vec::new();
            format.write(&mut bytes);
            assert_eq!(bytes.len(), 16);
            assert_eq!(PixelFormat::read(&mut Reader::new(&bytes)).unwrap(), format);
        }
    }

    #[test]
    fn every_layout_gives_the_same_orange() {
        let map = ColourMap::default();
        let orange = [0, 128, 255, 255];
        let bgrx = PixelFormat::BGRX;
        let big = PixelFormat {
            big_endian: true,
            ..bgrx
        };
        let high = PixelFormat {
            red_shift: 24,
            green_shift: 16,
            blue_shift: 8,
            ..bgrx
        };
        let cases: [(Pixels<'_>, &[u8]); 9] = [
            (Pixels::plain(&bgrx, &map), &[0, 128, 255, 7]),
            (Pixels::plain(&PixelFormat::RGBX, &map), &[255, 128, 0, 7]),
            (Pixels::plain(&big, &map), &[7, 255, 128, 0]),
            (Pixels::compact(&bgrx, &map), &[0, 128, 255]),
            (Pixels::compact(&big, &map), &[255, 128, 0]),
            (Pixels::compact(&high, &map), &[0, 128, 255]),
            (Pixels::tight(&bgrx, &map), &[255, 128, 0]),
            (Forms::with_alpha(&map).plain, &[255, 128, 0, 255]),
            (Pixels::plain(&high, &map), &[7, 0, 128, 255]),
        ];
        for (pixels, bytes) in cases {
            assert_eq!(pixels.size, bytes.len());
            assert_eq!(pixels.colour(bytes), orange);
            let mut row = [0; 4];
            pixels.draw(bytes, &mut row);
            assert_eq!(row, orange);
        }
    }

    #[test]
    fn short_pixels_are_stretched_to_the_whole_range() {
        let map = ColourMap::default();
        for (big_endian, bytes) in [(true, [0xf8, 0x1f]), (false, [0x1f, 0xf8])] {
            let forms = Forms::new(&rgb565(big_endian), &map);
            assert_eq!(forms.plain.colour(&bytes), [255, 0, 255, 255]);
            assert_eq!((forms.tight.size, forms.compact.size), (2, 2));
        }
    }

    #[test]
    fn indexes_go_through_the_map() {
        let mut map = ColourMap::default();
        map.set(3, [0xffff, 0x8000, 0]);
        let format = PixelFormat {
            bits_per_pixel: 8,
            depth: 8,
            true_colour: false,
            ..PixelFormat::BGRX
        };
        let pixels = Pixels::plain(&format, &map);
        assert_eq!(pixels.colour(&[3]), [0, 128, 255, 255]);
        assert_eq!(pixels.colour(&[200]), [0, 0, 0, 255]);
        assert_eq!(pixels.maxes(), None);
    }

    #[test]
    fn a_format_that_cannot_be_read_is_told() {
        assert!(PixelFormat::BGRX.is_supported());
        let odd = |bits_per_pixel, red_shift| PixelFormat {
            bits_per_pixel,
            red_shift,
            ..PixelFormat::BGRX
        };
        assert!(!odd(24, 16).is_supported());
        assert!(!odd(0, 0).is_supported());
        assert!(!odd(32, 32).is_supported());
    }
}
