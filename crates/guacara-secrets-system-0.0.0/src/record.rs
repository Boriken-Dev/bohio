//! What one item is when it is kept: the record of its fields, and the small head that says which copy is current.

use guacara_api::Holds;
use guacara_api::guatiao::value::wire;
use guacara_api::guatiao::{Alloc, FromValue, ToValue};
use guacara_api::kept::{KeptField, KeptItem};
use zeroize::Zeroizing;

/// The most one entry of the store holds in bytes. Credential Manager refuses more than 2,560 bytes of a secret, so a
/// record is cut below that, on every system, and put together again when it is read.
pub(crate) const CHUNK: usize = 2048;

/// One item as it is kept: everything but its id and its revision, which its head says.
#[derive(ToValue, FromValue)]
#[map(crate = ::guacara_api::guatiao)]
struct Record {
    title: Option<String>,
    kind: String,
    hosts: Vec<String>,
    fields: Vec<KeptField>,
}

/// The item's record as bytes in Guatiao's wire encoding, in memory that is wiped when it is dropped.
pub(crate) fn encode(item: &KeptItem) -> Option<Zeroizing<Vec<u8>>> {
    let item = item.clone();
    let record = Record {
        title: item.title,
        kind: item.kind,
        hosts: item.hosts,
        fields: item.fields,
    };
    let value = record.to_value_in(Alloc::wiping()).ok()?;
    let mut bytes = Zeroizing::new(Vec::new());
    wire::encode(&value, &mut bytes).ok()?;
    Some(bytes)
}

/// The item at `revision` whose record `bytes` hold, or none when they are not one.
pub(crate) fn decode(bytes: &[u8], revision: u64) -> Option<KeptItem> {
    let value = wire::decode_in(Alloc::wiping(), bytes).ok()?;
    let record = Record::from_value(&value).ok()?;
    let mut item = KeptItem::new(revision);
    item.title = record.title;
    item.kind = record.kind;
    item.hosts = record.hosts;
    item.fields = record.fields;
    Some(item)
}

/// The holds of an item as bytes, in memory that is wiped when it is dropped.
pub(crate) fn encode_holds(holds: &Holds) -> Option<Zeroizing<Vec<u8>>> {
    let value = holds.to_value_in(Alloc::wiping()).ok()?;
    wire::to_bytes_exact(&value).map(Zeroizing::new).ok()
}

/// The holds `bytes` say, or none when they are not that.
pub(crate) fn decode_holds(bytes: &[u8]) -> Option<Holds> {
    Holds::from_value(&wire::decode_in(Alloc::wiping(), bytes).ok()?).ok()
}

/// Which copy of an item is current: its revision, and how many chunks of what size make it up.
#[derive(ToValue, FromValue, Debug, Clone, Copy, PartialEq, Eq)]
#[map(crate = ::guacara_api::guatiao)]
pub(crate) struct Head {
    pub revision: u64,
    pub chunks: u64,
    pub len: u64,
}

impl Head {
    pub(crate) fn encode(self) -> Vec<u8> {
        let mut bytes = Vec::new();
        if let Ok(value) = self.to_value() {
            let _ = wire::encode(&value, &mut bytes);
        }
        bytes
    }

    pub(crate) fn decode(bytes: &[u8]) -> Option<Self> {
        let value = wire::decode(bytes).ok()?;
        Self::from_value(&value).ok()
    }
}
