//! The file's bytes: the header with its slots, and the payload. Little-endian throughout; the layout is written
//! out field by field in the crate's `AGENTS.md`.

use crate::error::Error;

/// What every sealed file begins with.
pub const MAGIC: [u8; 8] = *b"SEALFILE";
/// The one format version this build writes and reads.
pub const VERSION: u16 = 1;
/// The cipher id of XChaCha20-Poly1305, the one cipher this build writes and reads.
pub const CIPHER: u16 = 1;

/// Magic, version, cipher and file id: the part that never changes, and the payload's associated data.
pub const FIXED_LEN: usize = 8 + 2 + 2 + 16;
/// The fixed part, the header's length, the write counter and the slot count.
const PREFIX_LEN: usize = FIXED_LEN + 4 + 8 + 2;
/// The header's code, HMAC-SHA256.
pub const MAC_LEN: usize = 32;
/// The payload's salt, nonce and length, before its cipher text.
pub const PREAMBLE_LEN: usize = 32 + 24 + 4;
/// The Poly1305 tag that ends every cipher text.
pub const TAG_LEN: usize = 16;
/// A wrapped master key: the key and its tag.
pub const WRAPPED_LEN: usize = 32 + TAG_LEN;

/// The most slots a file holds.
pub const MAX_SLOTS: usize = 32;
/// The longest label, in bytes of UTF-8.
pub const MAX_LABEL: usize = 64;
/// The largest header, slots and code included.
pub const MAX_HEADER: usize = 8192;
/// The largest payload, in bytes of plain text.
pub const MAX_PAYLOAD: usize = 64 * 1024 * 1024;
/// The largest file.
pub const MAX_FILE: usize = MAX_HEADER + PREAMBLE_LEN + MAX_PAYLOAD + TAG_LEN;
/// The most Argon2id work one unlock attempt may ask for across a file's password slots, in KiB of memory times
/// passes summed over the slots: one slot at the ceiling, or 32 slots at the default cost. A file over it is
/// refused as malformed before anything is derived.
pub const MAX_UNLOCK_WORK: u64 = 1024 * 1024 * 32;

const KIND_PASSWORD: u8 = 1;
const KIND_KEY: u8 = 2;

/// Argon2id's cost: memory in KiB, passes over it, and lanes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Cost {
    /// Memory, in KiB.
    pub memory_kib: u32,
    /// Passes over the memory.
    pub iterations: u32,
    /// Lanes, the parallelism.
    pub lanes: u32,
}

impl Cost {
    /// Memory in KiB times passes: what the derivation costs, apart from the lanes that share it.
    pub(crate) fn work(self) -> u64 {
        u64::from(self.memory_kib) * u64::from(self.iterations)
    }

    /// Whether every part is at least `floor`'s and at most `ceiling`'s.
    pub(crate) fn within(self, floor: Self, ceiling: Self) -> bool {
        (floor.memory_kib..=ceiling.memory_kib).contains(&self.memory_kib)
            && (floor.iterations..=ceiling.iterations).contains(&self.iterations)
            && (floor.lanes..=ceiling.lanes).contains(&self.lanes)
            && self.memory_kib >= 8 * self.lanes
    }
}

/// What a slot is opened with, and what it needs to derive its key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Body {
    /// A password through Argon2id.
    Password {
        /// The derivation's cost.
        cost: Cost,
        /// Argon2id's salt.
        salt: [u8; 16],
        /// The wrapping's nonce.
        nonce: [u8; 24],
        /// The master key, wrapped.
        wrapped: [u8; WRAPPED_LEN],
    },
    /// A 32-byte key through HKDF-SHA256.
    Key {
        /// HKDF's salt.
        salt: [u8; 16],
        /// The wrapping's nonce.
        nonce: [u8; 24],
        /// The master key, wrapped.
        wrapped: [u8; WRAPPED_LEN],
    },
    /// A kind this build does not know: kept as it was, so a rewrite does not drop it.
    Other {
        /// The kind's byte.
        kind: u8,
        /// Everything after the label.
        rest: Vec<u8>,
    },
}

/// One key slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slot {
    /// Its id, unique in the file.
    pub id: u16,
    /// Its label, not secret.
    pub label: String,
    /// Its kind and parameters.
    pub body: Body,
}

impl Slot {
    /// The bytes after the slot's length: id, kind, label, then the kind's own.
    fn encode_into(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.descriptor());
        match &self.body {
            Body::Password { nonce, wrapped, .. } | Body::Key { nonce, wrapped, .. } => {
                out.extend_from_slice(nonce);
                out.extend_from_slice(wrapped);
            }
            Body::Other { .. } => {}
        }
    }

    /// Id, kind, label, salt and cost: the slot's part of its wrapping's associated data.
    pub fn descriptor(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(4 + self.label.len() + 28);
        out.extend_from_slice(&self.id.to_le_bytes());
        out.push(match &self.body {
            Body::Password { .. } => KIND_PASSWORD,
            Body::Key { .. } => KIND_KEY,
            Body::Other { kind, .. } => *kind,
        });
        // A label is at most MAX_LABEL bytes, checked where one is made or parsed.
        out.push(u8::try_from(self.label.len()).unwrap_or(u8::MAX));
        out.extend_from_slice(self.label.as_bytes());
        match &self.body {
            Body::Password { cost, salt, .. } => {
                out.extend_from_slice(salt);
                out.extend_from_slice(&cost.memory_kib.to_le_bytes());
                out.extend_from_slice(&cost.iterations.to_le_bytes());
                out.extend_from_slice(&cost.lanes.to_le_bytes());
            }
            Body::Key { salt, .. } => out.extend_from_slice(salt),
            Body::Other { rest, .. } => out.extend_from_slice(rest),
        }
        out
    }
}

/// The header: the file's id, its write counter, its slots and its code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    /// Random, chosen when the file is made or re-keyed.
    pub file_id: [u8; 16],
    /// One more on every write of the file.
    pub counter: u64,
    /// The key slots, in the order they are tried.
    pub slots: Vec<Slot>,
    /// HMAC-SHA256 over the header's other bytes and the payload's preamble.
    pub mac: [u8; MAC_LEN],
}

/// The payload as it is on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Payload {
    /// HKDF's salt for this write's payload key.
    pub salt: [u8; 32],
    /// The nonce of this write.
    pub nonce: [u8; 24],
    /// The cipher text and its tag.
    pub sealed: Vec<u8>,
}

impl Payload {
    /// Salt, nonce and the cipher text's length.
    pub fn preamble(&self) -> [u8; PREAMBLE_LEN] {
        let mut out = [0u8; PREAMBLE_LEN];
        out[..32].copy_from_slice(&self.salt);
        out[32..56].copy_from_slice(&self.nonce);
        // The cipher text is at most MAX_PAYLOAD + TAG_LEN bytes, checked before it is made or parsed.
        let len = u32::try_from(self.sealed.len()).unwrap_or(u32::MAX);
        out[56..].copy_from_slice(&len.to_le_bytes());
        out
    }
}

/// Magic, version, cipher and file id.
pub fn fixed(file_id: &[u8; 16]) -> [u8; FIXED_LEN] {
    let mut out = [0u8; FIXED_LEN];
    out[..8].copy_from_slice(&MAGIC);
    out[8..10].copy_from_slice(&VERSION.to_le_bytes());
    out[10..12].copy_from_slice(&CIPHER.to_le_bytes());
    out[12..].copy_from_slice(file_id);
    out
}

impl Header {
    /// Every byte of the header before its code.
    ///
    /// # Errors
    ///
    /// [`Error::Malformed`] when the slots do not fit in [`MAX_HEADER`].
    pub fn body(&self) -> Result<Vec<u8>, Error> {
        let mut slots = Vec::new();
        for slot in &self.slots {
            let mut one = Vec::new();
            slot.encode_into(&mut one);
            let len = u16::try_from(one.len()).map_err(|_| malformed("slot length"))?;
            slots.extend_from_slice(&len.to_le_bytes());
            slots.extend_from_slice(&one);
        }
        let total = PREFIX_LEN + slots.len() + MAC_LEN;
        if total > MAX_HEADER {
            return Err(malformed("header length"));
        }
        let mut out = Vec::with_capacity(total);
        out.extend_from_slice(&fixed(&self.file_id));
        out.extend_from_slice(
            &u32::try_from(total)
                .map_err(|_| malformed("header length"))?
                .to_le_bytes(),
        );
        out.extend_from_slice(&self.counter.to_le_bytes());
        let count = u16::try_from(self.slots.len()).map_err(|_| malformed("slot count"))?;
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&slots);
        Ok(out)
    }
}

/// The whole file: header, code, payload.
///
/// # Errors
///
/// [`Error::Malformed`] when the header does not fit.
pub fn encode(header: &Header, payload: &Payload) -> Result<Vec<u8>, Error> {
    let body = header.body()?;
    let mut out = Vec::with_capacity(body.len() + MAC_LEN + PREAMBLE_LEN + payload.sealed.len());
    out.extend_from_slice(&body);
    out.extend_from_slice(&header.mac);
    out.extend_from_slice(&payload.preamble());
    out.extend_from_slice(&payload.sealed);
    Ok(out)
}

/// The header and payload of `bytes`, with every length and count checked before it is used. Nothing is verified:
/// that needs the master key.
///
/// # Errors
///
/// [`Error::NotSealed`] without the magic, [`Error::Unsupported`] for another version or cipher,
/// [`Error::Malformed`] for a shape that is wrong, and [`Error::Cost`] for a password slot whose cost is outside
/// `floor` and `ceiling`.
pub fn parse(bytes: &[u8], floor: Cost, ceiling: Cost) -> Result<(Header, Payload), Error> {
    if bytes.len() > MAX_FILE {
        return Err(malformed("file length"));
    }
    let mut at = Reader { bytes, at: 0 };
    if at.take(8).map_err(|_| Error::NotSealed)? != MAGIC {
        return Err(Error::NotSealed);
    }
    if at.u16()? != VERSION || at.u16()? != CIPHER {
        return Err(Error::Unsupported);
    }
    let file_id = at.array::<16>()?;
    let header_len = usize::try_from(at.u32()?).map_err(|_| malformed("header length"))?;
    if !(PREFIX_LEN + MAC_LEN..=MAX_HEADER).contains(&header_len) || header_len > bytes.len() {
        return Err(malformed("header length"));
    }
    let counter = at.u64()?;
    let count = usize::from(at.u16()?);
    if !(1..=MAX_SLOTS).contains(&count) {
        return Err(malformed("slot count"));
    }
    let slots_end = header_len - MAC_LEN;
    let mut slots: Vec<Slot> = Vec::with_capacity(count);
    for _ in 0..count {
        let len = usize::from(at.u16()?);
        if at.at + len > slots_end {
            return Err(malformed("slot length"));
        }
        let slot = parse_slot(at.take(len)?, floor, ceiling)?;
        if slots.iter().any(|other| other.id == slot.id) {
            return Err(malformed("slot id"));
        }
        slots.push(slot);
    }
    if at.at != slots_end {
        return Err(malformed("header length"));
    }
    let work: u64 = slots
        .iter()
        .filter_map(|slot| match &slot.body {
            Body::Password { cost, .. } => Some(cost.work()),
            _ => None,
        })
        .sum();
    if work > MAX_UNLOCK_WORK {
        return Err(malformed("password slots' total cost"));
    }
    let mac = at.array::<MAC_LEN>()?;
    let salt = at.array::<32>()?;
    let nonce = at.array::<24>()?;
    let len = usize::try_from(at.u32()?).map_err(|_| malformed("payload length"))?;
    if !(TAG_LEN..=MAX_PAYLOAD + TAG_LEN).contains(&len) || at.at + len != bytes.len() {
        return Err(malformed("payload length"));
    }
    let sealed = at.take(len)?.to_vec();
    Ok((
        Header {
            file_id,
            counter,
            slots,
            mac,
        },
        Payload {
            salt,
            nonce,
            sealed,
        },
    ))
}

fn parse_slot(bytes: &[u8], floor: Cost, ceiling: Cost) -> Result<Slot, Error> {
    let mut at = Reader { bytes, at: 0 };
    let id = at.u16()?;
    let kind = at.take(1)?[0];
    let label_len = usize::from(at.take(1)?[0]);
    if label_len > MAX_LABEL {
        return Err(malformed("slot label"));
    }
    let label = core::str::from_utf8(at.take(label_len)?)
        .map_err(|_| malformed("slot label"))?
        .to_owned();
    let body = match kind {
        KIND_PASSWORD => {
            let salt = at.array::<16>()?;
            let cost = Cost {
                memory_kib: at.u32()?,
                iterations: at.u32()?,
                lanes: at.u32()?,
            };
            if !cost.within(floor, ceiling) {
                return Err(Error::Cost);
            }
            Body::Password {
                cost,
                salt,
                nonce: at.array::<24>()?,
                wrapped: at.array::<WRAPPED_LEN>()?,
            }
        }
        KIND_KEY => Body::Key {
            salt: at.array::<16>()?,
            nonce: at.array::<24>()?,
            wrapped: at.array::<WRAPPED_LEN>()?,
        },
        kind => Body::Other {
            kind,
            rest: at.take(bytes.len() - at.at)?.to_vec(),
        },
    };
    if at.at != bytes.len() {
        return Err(malformed("slot length"));
    }
    Ok(Slot { id, label, body })
}

fn malformed(what: &'static str) -> Error {
    Error::Malformed { what }
}

/// Bytes read in order, each read checked against what is left.
struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8], Error> {
        let end = self
            .at
            .checked_add(len)
            .ok_or_else(|| malformed("length"))?;
        let taken = self
            .bytes
            .get(self.at..end)
            .ok_or_else(|| malformed("truncated"))?;
        self.at = end;
        Ok(taken)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        let mut out = [0u8; N];
        out.copy_from_slice(self.take(N)?);
        Ok(out)
    }

    fn u16(&mut self) -> Result<u16, Error> {
        self.array().map(u16::from_le_bytes)
    }

    fn u32(&mut self) -> Result<u32, Error> {
        self.array().map(u32::from_le_bytes)
    }

    fn u64(&mut self) -> Result<u64, Error> {
        self.array().map(u64::from_le_bytes)
    }
}
