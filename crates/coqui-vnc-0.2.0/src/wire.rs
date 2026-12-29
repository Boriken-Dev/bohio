//! Reading the wire without waiting for it.
//!
//! A reader works on the bytes that have arrived. Where they do not reach, it answers [`Stop::Short`]; the caller keeps
//! the bytes and repeats the same read once there are more.

use crate::Error;

/// Why a read did not finish.
#[derive(Debug)]
pub enum Stop {
    /// More bytes are needed: this many in all, counted from where the read began.
    Short(usize),
    /// The bytes are wrong, and more of them would not help.
    Failed(Error),
}

impl From<Error> for Stop {
    fn from(error: Error) -> Self {
        Self::Failed(error)
    }
}

/// Something bytes are taken from: the wire, or a compressed stream inside it.
pub(crate) trait Source {
    fn take(&mut self, count: usize) -> Result<&[u8], Stop>;

    fn byte(&mut self) -> Result<u8, Stop> {
        Ok(self.take(1)?[0])
    }
}

/// The bytes that have arrived, read from the front.
#[derive(Debug)]
pub struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    pub(crate) fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, at: 0 }
    }

    /// How many bytes were taken so far.
    pub(crate) fn taken(&self) -> usize {
        self.at
    }

    /// How many bytes have arrived and are not taken.
    pub(crate) fn rest(&self) -> usize {
        self.bytes.len() - self.at
    }

    /// The next `count` bytes.
    ///
    /// # Errors
    ///
    /// [`Stop::Short`] while they have not all arrived.
    pub fn bytes(&mut self, count: usize) -> Result<&'a [u8], Stop> {
        let end = self.at.saturating_add(count);
        let bytes = self.bytes.get(self.at..end).ok_or(Stop::Short(end))?;
        self.at = end;
        Ok(bytes)
    }

    /// The next `N` bytes, as an array.
    ///
    /// # Errors
    ///
    /// [`Stop::Short`] while they have not all arrived.
    pub fn array<const N: usize>(&mut self) -> Result<[u8; N], Stop> {
        let mut array = [0; N];
        array.copy_from_slice(self.bytes(N)?);
        Ok(array)
    }

    /// The next byte.
    ///
    /// # Errors
    ///
    /// [`Stop::Short`] while it has not arrived.
    pub fn u8(&mut self) -> Result<u8, Stop> {
        Ok(self.array::<1>()?[0])
    }

    /// The next big-endian `u16`.
    ///
    /// # Errors
    ///
    /// [`Stop::Short`] while it has not arrived.
    pub fn u16(&mut self) -> Result<u16, Stop> {
        self.array().map(u16::from_be_bytes)
    }

    /// The next big-endian `u32`.
    ///
    /// # Errors
    ///
    /// [`Stop::Short`] while it has not arrived.
    pub fn u32(&mut self) -> Result<u32, Stop> {
        self.array().map(u32::from_be_bytes)
    }

    /// The next big-endian `i32`.
    ///
    /// # Errors
    ///
    /// [`Stop::Short`] while it has not arrived.
    pub fn i32(&mut self) -> Result<i32, Stop> {
        self.array().map(i32::from_be_bytes)
    }
}

impl Source for Reader<'_> {
    fn take(&mut self, count: usize) -> Result<&[u8], Stop> {
        self.bytes(count)
    }
}
