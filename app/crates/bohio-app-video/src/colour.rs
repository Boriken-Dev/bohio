//! From the brightness and colour planes a decoder gives to the pixels a screen shows.

/// A picture with its colour at half its size, the two parts of it taking turns: NV12, or P010 with 16 bits a sample.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Planes<'a> {
    pub(crate) luma: &'a [u8],
    /// From one row of it to the next, in bytes.
    pub(crate) luma_stride: usize,
    pub(crate) chroma: &'a [u8],
    pub(crate) chroma_stride: usize,
    /// 16 bits a sample, the low byte first and what counts at the top. Only the high byte is used.
    pub(crate) deep: bool,
}

/// The part of a picture that is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Shown {
    pub(crate) left: usize,
    pub(crate) top: usize,
    pub(crate) width: usize,
    pub(crate) height: usize,
}

/// How far a picture is turned clockwise to be upright.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Turn {
    None,
    Quarter,
    Half,
    ThreeQuarters,
}

impl Turn {
    /// `None` for what is no quarter turn.
    pub(crate) fn of(degrees: u64) -> Option<Self> {
        match degrees {
            0 => Some(Self::None),
            90 => Some(Self::Quarter),
            180 => Some(Self::Half),
            270 => Some(Self::ThreeQuarters),
            _ => None,
        }
    }

    /// The size a picture has once it is turned.
    pub(crate) fn size(self, width: usize, height: usize) -> (usize, usize) {
        match self {
            Self::None | Self::Half => (width, height),
            Self::Quarter | Self::ThreeQuarters => (height, width),
        }
    }
}

/// The bits after the point in the factors.
const POINT: u32 = 16;
const HALF: i32 = 1 << (POINT - 1);

/// What each sample counts for in red, green and blue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Colours {
    black: i32,
    luma: i32,
    red: i32,
    green_u: i32,
    green_v: i32,
    blue: i32,
}

impl Colours {
    /// Those of a stream that says `matrix` and `range`, by the names of ITU-T H.273's common use. Where it does not say,
    /// a picture of 720 rows or more is taken for BT.709, a smaller one for BT.601, and either for limited range.
    ///
    /// # Errors
    ///
    /// The name nothing here knows.
    pub(crate) fn of(
        matrix: Option<&str>,
        range: Option<&str>,
        rows: usize,
    ) -> Result<Self, String> {
        let (red, blue) = match matrix {
            Some("bt709") => (0.2126, 0.0722),
            Some("bt601" | "bt601-625" | "bt601-525") => (0.299, 0.114),
            Some("bt2020-ncl") => (0.2627, 0.0593),
            None if rows >= 720 => (0.2126, 0.0722),
            None => (0.299, 0.114),
            Some(other) => {
                return Err(format!(
                    "its colours are {other:?}, which is not known here"
                ));
            }
        };
        let full = match range {
            Some("full") => true,
            Some("limited") | None => false,
            Some(other) => return Err(format!("its range is {other:?}, which is not known here")),
        };
        Ok(Self::weighed(red, blue, full))
    }

    /// From what red and blue count for in the brightness.
    fn weighed(red: f64, blue: f64, full: bool) -> Self {
        let green = 1.0 - red - blue;
        let (luma, chroma) = if full {
            (1.0, 1.0)
        } else {
            (255.0 / 219.0, 255.0 / 224.0)
        };
        let fixed = |factor: f64| (factor * f64::from(1 << POINT)).round() as i32;
        Self {
            black: if full { 0 } else { 16 },
            luma: fixed(luma),
            red: fixed(2.0 * (1.0 - red) * chroma),
            green_u: fixed(2.0 * (1.0 - blue) * blue / green * chroma),
            green_v: fixed(2.0 * (1.0 - red) * red / green * chroma),
            blue: fixed(2.0 * (1.0 - blue) * chroma),
        }
    }

    #[inline(always)]
    fn pixel(&self, luma: u8, u: i32, v: i32) -> [u8; 4] {
        let light = (i32::from(luma) - self.black) * self.luma + HALF;
        let part = |sum: i32| (sum >> POINT).clamp(0, 255) as u8;
        [
            part(light + self.blue * u),
            part(light - self.green_u * u - self.green_v * v),
            part(light + self.red * v),
            255,
        ]
    }

    /// One row of pixels, whose first is in column `left`.
    fn row<const SAMPLE: usize>(&self, luma: &[u8], chroma: &[u8], left: usize, out: &mut [u8]) {
        let high = SAMPLE - 1;
        let colour = |pair: &[u8]| {
            (
                i32::from(pair[high]) - 128,
                i32::from(pair[SAMPLE + high]) - 128,
            )
        };
        let mut chroma = chroma[left / 2 * 2 * SAMPLE..].chunks_exact(2 * SAMPLE);
        let mut luma = &luma[left * SAMPLE..];
        let mut out = out;
        // A picture that begins in the middle of a pair has its first pixel to itself.
        if left % 2 == 1
            && out.len() >= 4
            && let Some(pair) = chroma.next()
        {
            let (u, v) = colour(pair);
            out[..4].copy_from_slice(&self.pixel(luma[high], u, v));
            (luma, out) = (&luma[SAMPLE..], &mut out[4..]);
        }
        let pixels = out.chunks_mut(8);
        for ((out, luma), pair) in pixels.zip(luma.chunks(2 * SAMPLE)).zip(chroma) {
            let (u, v) = colour(pair);
            let pixels = out.as_chunks_mut::<4>().0.iter_mut();
            for (out, luma) in pixels.zip(luma.as_chunks::<SAMPLE>().0) {
                *out = self.pixel(luma[high], u, v);
            }
        }
    }
}

/// The part `shown` of `planes` as BGRA in rows with nothing between them, turned by `turn`; `None` when the planes do not
/// hold it.
pub(crate) fn to_bgra(
    planes: &Planes<'_>,
    shown: Shown,
    colours: &Colours,
    turn: Turn,
) -> Option<Vec<u8>> {
    let Shown {
        left,
        top,
        width,
        height,
    } = shown;
    let sample = if planes.deep { 2 } else { 1 };
    let (right, bottom) = (left.checked_add(width)?, top.checked_add(height)?);
    let holds = |plane: &[u8], stride: usize, row: usize, rows: usize| {
        let last = stride.checked_mul(rows.checked_sub(1)?)?;
        (row <= stride && last.checked_add(row)? <= plane.len()).then_some(())
    };
    holds(
        planes.luma,
        planes.luma_stride,
        right.checked_mul(sample)?,
        bottom,
    )?;
    holds(
        planes.chroma,
        planes.chroma_stride,
        right.div_ceil(2).checked_mul(2 * sample)?,
        bottom.div_ceil(2),
    )?;
    let line = width.checked_mul(4).filter(|&line| line > 0)?;
    let mut out = vec![0; line.checked_mul(height)?];
    let convert = |y: usize, out: &mut [u8]| {
        let luma = &planes.luma[(top + y) * planes.luma_stride..];
        let chroma = &planes.chroma[(top + y) / 2 * planes.chroma_stride..];
        if planes.deep {
            colours.row::<2>(luma, chroma, left, out);
        } else {
            colours.row::<1>(luma, chroma, left, out);
        }
    };
    if turn == Turn::None {
        for (y, out) in out.chunks_exact_mut(line).enumerate() {
            convert(y, out);
        }
        return Some(out);
    }
    let across = turn.size(width, height).0;
    let mut row = vec![0; line];
    for y in 0..height {
        convert(y, &mut row);
        for (x, pixel) in row.as_chunks::<4>().0.iter().enumerate() {
            let (to_x, to_y) = match turn {
                Turn::None => (x, y),
                Turn::Quarter => (height - 1 - y, x),
                Turn::Half => (width - 1 - x, height - 1 - y),
                Turn::ThreeQuarters => (y, width - 1 - x),
            };
            let at = (to_y * across + to_x) * 4;
            out[at..at + 4].copy_from_slice(pixel);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: [u8; 3] = [255, 0, 0];

    /// What an encoder makes of a colour, by the standards' own formula.
    fn coded([r, g, b]: [u8; 3], (red, blue): (f64, f64), full: bool) -> [u8; 3] {
        let [r, g, b] = [r, g, b].map(|part| f64::from(part) / 255.0);
        let light = red * r + (1.0 - red - blue) * g + blue * b;
        let u = (b - light) / (2.0 * (1.0 - blue));
        let v = (r - light) / (2.0 * (1.0 - red));
        if full {
            [light * 255.0, u * 255.0 + 128.0, v * 255.0 + 128.0]
        } else {
            [light * 219.0 + 16.0, u * 224.0 + 128.0, v * 224.0 + 128.0]
        }
        .map(|value| value.round().clamp(0.0, 255.0) as u8)
    }

    #[test]
    fn every_colour_comes_back_by_the_matrix_and_the_range_it_was_coded_with() {
        let known = [
            ("bt709", (0.2126, 0.0722)),
            ("bt601-625", (0.299, 0.114)),
            ("bt2020-ncl", (0.2627, 0.0593)),
        ];
        let steps = [0, 51, 102, 153, 204, 255];
        for (name, weights) in known {
            for (range, full) in [("full", true), ("limited", false)] {
                let colours = Colours::of(Some(name), Some(range), 0).unwrap();
                for (r, g, b) in steps
                    .iter()
                    .flat_map(|&r| steps.iter().map(move |&g| (r, g)))
                    .flat_map(|(r, g)| steps.iter().map(move |&b| (r, g, b)))
                {
                    let [y, u, v] = coded([r, g, b], weights, full);
                    let got = colours.pixel(y, i32::from(u) - 128, i32::from(v) - 128);
                    let off = |a: u8, b: u8| a.abs_diff(b);
                    let most = off(got[0], b).max(off(got[1], g)).max(off(got[2], r));
                    assert!(most <= 3, "{name} {range} {:?}: {got:?}", (r, g, b));
                    assert_eq!(got[3], 255);
                }
            }
        }
    }

    #[test]
    fn what_a_stream_does_not_say_goes_by_its_size() {
        let of = |matrix, rows| Colours::of(matrix, None, rows).unwrap();
        assert_eq!(of(None, 1080), of(Some("bt709"), 0));
        assert_eq!(of(None, 480), of(Some("bt601-525"), 0));
        assert!(Colours::of(Some("bt2020-cl"), None, 0).is_err());
        assert!(Colours::of(None, Some("odd"), 0).is_err());
    }

    /// A picture whose left half is red and whose right half is black but for a white first row, `wide` samples a row in
    /// memory.
    fn picture(width: usize, height: usize, wide: usize, deep: bool) -> (Vec<u8>, Vec<u8>) {
        let mut luma = Vec::new();
        let mut chroma = Vec::new();
        let [red, u, v] = coded(RED, (0.2126, 0.0722), true);
        let put = |plane: &mut Vec<u8>, value: u8| {
            if deep {
                plane.push(0);
            }
            plane.push(value);
        };
        for y in 0..height {
            for x in 0..wide {
                let value = match (x * 2 < width, y) {
                    (true, _) => red,
                    (false, 0) => 255,
                    (false, _) => 0,
                };
                put(&mut luma, if x < width { value } else { 77 });
            }
        }
        for _ in 0..height.div_ceil(2) {
            for x in 0..wide.div_ceil(2) {
                let [u, v] = if x * 4 < width { [u, v] } else { [128, 128] };
                put(&mut chroma, u);
                put(&mut chroma, v);
            }
        }
        (luma, chroma)
    }

    fn shown(planes: &Planes<'_>, part: Shown, turn: Turn) -> Vec<[u8; 3]> {
        let colours = Colours::of(Some("bt709"), Some("full"), 0).unwrap();
        let out = to_bgra(planes, part, &colours, turn).expect("it holds that");
        assert_eq!(out.len(), part.width * part.height * 4);
        let pixels = out.as_chunks::<4>().0.iter();
        // Rounding may leave a colour a step or two beside itself.
        let near = |part: u8| {
            if part < 3 {
                0
            } else if part > 252 {
                255
            } else {
                part
            }
        };
        pixels
            .map(|p| [near(p[2]), near(p[1]), near(p[0])])
            .collect()
    }

    #[test]
    fn a_part_is_cut_out_and_turned() {
        for (deep, wide) in [(false, 8), (false, 10), (true, 8), (true, 12)] {
            let (luma, chroma) = picture(8, 4, wide, deep);
            let stride = wide * if deep { 2 } else { 1 };
            let planes = Planes {
                luma: &luma,
                luma_stride: stride,
                chroma: &chroma,
                chroma_stride: stride,
                deep,
            };
            // Three red columns, then one that is black under a white pixel.
            let part = Shown {
                left: 1,
                top: 0,
                width: 4,
                height: 3,
            };
            let (r, w, k) = (RED, [255; 3], [0; 3]);
            let upright = shown(&planes, part, Turn::None);
            assert_eq!(upright, [r, r, r, w, r, r, r, k, r, r, r, k]);
            let quarter = shown(&planes, part, Turn::Quarter);
            assert_eq!(quarter, [r, r, r, r, r, r, r, r, r, k, k, w]);
            let half = shown(&planes, part, Turn::Half);
            assert_eq!(half, [k, r, r, r, k, r, r, r, w, r, r, r]);
            let last = shown(&planes, part, Turn::ThreeQuarters);
            assert_eq!(last, [w, k, k, r, r, r, r, r, r, r, r, r]);
        }
    }

    #[test]
    fn planes_that_do_not_hold_the_part_are_refused() {
        let (luma, chroma) = picture(8, 4, 8, false);
        let planes = Planes {
            luma: &luma,
            luma_stride: 8,
            chroma: &chroma,
            chroma_stride: 8,
            deep: false,
        };
        let colours = Colours::of(None, None, 0).unwrap();
        let holds = |planes: &Planes<'_>, left, top, width, height| {
            let part = Shown {
                left,
                top,
                width,
                height,
            };
            to_bgra(planes, part, &colours, Turn::None).is_some()
        };
        assert!(holds(&planes, 0, 0, 8, 4));
        for (left, top, width, height) in [
            (1, 0, 8, 4),
            (0, 1, 8, 4),
            (0, 0, 0, 4),
            (0, 0, 8, 0),
            (usize::MAX, 0, 2, 1),
            (0, usize::MAX, 1, 2),
        ] {
            assert!(!holds(&planes, left, top, width, height));
        }
        let short = Planes {
            chroma: &chroma[..chroma.len() - 1],
            ..planes
        };
        assert!(!holds(&short, 0, 0, 8, 4));
        let deep = Planes {
            deep: true,
            ..planes
        };
        assert!(!holds(&deep, 0, 0, 8, 4));
    }

    /// `cargo test --release -p bohio-app-video -- --ignored --nocapture` says how long a picture takes.
    #[test]
    #[ignore = "it measures"]
    fn how_long_a_picture_takes() {
        let (width, height) = (1920, 1080);
        let (luma, chroma) = picture(width, height, width, false);
        let planes = Planes {
            luma: &luma,
            luma_stride: width,
            chroma: &chroma,
            chroma_stride: width,
            deep: false,
        };
        let part = Shown {
            left: 0,
            top: 0,
            width,
            height,
        };
        let colours = Colours::of(None, None, height).unwrap();
        for turn in [Turn::None, Turn::Quarter] {
            let since = std::time::Instant::now();
            for _ in 0..50 {
                std::hint::black_box(to_bgra(&planes, part, &colours, turn));
            }
            println!("{turn:?}: {:?}", since.elapsed() / 50);
        }
    }
}
