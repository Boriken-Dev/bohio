//! Items kept as entries of a store: a head that names the current copy, and the chunks of that copy.
//!
//! An item is the entry `h/<id>` (its [`Head`]) and the entries `c/<id>/<revision>/<n>` (its record, cut into chunks).
//! A new copy's chunks are written before the head points at them, so a write that stops half way leaves the old
//! copy whole. One counter of the service hands out every revision, so a removed item written again never repeats
//! one and a revision says nothing of the value; the counter goes with the last item, so revisions start again only
//! once a service is empty. A check and the write it guards hold a file lock.

use alloc::sync::Arc;
use std::path::Path;

use guacara_api::kept::KeptItem;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use zeroize::Zeroizing;

use crate::lock::{Held, ServiceLock};
use crate::record::{self, CHUNK, Head};
use crate::vault::{Fault, Requested, Standing, Vault};

/// What stays unescaped in the name of an entry, a service or a lock file: letters, digits, `-` and `_`. A `.` or a
/// `/` is always escaped, so the parts of a name can be told apart whatever the item is called.
pub(crate) const SAFE: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_');

/// The entry of the counter that hands out revisions.
const COUNTER: &str = "n/revision";
/// How many times a read starts again when a writer replaced the item under it.
const ATTEMPTS: usize = 4;
/// The most of an id's escaped form: the store limits how long an entry's name may be.
const LONGEST_ID: usize = 200;

/// The items of one service in one store.
#[derive(Debug, Clone)]
pub(crate) struct Keep {
    vault: Arc<dyn Vault>,
    lock: ServiceLock,
}

fn head_user(id: &str) -> String {
    format!("h/{}", utf8_percent_encode(id, SAFE))
}

fn chunk_user(id: &str, revision: u64, number: u64) -> String {
    format!("c/{}/{revision}/{number}", utf8_percent_encode(id, SAFE))
}

/// Whether an id fits in the name of an entry.
pub(crate) fn id_fits(id: &str) -> bool {
    utf8_percent_encode(id, SAFE).to_string().len() <= LONGEST_ID
}

impl Keep {
    pub(crate) fn new(vault: Arc<dyn Vault>, lock_dir: &Path, service: &str) -> Self {
        Self {
            vault,
            lock: ServiceLock::new(lock_dir, service),
        }
    }

    pub(crate) fn can_list(&self) -> bool {
        self.vault.can_list()
    }

    /// Asks the store something that changes nothing, to see whether it answers.
    pub(crate) fn probe(&self) -> Result<(), Fault> {
        self.vault.get(COUNTER).map(|_| ())
    }

    /// Whether the store is locked, asked without a call that could prompt.
    pub(crate) fn is_locked(&self) -> Result<Standing, Fault> {
        self.vault.is_locked()
    }

    /// Asks the system to show the window that opens the store, and returns at once.
    pub(crate) fn request_unlock(&self) -> Result<Requested, Fault> {
        self.vault.request_unlock()
    }

    /// Takes the lock of the service until the guard drops.
    pub(crate) fn locked(&self) -> Result<Held, Fault> {
        self.lock.take().map_err(|_| Fault::Unreachable)
    }

    /// The head of an item: which revision is current.
    pub(crate) fn head(&self, id: &str) -> Result<Option<Head>, Fault> {
        match self.vault.get(&head_user(id))? {
            None => Ok(None),
            Some(bytes) => Head::decode(&bytes)
                .map(Some)
                .ok_or(Fault::Damaged("an item's head in the store is damaged")),
        }
    }

    /// An item: its head and what it holds, put together from the chunks.
    pub(crate) fn read(&self, id: &str) -> Result<Option<(Head, KeptItem)>, Fault> {
        'again: for _ in 0..ATTEMPTS {
            let Some(head) = self.head(id)? else {
                return Ok(None);
            };
            let mut whole: Zeroizing<Vec<u8>> =
                Zeroizing::new(Vec::with_capacity(usize::try_from(head.len).unwrap_or(0)));
            for number in 0..head.chunks {
                match self.vault.get(&chunk_user(id, head.revision, number))? {
                    Some(chunk) => whole.extend_from_slice(&chunk),
                    // A writer replaced the item and took this copy away: look at the head again.
                    None => continue 'again,
                }
            }
            if u64::try_from(whole.len()).ok() != Some(head.len) {
                return Err(Fault::Damaged("an item in the store is the wrong length"));
            }
            let item = record::decode(&whole, head.revision)
                .ok_or(Fault::Damaged("an item in the store is not one of ours"))?;
            return Ok(Some((head, item)));
        }
        Err(Fault::Damaged("an item in the store lost a chunk"))
    }

    /// The id of every item, in order. Only a store that can list answers.
    pub(crate) fn ids(&self) -> Result<Vec<String>, Fault> {
        let mut ids: Vec<String> = self
            .vault
            .users()?
            .iter()
            .filter_map(|user| user.strip_prefix("h/"))
            .filter_map(|escaped| percent_decode_str(escaped).decode_utf8().ok())
            .map(|id| id.into_owned())
            .collect();
        ids.sort();
        ids.dedup();
        Ok(ids)
    }

    /// Keeps `item` as `id` under a new revision, which it answers and which is not the one `item` says. The caller holds the lock; `before` is the
    /// head the item had, whose chunks go once the new copy is current.
    pub(crate) fn store(
        &self,
        id: &str,
        item: &KeptItem,
        before: Option<Head>,
    ) -> Result<u64, Fault> {
        let bytes = record::encode(item).ok_or(Fault::Damaged("an item could not be encoded"))?;
        let revision = self.next_revision()?;
        let chunks: Vec<&[u8]> = bytes.chunks(CHUNK).collect();
        let count = chunks.len() as u64;
        let written = (|| {
            for (number, chunk) in chunks.iter().enumerate() {
                self.vault
                    .set(&chunk_user(id, revision, number as u64), chunk)?;
            }
            let head = Head {
                revision,
                chunks: count,
                len: bytes.len() as u64,
            };
            self.vault.set(&head_user(id), &head.encode())
        })();
        if let Err(fault) = written {
            self.forget_chunks(id, revision, count);
            return Err(fault);
        }
        if let Some(old) = before {
            self.forget_chunks(id, old.revision, old.chunks);
        }
        Ok(revision)
    }

    /// Takes item `id` away, as `head` says it stands. The caller holds the lock.
    pub(crate) fn erase(&self, id: &str, head: Head) -> Result<(), Fault> {
        self.vault.delete(&head_user(id))?;
        self.forget_chunks(id, head.revision, head.chunks);
        self.forget_counter_if_empty();
        Ok(())
    }

    /// Takes the revision counter away when no item is left, so an emptied service leaves nothing in the store. A
    /// store that cannot list keeps it, and so does one that does not answer: a counter left is harmless. The caller
    /// holds the lock, so no writer takes a revision between the check and the delete.
    fn forget_counter_if_empty(&self) {
        if !self.vault.can_list() {
            return;
        }
        if let Ok(users) = self.vault.users()
            && !users.iter().any(|user| user.starts_with("h/"))
        {
            let _ = self.vault.delete(COUNTER);
        }
    }

    /// Takes a copy's chunks away; what cannot be taken is left, and never read again.
    fn forget_chunks(&self, id: &str, revision: u64, count: u64) {
        for number in 0..count {
            let _ = self.vault.delete(&chunk_user(id, revision, number));
        }
    }

    /// The next revision of the service.
    fn next_revision(&self) -> Result<u64, Fault> {
        let last = match self.vault.get(COUNTER)? {
            None => 0,
            Some(bytes) => {
                let bytes: [u8; 8] = bytes
                    .as_slice()
                    .try_into()
                    .map_err(|_| Fault::Damaged("the store's revision counter is damaged"))?;
                u64::from_le_bytes(bytes)
            }
        };
        let next = last.saturating_add(1);
        self.vault.set(COUNTER, &next.to_le_bytes())?;
        Ok(next)
    }
}

#[cfg(test)]
impl Keep {
    /// Takes the service's counter away, which a test of the real store does last to leave nothing behind.
    pub(crate) fn forget_counter(&self) -> Result<(), Fault> {
        self.vault.delete(COUNTER)
    }
}
