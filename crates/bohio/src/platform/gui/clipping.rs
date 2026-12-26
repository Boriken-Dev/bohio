//! How the Windows clipboard holds HTML and pictures, and what they are elsewhere: pure, so every rule is tested on every
//! platform.

#![forbid(unsafe_code)]

use std::io::Cursor;

use bohio_x11::GuiError;
use image::{ImageFormat, ImageReader, Limits, RgbaImage};

const BEGIN: &str = "<!--StartFragment-->";
const END: &str = "<!--EndFragment-->";

/// The page inside a `HTML Format` block: its whole context, or the fragment when the block names no context.
pub(crate) fn html_of_clipboard(block: &[u8]) -> Option<String> {
    let head = &block[..block.len().min(1024)];
    let number = |name: &[u8]| {
        let at = head.windows(name.len()).position(|part| part == name)? + name.len();
        let digits = head[at..].iter().take_while(|byte| byte.is_ascii_digit());
        std::str::from_utf8(&head[at..at + digits.count()])
            .ok()?
            .parse::<usize>()
            .ok()
    };
    let between = |start, end| block.get(number(start)?..number(end)?);
    let page = between(b"StartHTML:", b"EndHTML:")
        .or_else(|| between(b"StartFragment:", b"EndFragment:"))?;
    let page = page.split(|byte| *byte == 0).next().unwrap_or_default();
    Some(String::from_utf8_lossy(page).into_owned())
}

/// `html` as a `HTML Format` block.
pub(crate) fn clipboard_of_html(html: &str) -> Vec<u8> {
    let marked = html
        .find(BEGIN)
        .zip(html.rfind(END))
        .filter(|(begin, end)| begin + BEGIN.len() <= *end);
    let (page, begin, end) = match marked {
        Some((begin, end)) => (html.to_owned(), begin + BEGIN.len(), end),
        None => {
            let begin = "<html><body>".len() + BEGIN.len();
            let page = format!("<html><body>{BEGIN}{html}{END}</body></html>");
            (page, begin, begin + html.len())
        }
    };
    let head = |start: usize, end_all: usize, from: usize, to: usize| {
        format!(
            "Version:0.9\r\nStartHTML:{start:010}\r\nEndHTML:{end_all:010}\r\nStartFragment:{from:010}\r\nEndFragment:{to:010}\r\n"
        )
    };
    let length = head(0, 0, 0, 0).len();
    let mut block = head(length, length + page.len(), length + begin, length + end).into_bytes();
    block.extend(page.as_bytes());
    block.push(0);
    block
}

/// The most memory a picture may take while it is decoded.
const PICTURE: u64 = 512 * 1024 * 1024;

/// The size of the header a bitmap file has before its `BITMAPINFOHEADER`.
const FILE_HEADER: usize = 14;

/// The picture of a `CF_DIB` or `CF_DIBV5` block as PNG.
pub(crate) fn png_of_bitmap(block: &[u8]) -> Result<Vec<u8>, GuiError> {
    let mut file = Vec::with_capacity(FILE_HEADER + block.len());
    let pixels = pixels_at(block).ok_or_else(|| unreadable("its header is too short"))?;
    file.extend(b"BM");
    file.extend(size_of_file(block.len()).to_le_bytes());
    file.extend([0; 4]);
    file.extend(size_of_file(pixels).to_le_bytes());
    file.extend(block);
    let mut picture = decoded(&file, ImageFormat::Bmp)?;
    // Many programs leave the fourth byte of a 32-bit pixel at 0 and mean a picture that covers everything.
    if picture.pixels().all(|pixel| pixel.0[3] == 0) {
        for pixel in picture.pixels_mut() {
            pixel.0[3] = 255;
        }
    }
    let mut png = Vec::new();
    picture
        .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
        .map_err(|error| GuiError::io(format!("writing the clipboard's picture: {error}")))?;
    Ok(png)
}

fn size_of_file(after_header: usize) -> u32 {
    u32::try_from(FILE_HEADER + after_header).unwrap_or(u32::MAX)
}

fn unreadable(why: &str) -> GuiError {
    GuiError::unavailable(format!("the clipboard's picture cannot be read: {why}"))
}

/// Where the pixels of a bitmap block begin: after its header, its masks and its colours.
fn pixels_at(block: &[u8]) -> Option<usize> {
    let word = |at: usize| {
        let bytes = block.get(at..at + 4)?.try_into().ok()?;
        usize::try_from(u32::from_le_bytes(bytes)).ok()
    };
    let (header, compression, colours) = (word(0)?, word(16)?, word(32)?);
    let depth = u16::from_le_bytes(block.get(14..16)?.try_into().ok()?);
    // `BI_BITFIELDS` and `BI_ALPHABITFIELDS` have their masks after a header of 40 bytes, and inside a larger one.
    let masks = match (header, compression) {
        (40, 3) => 12,
        (40, 6) => 16,
        _ => 0,
    };
    let colours = match (colours, depth) {
        (0, 1..=8) => 1 << depth,
        (colours, _) => colours,
    };
    let at = header
        .checked_add(masks)?
        .checked_add(colours.checked_mul(4)?)?;
    (at <= block.len()).then_some(at)
}

/// `png` as a `CF_DIB` block: 32 bits a pixel, rows from the bottom.
pub(crate) fn bitmap_of_png(png: &[u8]) -> Result<Vec<u8>, GuiError> {
    let picture = decoded(png, ImageFormat::Png).map_err(|error| {
        GuiError::bad_request(format!("the picture is no PNG: {}", error.message))
    })?;
    let (width, height) = picture.dimensions();
    let pixels = picture.as_raw().len();
    let mut block = Vec::with_capacity(40 + pixels);
    block.extend(40_u32.to_le_bytes());
    block.extend(width.to_le_bytes());
    block.extend(height.to_le_bytes());
    block.extend(1_u16.to_le_bytes());
    block.extend(32_u16.to_le_bytes());
    block.extend(0_u32.to_le_bytes());
    block.extend(u32::try_from(pixels).unwrap_or(0).to_le_bytes());
    block.extend([0; 16]);
    for row in picture.rows().rev() {
        for pixel in row {
            let [red, green, blue, alpha] = pixel.0;
            block.extend([blue, green, red, alpha]);
        }
    }
    Ok(block)
}

fn decoded(file: &[u8], format: ImageFormat) -> Result<RgbaImage, GuiError> {
    let mut limits = Limits::default();
    limits.max_alloc = Some(PICTURE);
    let mut reader = ImageReader::with_format(Cursor::new(file), format);
    reader.limits(limits);
    reader
        .decode()
        .map(|picture| picture.into_rgba8())
        .map_err(|error| unreadable(&error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_keeps_its_words_and_its_offsets_are_right() {
        let block = clipboard_of_html("<b>señal</b>");
        let text = String::from_utf8(block.clone()).unwrap();
        let of = |name: &str| {
            let at = text.find(name).unwrap() + name.len();
            text[at..at + 10].parse::<usize>().unwrap()
        };
        assert_eq!(
            &block[of("StartFragment:")..of("EndFragment:")],
            "<b>señal</b>".as_bytes()
        );
        assert_eq!(of("EndHTML:"), block.len() - 1);
        let page = html_of_clipboard(&block).unwrap();
        assert_eq!(
            page,
            format!("<html><body>{BEGIN}<b>señal</b>{END}</body></html>")
        );
        // What came from a clipboard goes back as it was.
        assert_eq!(clipboard_of_html(&page), block);
    }

    #[test]
    fn html_without_a_context_is_its_fragment_and_a_broken_block_is_none() {
        let block =
            b"Version:1.0\r\nStartHTML:-1\r\nEndHTML:-1\r\nStartFragment:76\r\nEndFragment:84\r\n<i>";
        let block = [&block[..], b"it</i>--"].concat();
        let at = block.windows(3).position(|part| part == b"<i>").unwrap();
        assert_eq!(at, 73);
        let fragment = html_of_clipboard(&block).unwrap();
        assert_eq!(fragment, "it</i>--");
        assert_eq!(html_of_clipboard(b""), None);
        assert_eq!(
            html_of_clipboard(b"StartHTML:5\r\nEndHTML:99999999999999999999"),
            None
        );
        assert_eq!(html_of_clipboard(b"StartHTML:9\r\nEndHTML:4"), None);
    }

    #[test]
    fn a_picture_goes_there_and_back() {
        let mut picture = RgbaImage::new(3, 2);
        for (at, pixel) in picture.pixels_mut().enumerate() {
            pixel.0 = [at as u8, 100 + at as u8, 200, 255];
        }
        let mut png = Vec::new();
        picture
            .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
            .unwrap();
        let block = bitmap_of_png(&png).unwrap();
        assert_eq!(block.len(), 40 + 3 * 2 * 4);
        // The last row is first.
        assert_eq!(block[40..44], [200, 103, 3, 255]);
        let back = png_of_bitmap(&block).unwrap();
        assert_eq!(decoded(&back, ImageFormat::Png).unwrap(), picture);
        assert!(bitmap_of_png(b"no picture").is_err());
    }

    #[test]
    fn a_bitmap_of_24_bits_and_one_without_alpha_cover_everything() {
        let head = |depth: u16| {
            let mut block = Vec::new();
            for word in [40_u32, 1, 1] {
                block.extend(word.to_le_bytes());
            }
            block.extend(1_u16.to_le_bytes());
            block.extend(depth.to_le_bytes());
            block.extend([0; 24]);
            block
        };
        for depth in [24, 32] {
            let block = [head(depth), vec![1, 2, 3, 0]].concat();
            let png = png_of_bitmap(&block).unwrap();
            let picture = decoded(&png, ImageFormat::Png).unwrap();
            assert_eq!(picture.get_pixel(0, 0).0, [3, 2, 1, 255], "{depth}");
        }
        for length in [0, 3, 39, 40] {
            assert!(png_of_bitmap(&head(32)[..length]).is_err(), "{length}");
        }
        let mut huge = [head(32), vec![0; 4]].concat();
        huge[4..8].copy_from_slice(&60_000_u32.to_le_bytes());
        huge[8..12].copy_from_slice(&60_000_u32.to_le_bytes());
        assert!(png_of_bitmap(&huge).is_err());
    }
}
