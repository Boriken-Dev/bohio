//! One picture of the screen, as the phone's own `screencap` writes it: its width, its height and how its pixels are written,
//! four bytes each with the low byte first, on newer phones the colour space too, and then the rows.

use bohio_api::guatiao::library::ProviderError;
use bohio_api::model::{FrameHeader, RectModel};
use bohio_api::unavailable;

use crate::refuse;

/// How large the screen is as it is held now, and how many of its pixels make one point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Size {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) scale: f64,
}

/// Points of an inch, by which Android counts.
const POINTS: f64 = 160.0;

/// The size of the phone's own screen in what `dumpsys window displays` prints of each display: `Display: mDisplayId=0`, and
/// after it `init=1080x2340 420dpi cur=2340x1080 app=...`. While a video is made there is a display for that too, in any
/// order.
pub(crate) fn size(text: &str) -> Option<Size> {
    let mut own = true;
    text.lines().find_map(|line| {
        if let Some((_, id)) = line.split_once("mDisplayId=") {
            own = id.split_whitespace().next() == Some("0");
        }
        if !own {
            return None;
        }
        let (before, after) = line.split_once(" cur=")?;
        let (width, height) = after.split_whitespace().next()?.split_once('x')?;
        let side = |side: &str| {
            side.parse::<u32>()
                .ok()
                .filter(|side| (1..=0xffff).contains(side))
        };
        let dots = before
            .split_whitespace()
            .filter_map(|word| word.strip_suffix("dpi")?.parse::<u32>().ok())
            .next_back()
            .filter(|dots| *dots > 0);
        Some(Size {
            width: side(width)?,
            height: side(height)?,
            scale: dots.map_or(1.0, |dots| f64::from(dots) / POINTS),
        })
    })
}

/// How a pixel is written (`HardwareBuffer`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pixel {
    /// Red, green, blue, and a fourth byte when there are four.
    Bytes(usize),
    /// Five, six and five bits.
    Short,
}

pub(crate) struct Picture {
    pub(crate) width: usize,
    pub(crate) height: usize,
    pixel: Pixel,
    data: Vec<u8>,
    /// Where the rows begin.
    start: usize,
}

impl Picture {
    pub(crate) fn read(data: Vec<u8>) -> Result<Self, ProviderError> {
        let number = |at: usize| {
            let bytes = data.get(at..at + 4)?.try_into().ok()?;
            Some(u32::from_le_bytes(bytes))
        };
        let head = (|| {
            let side = |at| number(at).filter(|side| (1..=0xffff).contains(side));
            Some((side(0)? as usize, side(4)? as usize, number(8)?))
        })();
        let (width, height, format) =
            head.ok_or_else(|| unavailable("the phone gave no picture of its screen"))?;
        let (pixel, bytes) = match format {
            1 | 2 => (Pixel::Bytes(4), 4),
            3 => (Pixel::Bytes(3), 3),
            4 => (Pixel::Short, 2),
            _ => {
                return Err(ProviderError::unsupported(
                    "the phone writes its picture in a way that is not known",
                ));
            }
        };
        // What is before the rows depends on the phone's version, and they are at the end.
        let start = (width * height)
            .checked_mul(bytes)
            .and_then(|rows| data.len().checked_sub(rows))
            .filter(|start| [12, 16].contains(start))
            .ok_or_else(|| unavailable("the phone's picture was cut short"))?;
        Ok(Self {
            width,
            height,
            pixel,
            data,
            start,
        })
    }

    /// Writes a part of it into `dst` as red, green and blue.
    pub(crate) fn write(&self, part: Part, dst: &mut [u8]) {
        let bytes = match self.pixel {
            Pixel::Bytes(bytes) => bytes,
            Pixel::Short => 2,
        };
        for (y, to) in (part.top..part.top + part.height).zip(dst.chunks_exact_mut(part.width * 3))
        {
            let from = self.start + (y * self.width + part.left) * bytes;
            let row = &self.data[from..from + part.width * bytes];
            for (from, to) in row.chunks_exact(bytes).zip(to.as_chunks_mut::<3>().0) {
                match self.pixel {
                    Pixel::Bytes(_) => to.copy_from_slice(&from[..3]),
                    Pixel::Short => {
                        let all = u16::from_le_bytes([from[0], from[1]]);
                        let five = |bits: u16| ((bits << 3) | (bits >> 2)) as u8;
                        let green = (all >> 5) & 63;
                        to[0] = five(all >> 11);
                        to[1] = ((green << 2) | (green >> 4)) as u8;
                        to[2] = five(all & 31);
                    }
                }
            }
        }
    }
}

/// A part of the screen that is on it, and not empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Part {
    left: usize,
    top: usize,
    pub(crate) width: usize,
    pub(crate) height: usize,
}

impl Part {
    /// What of `region` is on a screen of `width` by `height`; all of the screen when absent.
    pub(crate) fn of(
        region: Option<RectModel>,
        width: usize,
        height: usize,
    ) -> Result<Self, ProviderError> {
        let Some(region) = region else {
            return Ok(Self {
                left: 0,
                top: 0,
                width,
                height,
            });
        };
        let clip = |start: u64, length: u64, room: usize| {
            let start = usize::try_from(start).unwrap_or(room).min(room);
            let length = usize::try_from(length).unwrap_or(room);
            (start, length.min(room - start))
        };
        let (left, width) = clip(region.x, region.width, width);
        let (top, height) = clip(region.y, region.height, height);
        if width == 0 || height == 0 {
            return Err(refuse("the region is not on the display"));
        }
        Ok(Self {
            left,
            top,
            width,
            height,
        })
    }

    pub(crate) fn header(self) -> FrameHeader {
        FrameHeader {
            width: self.width as u64,
            height: self.height as u64,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_size_is_the_one_the_phone_is_held_in() {
        let text = "WINDOW MANAGER DISPLAY CONTENTS (dumpsys window displays)\n  Display: mDisplayId=0\n    init=1080x2340 450dpi base=1080x2340 480dpi mMin=220 cur=2340x1080 app=2256x1080\n    cur=1x1";
        assert_eq!(
            size(text),
            Some(Size {
                width: 2340,
                height: 1080,
                scale: 3.0
            })
        );
        assert_eq!(size("  init=1x1 cur=0x5"), None);
        assert_eq!(size("Can't find service: window"), None);
    }

    #[test]
    fn a_display_made_for_a_video_is_not_the_screen() {
        let text = "  Display: mDisplayId=7 (organized)\n    init=300x480 320dpi cur=300x480 app=300x480\n  Display: mDisplayId=0 (organized)\n    init=1200x1920 320dpi cur=1920x1200 app=1920x1200";
        let size = size(text).unwrap();
        assert_eq!((size.width, size.height, size.scale), (1920, 1200, 2.0));
    }

    fn screen(format: u32, head: usize, rows: &[u8]) -> Vec<u8> {
        let mut data: Vec<u8> = [2, 2, format]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        data.resize(head, 0);
        data.extend(rows);
        data
    }

    #[test]
    fn a_part_of_a_picture_is_written_as_three_bytes_a_pixel() {
        let rows: Vec<u8> = (1..=16).collect();
        for head in [12, 16] {
            let picture = Picture::read(screen(1, head, &rows)).unwrap();
            let right = RectModel {
                x: 1,
                y: 0,
                width: 9,
                height: 9,
            };
            let part = Part::of(Some(right), picture.width, picture.height).unwrap();
            let mut out = [0; 6];
            picture.write(part, &mut out);
            assert_eq!(out, [5, 6, 7, 13, 14, 15]);
        }
        // Red, green, blue and white in sixteen bits.
        let short = [0xf800_u16, 0x07e0, 0x001f, 0xffff]
            .map(u16::to_le_bytes)
            .concat();
        let picture = Picture::read(screen(4, 12, &short)).unwrap();
        let mut out = [0; 12];
        picture.write(Part::of(None, 2, 2).unwrap(), &mut out);
        assert_eq!(out, [255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255]);
    }

    #[test]
    fn a_picture_cut_short_is_refused() {
        assert!(Picture::read(screen(1, 12, &[0; 15])).is_err());
        assert!(Picture::read(Vec::new()).is_err());
        assert!(Picture::read(screen(22, 16, &[0; 32])).is_err());
        let beyond = RectModel {
            x: 2,
            y: 0,
            width: 1,
            height: 1,
        };
        assert!(Part::of(Some(beyond), 2, 2).is_err());
    }
}
