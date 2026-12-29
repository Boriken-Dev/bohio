//! The picture a session draws into.

/// A rectangle of the picture, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Rect {
    /// The left edge.
    pub x: u16,
    /// The top edge.
    pub y: u16,
    /// The width.
    pub width: u16,
    /// The height.
    pub height: u16,
}

impl Rect {
    /// A rectangle from its corner and size.
    #[must_use]
    pub const fn new(x: u16, y: u16, width: u16, height: u16) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub(crate) fn area(self) -> usize {
        usize::from(self.width) * usize::from(self.height)
    }

    /// The squares of `side` pixels it is cut into, row by row; the last of a row or column may be smaller.
    pub(crate) fn tile(self, side: u16, index: usize) -> Option<Self> {
        let columns = usize::from(self.width.div_ceil(side));
        if columns == 0 {
            return None;
        }
        let x = u16::try_from(index % columns * usize::from(side)).ok()?;
        let y = u16::try_from(index / columns * usize::from(side)).ok()?;
        if y >= self.height {
            return None;
        }
        Some(Self {
            x: self.x.saturating_add(x),
            y: self.y.saturating_add(y),
            width: side.min(self.width - x),
            height: side.min(self.height - y),
        })
    }
}

/// Pixels in rows from the top, each pixel as the four bytes blue, green, red and alpha.
///
/// What is drawn outside it is dropped: a server may still send for the old size just after the size has changed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Picture {
    width: u16,
    height: u16,
    pixels: Vec<u8>,
}

impl Picture {
    /// An opaque black picture.
    #[must_use]
    pub fn new(width: u16, height: u16) -> Self {
        let area = usize::from(width) * usize::from(height);
        Self {
            width,
            height,
            pixels: [0, 0, 0, 255].repeat(area),
        }
    }

    /// The width in pixels.
    #[must_use]
    pub fn width(&self) -> u16 {
        self.width
    }

    /// The height in pixels.
    #[must_use]
    pub fn height(&self) -> u16 {
        self.height
    }

    /// All pixels, `width * 4` bytes to a row.
    #[must_use]
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    pub(crate) fn pixels_mut(&mut self) -> &mut [u8] {
        &mut self.pixels
    }

    /// The part of row `y` that starts at `x` and is at most `width` wide. Empty outside the picture.
    #[must_use]
    pub fn row(&self, x: u16, y: u16, width: u16) -> &[u8] {
        &self.pixels[self.span(x, y, width)]
    }

    /// As [`Picture::row`], to draw into.
    pub fn row_mut(&mut self, x: u16, y: u16, width: u16) -> &mut [u8] {
        let span = self.span(x, y, width);
        &mut self.pixels[span]
    }

    fn span(&self, x: u16, y: u16, width: u16) -> core::ops::Range<usize> {
        if x >= self.width || y >= self.height {
            return 0..0;
        }
        let start = (usize::from(y) * usize::from(self.width) + usize::from(x)) * 4;
        start..start + usize::from(width.min(self.width - x)) * 4
    }

    pub(crate) fn fill(&mut self, rect: Rect, colour: [u8; 4]) {
        for y in rect.y..rect.y.saturating_add(rect.height).min(self.height) {
            for pixel in self.row_mut(rect.x, y, rect.width).as_chunks_mut::<4>().0 {
                pixel.copy_from_slice(&colour);
            }
        }
    }

    /// Copies what is at (`x`, `y`) into `to`. The two may overlap.
    pub(crate) fn copy(&mut self, x: u16, y: u16, to: Rect) {
        let left = |at: u16, size: u16| size.saturating_sub(at);
        let width = to
            .width
            .min(left(x, self.width))
            .min(left(to.x, self.width));
        let height = to
            .height
            .min(left(y, self.height))
            .min(left(to.y, self.height));
        for step in 0..height {
            // Rows are taken in the order that never reads one already written.
            let row = if to.y > y { height - 1 - step } else { step };
            let from = self.span(x, y + row, width);
            let into = self.span(to.x, to.y + row, width).start;
            self.pixels.copy_within(from, into);
        }
    }

    /// Changes the size, keeping what both sizes have.
    pub(crate) fn resize(&mut self, width: u16, height: u16) {
        if (width, height) == (self.width, self.height) {
            return;
        }
        let mut new = Self::new(width, height);
        for y in 0..height.min(self.height) {
            let old = self.row(0, y, width);
            new.row_mut(0, y, self.width).copy_from_slice(old);
        }
        *self = new;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn numbered(width: u16, height: u16) -> Picture {
        let mut picture = Picture::new(width, height);
        for (index, pixel) in picture.pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            pixel[0] = u8::try_from(index).unwrap();
        }
        picture
    }

    fn blues(picture: &Picture) -> Vec<u8> {
        picture
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| p[0])
            .collect()
    }

    #[test]
    fn a_copy_may_overlap_in_every_direction() {
        for (x, y, to_x, to_y) in [(0, 0, 1, 1), (1, 1, 0, 0), (0, 0, 1, 0), (1, 0, 0, 0)] {
            let before = numbered(4, 4);
            let mut after = before.clone();
            after.copy(x, y, Rect::new(to_x, to_y, 3, 3));
            for row in 0..3 {
                assert_eq!(after.row(to_x, to_y + row, 3), before.row(x, y + row, 3));
            }
        }
    }

    #[test]
    fn drawing_outside_is_dropped() {
        let mut picture = Picture::new(4, 4);
        let before = picture.clone();
        picture.fill(Rect::new(4, 0, 9, 9), [9; 4]);
        picture.fill(Rect::new(0, 4, 9, 9), [9; 4]);
        picture.fill(Rect::new(65_535, 65_535, 65_535, 65_535), [9; 4]);
        picture.copy(9, 9, Rect::new(0, 0, 4, 4));
        picture.copy(0, 0, Rect::new(9, 9, 4, 4));
        assert_eq!(picture, before);
        picture.fill(Rect::new(3, 3, 9, 9), [9; 4]);
        assert_eq!(picture.row(3, 3, 9), [9; 4]);
    }

    #[test]
    fn a_new_size_keeps_what_both_have() {
        let mut picture = numbered(3, 2);
        picture.resize(2, 3);
        assert_eq!(blues(&picture), [0, 1, 3, 4, 0, 0]);
        picture.resize(4, 1);
        assert_eq!(blues(&picture), [0, 1, 0, 0]);
    }

    #[test]
    fn tiles_cover_the_rectangle_once() {
        let rect = Rect::new(5, 7, 33, 17);
        let tiles: Vec<Rect> = (0..).map_while(|index| rect.tile(16, index)).collect();
        assert_eq!(tiles.len(), 6);
        assert_eq!(tiles[2], Rect::new(37, 7, 1, 16));
        assert_eq!(tiles[5], Rect::new(37, 23, 1, 1));
        let covered: usize = tiles.iter().map(|tile| tile.area()).sum();
        assert_eq!(covered, rect.area());
        assert_eq!(Rect::new(0, 0, 0, 5).tile(16, 0), None);
        assert_eq!(Rect::new(0, 0, 5, 0).tile(16, 0), None);
    }
}
