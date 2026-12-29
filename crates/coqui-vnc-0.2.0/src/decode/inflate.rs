//! A compressed stream that goes on from one rectangle to the next.

use flate2::{Decompress, FlushDecompress, Status};

use crate::Error;
use crate::wire::{Source, Stop};

/// How much is inflated at a time.
const CHUNK: usize = 64 * 1024;
/// What a rectangle may inflate to beyond what it needs, before it is refused.
const SURPLUS: usize = 64 * 1024;

/// One zlib stream, kept for as long as the connection.
#[derive(Debug)]
pub(crate) struct Inflate {
    stream: Decompress,
    buffer: Vec<u8>,
}

impl Default for Inflate {
    fn default() -> Self {
        Self {
            stream: Decompress::new(true),
            buffer: Vec::new(),
        }
    }
}

impl Inflate {
    pub(crate) fn reset(&mut self) {
        self.stream.reset(true);
    }

    /// What `input` holds, as the next piece of the stream.
    pub(crate) fn open<'a>(&'a mut self, input: &'a [u8]) -> Inflated<'a> {
        Inflated {
            stream: &mut self.stream,
            buffer: &mut self.buffer,
            input,
            start: 0,
            end: 0,
        }
    }
}

/// The inflated bytes of one rectangle, taken from the front.
#[derive(Debug)]
pub(crate) struct Inflated<'a> {
    stream: &'a mut Decompress,
    buffer: &'a mut Vec<u8>,
    input: &'a [u8],
    /// The bytes of `buffer` that are inflated and not taken.
    start: usize,
    end: usize,
}

impl Inflated<'_> {
    /// Inflates into the free end of the buffer. Answers whether that led anywhere.
    fn advance(&mut self) -> Result<bool, Error> {
        let (read, written) = (self.stream.total_in(), self.stream.total_out());
        let free = &mut self.buffer[self.end..];
        let status = self
            .stream
            .decompress(self.input, free, FlushDecompress::None)
            .map_err(|_| Error::Malformed("compressed data"))?;
        let read = (self.stream.total_in() - read) as usize;
        let written = (self.stream.total_out() - written) as usize;
        self.input = &self.input[read..];
        self.end += written;
        if status == Status::StreamEnd {
            // Some servers end the stream with a rectangle; the next one then begins a new stream.
            self.stream.reset(true);
        }
        Ok(read + written > 0)
    }

    /// Takes in the rest of the input, which may be only the end of a compressed block. The next rectangle depends on it.
    pub(crate) fn finish(mut self) -> Result<(), Error> {
        let mut surplus = self.end - self.start;
        self.buffer.resize(self.buffer.len().max(CHUNK), 0);
        loop {
            self.end = 0;
            let went_on = self.advance()?;
            surplus += self.end;
            if surplus > SURPLUS {
                return Err(Error::Malformed("more compressed data than pixels"));
            }
            if !went_on {
                break;
            }
        }
        if self.input.is_empty() {
            Ok(())
        } else {
            Err(Error::Malformed("compressed data"))
        }
    }
}

impl Source for Inflated<'_> {
    fn take(&mut self, count: usize) -> Result<&[u8], Stop> {
        if self.end - self.start < count {
            self.buffer.copy_within(self.start..self.end, 0);
            self.end -= self.start;
            self.start = 0;
            let size = self.buffer.len().max(count).max(CHUNK);
            self.buffer.resize(size, 0);
            while self.end < count {
                if !self.advance()? {
                    return Err(Error::Malformed("compressed data ends early").into());
                }
            }
        }
        let bytes = &self.buffer[self.start..self.start + count];
        self.start += count;
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use flate2::{Compression, write::ZlibEncoder};

    use super::*;

    fn whole(data: &[u8]) -> Vec<u8> {
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(data).unwrap();
        encoder.finish().unwrap()
    }

    #[test]
    fn a_stream_goes_on_over_several_pieces() {
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        let mut inflate = Inflate::default();
        let mut sent = 0;
        for round in 0..5_u8 {
            let data = vec![round; 200_000];
            encoder.write_all(&data).unwrap();
            encoder.flush().unwrap();
            let piece = encoder.get_ref()[sent..].to_vec();
            sent = encoder.get_ref().len();
            let mut inflated = inflate.open(&piece);
            assert_eq!(inflated.byte().unwrap(), round);
            assert_eq!(inflated.take(199_999).unwrap(), &data[1..]);
            inflated.finish().unwrap();
        }
    }

    #[test]
    fn a_new_stream_may_follow_one_that_ended() {
        let mut inflate = Inflate::default();
        for data in [b"first".as_slice(), b"second"] {
            let piece = whole(data);
            let mut inflated = inflate.open(&piece);
            assert_eq!(inflated.take(data.len()).unwrap(), data);
            inflated.finish().unwrap();
        }
    }

    #[test]
    fn too_little_and_too_much_are_errors() {
        let mut inflate = Inflate::default();
        let piece = whole(b"four");
        assert!(matches!(
            inflate.open(&piece).take(5),
            Err(Stop::Failed(Error::Malformed(_)))
        ));

        let mut inflate = Inflate::default();
        let bomb = whole(&vec![0; 50_000_000]);
        let mut inflated = inflate.open(&bomb);
        inflated.take(4).unwrap();
        assert!(inflated.finish().is_err());

        assert!(Inflate::default().open(&[1, 2, 3, 4]).take(1).is_err());
    }
}
