//! A sealed file locked and open: making one, unlocking it through a slot, reading and writing its payload, and
//! changing its slots.

use core::fmt;
use core::time::Duration;
use std::path::{Path, PathBuf};

use zeroize::Zeroizing;

use crate::crypto::{self, Fill, Key};
use crate::error::Error;
use crate::file::{self, Lock};
use crate::format::{
    self, Body, Cost, Header, MAC_LEN, MAX_LABEL, MAX_PAYLOAD, MAX_SLOTS, Payload, Slot,
};

/// The Argon2id cost of every password slot this crate makes: 64 MiB, 3 passes, 1 lane.
pub const DEFAULT_COST: Cost = Cost {
    memory_kib: 64 * 1024,
    iterations: 3,
    lanes: 1,
};

/// The least Argon2id cost a password slot may have: 19 MiB, 2 passes, 1 lane. A file with a slot under it is
/// refused on open, so an altered header cannot make a password cheaper to guess.
pub const FLOOR: Cost = Cost {
    memory_kib: 19 * 1024,
    iterations: 2,
    lanes: 1,
};

/// The most Argon2id cost a password slot may have: 1 GiB, 32 passes, 16 lanes. A file with a slot over it is
/// refused on open, before any memory is asked for.
pub const CEILING: Cost = Cost {
    memory_kib: 1024 * 1024,
    iterations: 32,
    lanes: 16,
};

/// How long a change waits for another writer's lock before it answers [`Error::Busy`]: 5 seconds.
pub const DEFAULT_LOCK_TIMEOUT: Duration = Duration::from_secs(5);

/// What a file is opened and written with: the derivation's bounds and cost, and the random source.
#[derive(Clone, Copy)]
pub(crate) struct Env {
    pub floor: Cost,
    pub ceiling: Cost,
    pub cost: Cost,
    pub fill: Fill,
    pub lock_timeout: Duration,
}

impl Env {
    pub const SYSTEM: Self = Self {
        floor: FLOOR,
        ceiling: CEILING,
        cost: DEFAULT_COST,
        fill: crypto::system_fill,
        lock_timeout: DEFAULT_LOCK_TIMEOUT,
    };
}

/// What a slot is opened with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SlotKind {
    /// A password, through Argon2id.
    Password,
    /// A 32-byte key, through HKDF-SHA256.
    Key,
    /// A kind this build does not know; it is kept on every rewrite and never opens here.
    Other(u8),
}

/// A slot as anyone may see it: nothing secret.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct SlotInfo {
    /// Its id, unique in the file.
    pub id: u16,
    /// Its label (`passphrase`, `recovery`).
    pub label: String,
    /// What opens it.
    pub kind: SlotKind,
    /// Its Argon2id cost, for a password slot.
    pub cost: Option<Cost>,
}

impl SlotInfo {
    fn of(slot: &Slot) -> Self {
        let (kind, cost) = match &slot.body {
            Body::Password { cost, .. } => (SlotKind::Password, Some(*cost)),
            Body::Key { .. } => (SlotKind::Key, None),
            Body::Other { kind, .. } => (SlotKind::Other(*kind), None),
        };
        Self {
            id: slot.id,
            label: slot.label.clone(),
            kind,
            cost,
        }
    }
}

#[derive(Clone, Copy)]
enum Secret<'a> {
    Password(&'a [u8]),
    Key(&'a [u8; 32]),
}

/// A slot to make: its label and the secret that will open it. `Debug` shows the label and kind only.
#[derive(Clone, Copy)]
pub struct NewSlot<'a> {
    label: &'a str,
    secret: Secret<'a>,
}

impl<'a> NewSlot<'a> {
    /// A slot `password` opens, its key derived with Argon2id at [`DEFAULT_COST`].
    #[must_use]
    pub fn password(label: &'a str, password: &'a [u8]) -> Self {
        Self {
            label,
            secret: Secret::Password(password),
        }
    }

    /// A slot `key` opens, its key derived with HKDF-SHA256: how another store unlocks the file without a password.
    #[must_use]
    pub fn key(label: &'a str, key: &'a [u8; 32]) -> Self {
        Self {
            label,
            secret: Secret::Key(key),
        }
    }
}

impl fmt::Debug for NewSlot<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = match self.secret {
            Secret::Password(_) => SlotKind::Password,
            Secret::Key(_) => SlotKind::Key,
        };
        f.debug_struct("NewSlot")
            .field("label", &self.label)
            .field("kind", &kind)
            .finish_non_exhaustive()
    }
}

/// The associated data of a slot's wrapping: the file's fixed part, then the slot's id, kind, label, salt and cost.
fn slot_aad(file_id: &[u8; 16], slot: &Slot) -> Vec<u8> {
    let mut aad = format::fixed(file_id).to_vec();
    aad.extend_from_slice(&slot.descriptor());
    aad
}

/// A slot `new` opens, with `id`, wrapping `master`.
fn make_slot(
    env: &Env,
    id: u16,
    new: &NewSlot<'_>,
    file_id: &[u8; 16],
    master: &Key,
) -> Result<Slot, Error> {
    if new.label.len() > MAX_LABEL {
        return Err(Error::Argument { what: "the label" });
    }
    let salt: [u8; 16] = crypto::random(env.fill)?;
    let nonce: [u8; 24] = crypto::random(env.fill)?;
    let empty = [0u8; format::WRAPPED_LEN];
    let (body, key) = match new.secret {
        Secret::Password(password) => {
            if password.is_empty() {
                return Err(Error::Argument {
                    what: "an empty password",
                });
            }
            let body = Body::Password {
                cost: env.cost,
                salt,
                nonce,
                wrapped: empty,
            };
            (body, crypto::derive_password(password, &salt, env.cost)?)
        }
        Secret::Key(key) => {
            let body = Body::Key {
                salt,
                nonce,
                wrapped: empty,
            };
            (body, crypto::derive_key_slot(key, &salt))
        }
    };
    let mut slot = Slot {
        id,
        label: new.label.to_owned(),
        body,
    };
    let aad = slot_aad(file_id, &slot);
    let sealed = crypto::wrap(&key, &nonce, &aad, master)?;
    if let Body::Password { wrapped, .. } | Body::Key { wrapped, .. } = &mut slot.body {
        *wrapped = sealed;
    }
    Ok(slot)
}

/// The master key `slot` holds for `secret`; `None` when the slot is of another kind or does not open.
fn open_slot(file_id: &[u8; 16], slot: &Slot, secret: Secret<'_>) -> Result<Option<Key>, Error> {
    let aad = slot_aad(file_id, slot);
    Ok(match (&slot.body, secret) {
        (
            Body::Password {
                cost,
                salt,
                nonce,
                wrapped,
            },
            Secret::Password(password),
        ) => crypto::unwrap(
            &crypto::derive_password(password, salt, *cost)?,
            nonce,
            &aad,
            wrapped,
        ),
        (
            Body::Key {
                salt,
                nonce,
                wrapped,
            },
            Secret::Key(key),
        ) => crypto::unwrap(&crypto::derive_key_slot(key, salt), nonce, &aad, wrapped),
        _ => None,
    })
}

/// The header's code: HMAC-SHA256 over every header byte before it and the payload's preamble.
fn header_code(master: &Key, header: &Header, payload: &Payload) -> Result<[u8; MAC_LEN], Error> {
    let body = header.body()?;
    let key = crypto::mac_key(master, &header.file_id);
    Ok(crypto::mac(&key, &[&body, &payload.preamble()]))
}

fn header_verifies(master: &Key, header: &Header, payload: &Payload) -> Result<bool, Error> {
    let body = header.body()?;
    let key = crypto::mac_key(master, &header.file_id);
    Ok(crypto::mac_matches(
        &key,
        &[&body, &payload.preamble()],
        &header.mac,
    ))
}

/// `plain` encrypted under a fresh payload key and nonce.
fn seal_payload(
    env: &Env,
    master: &Key,
    file_id: &[u8; 16],
    plain: &[u8],
) -> Result<Payload, Error> {
    if plain.len() > MAX_PAYLOAD {
        return Err(Error::TooLarge);
    }
    let salt: [u8; 32] = crypto::random(env.fill)?;
    let nonce: [u8; 24] = crypto::random(env.fill)?;
    let key = crypto::payload_key(master, file_id, &salt);
    let sealed = crypto::seal(&key, &nonce, &format::fixed(file_id), plain)?;
    Ok(Payload {
        salt,
        nonce,
        sealed,
    })
}

// How many payloads this thread has decrypted: what the tests count to see a payload opened once.
#[cfg(test)]
thread_local! {
    pub(crate) static DECRYPTED: core::cell::Cell<usize> = const { core::cell::Cell::new(0) };
}

fn open_payload(master: &Key, file_id: &[u8; 16], payload: &Payload) -> Option<Zeroizing<Vec<u8>>> {
    #[cfg(test)]
    DECRYPTED.with(|count| count.set(count.get() + 1));
    let key = crypto::payload_key(master, file_id, &payload.salt);
    crypto::open(
        &key,
        &payload.nonce,
        &format::fixed(file_id),
        &payload.sealed,
    )
}

/// Makes a sealed file at `path` with one slot and an empty payload, and answers it open.
///
/// # Errors
///
/// [`Error::Exists`] when something is at `path`; [`Error::Argument`] for a label over [`crate::MAX_LABEL`] bytes or
/// an empty password; [`Error::Busy`] when another writer holds the file's lock for [`DEFAULT_LOCK_TIMEOUT`];
/// [`Error::Io`] when the directory is missing or cannot be written; [`Error::Random`].
pub fn create(path: impl AsRef<Path>, first: NewSlot<'_>) -> Result<Sealed, Error> {
    create_with(path.as_ref(), first, Env::SYSTEM)
}

/// As [`create`], waiting up to `limit` for another writer's lock instead of [`DEFAULT_LOCK_TIMEOUT`]; the file
/// answered keeps that limit for its own changes (see [`Sealed::set_lock_timeout`]).
///
/// # Errors
///
/// As [`create`], and [`Error::Busy`] when the lock is still held after `limit`.
pub fn create_within(
    path: impl AsRef<Path>,
    first: NewSlot<'_>,
    limit: Duration,
) -> Result<Sealed, Error> {
    let env = Env {
        lock_timeout: limit,
        ..Env::SYSTEM
    };
    create_with(path.as_ref(), first, env)
}

pub(crate) fn create_with(path: &Path, first: NewSlot<'_>, env: Env) -> Result<Sealed, Error> {
    let _lock = Lock::acquire(path, env.lock_timeout)?;
    if path.symlink_metadata().is_ok() {
        return Err(Error::Exists);
    }
    let master = crypto::random_key(env.fill)?;
    let file_id: [u8; 16] = crypto::random(env.fill)?;
    let slot = make_slot(&env, 1, &first, &file_id, &master)?;
    let payload = seal_payload(&env, &master, &file_id, &[])?;
    let mut header = Header {
        file_id,
        counter: 0,
        slots: vec![slot],
        mac: [0; MAC_LEN],
    };
    header.mac = header_code(&master, &header, &payload)?;
    file::replace(path, &format::encode(&header, &payload)?, env.fill)?;
    Ok(Sealed {
        path: path.to_owned(),
        env,
        master,
        header,
        payload,
        opened_by: Some(1),
        ready: Some(Zeroizing::new(Vec::new())),
    })
}

/// Reads the sealed file at `path` and checks its header's shape; nothing in it is verified until a slot opens.
///
/// # Errors
///
/// [`Error::Io`] when it cannot be read; [`Error::NotSealed`], [`Error::Unsupported`], [`Error::Malformed`] or
/// [`Error::Cost`] when its header is not one this build opens.
pub fn open(path: impl AsRef<Path>) -> Result<Locked, Error> {
    open_with(path.as_ref(), Env::SYSTEM)
}

pub(crate) fn open_with(path: &Path, env: Env) -> Result<Locked, Error> {
    let bytes = file::read(path)?;
    let (header, payload) = format::parse(&bytes, env.floor, env.ceiling)?;
    Ok(Locked {
        path: path.to_owned(),
        env,
        header,
        payload,
    })
}

/// A sealed file as read, before a slot has opened: its slots can be seen and tried.
pub struct Locked {
    path: PathBuf,
    env: Env,
    header: Header,
    payload: Payload,
}

impl fmt::Debug for Locked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Locked")
            .field("path", &self.path)
            .field("counter", &self.header.counter)
            .field("slots", &self.header.slots.len())
            .finish_non_exhaustive()
    }
}

impl Locked {
    /// The slots, in the order they are tried.
    #[must_use]
    pub fn slots(&self) -> Vec<SlotInfo> {
        self.header.slots.iter().map(SlotInfo::of).collect()
    }

    /// The write counter as read: one more on every write. It is not verified until a slot opens.
    #[must_use]
    pub fn counter(&self) -> u64 {
        self.header.counter
    }

    /// The path it was read from.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Sets how long what this opens waits for another writer's lock (default [`DEFAULT_LOCK_TIMEOUT`]).
    pub fn set_lock_timeout(&mut self, limit: Duration) {
        self.env.lock_timeout = limit;
    }

    /// Opens the file with `password`, trying every password slot in order. A file's password slots together cost at
    /// most [`crate::MAX_UNLOCK_WORK`] to try; a file over it is refused by [`crate::open`].
    ///
    /// # Errors
    ///
    /// [`Error::Refused`] when no password slot opens (a wrong password and a damaged slot alike);
    /// [`Error::Damaged`] when one opens but the header or payload does not verify.
    pub fn unlock_password(&self, password: &[u8]) -> Result<Sealed, Error> {
        self.unlock(Secret::Password(password), None)
    }

    /// Opens the file with `password` through the password slot `id` only, paying for that one derivation.
    ///
    /// # Errors
    ///
    /// [`Error::NoSlot`] when `id` is not a password slot of the file; otherwise as [`Locked::unlock_password`].
    pub fn unlock_password_slot(&self, id: u16, password: &[u8]) -> Result<Sealed, Error> {
        let is_password = self
            .header
            .slots
            .iter()
            .any(|slot| slot.id == id && matches!(slot.body, Body::Password { .. }));
        if !is_password {
            return Err(Error::NoSlot);
        }
        self.unlock(Secret::Password(password), Some(id))
    }

    /// Opens the file with `key`, trying every key slot in order.
    ///
    /// # Errors
    ///
    /// As [`Locked::unlock_password`].
    pub fn unlock_key(&self, key: &[u8; 32]) -> Result<Sealed, Error> {
        self.unlock(Secret::Key(key), None)
    }

    /// Tries the slots, in order, or only the one `only` names.
    fn unlock(&self, secret: Secret<'_>, only: Option<u16>) -> Result<Sealed, Error> {
        let mut opened = None;
        for slot in &self.header.slots {
            if only.is_some_and(|id| slot.id != id) {
                continue;
            }
            if let Some(master) = open_slot(&self.header.file_id, slot, secret)? {
                opened = Some((slot.id, master));
                break;
            }
        }
        let (id, master) = opened.ok_or(Error::Refused)?;
        if !header_verifies(&master, &self.header, &self.payload)? {
            return Err(Error::Damaged);
        }
        let plain =
            open_payload(&master, &self.header.file_id, &self.payload).ok_or(Error::Damaged)?;
        Ok(Sealed {
            path: self.path.clone(),
            env: self.env,
            master,
            header: self.header.clone(),
            payload: self.payload.clone(),
            opened_by: Some(id),
            ready: Some(plain),
        })
    }
}

/// An opened payload, in memory that is wiped when dropped. It derefs to its bytes; `Debug` shows its length only.
pub struct Plaintext(Zeroizing<Vec<u8>>);

impl Plaintext {
    /// Its bytes.
    #[must_use]
    pub fn as_slice(&self) -> &[u8] {
        &self.0
    }
}

impl core::ops::Deref for Plaintext {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.0
    }
}

impl AsRef<[u8]> for Plaintext {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

impl fmt::Debug for Plaintext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Plaintext")
            .field("len", &self.0.len())
            .finish()
    }
}

/// A sealed file open: its master key is held, in memory that is wiped when this is dropped.
///
/// Every write takes the file's lock, checks that the file is still the one last read or written here (same counter
/// and same header code; [`Error::Changed`] otherwise), and replaces it whole.
pub struct Sealed {
    path: PathBuf,
    env: Env,
    master: Key,
    header: Header,
    payload: Payload,
    opened_by: Option<u16>,
    /// The payload the call that made this already opened, until the first read takes it or a change replaces it.
    ready: Option<Zeroizing<Vec<u8>>>,
}

impl fmt::Debug for Sealed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Sealed")
            .field("path", &self.path)
            .field("counter", &self.header.counter)
            .field("slots", &self.header.slots.len())
            .finish_non_exhaustive()
    }
}

impl Sealed {
    /// The slots, in the order they are tried.
    #[must_use]
    pub fn slots(&self) -> Vec<SlotInfo> {
        self.header.slots.iter().map(SlotInfo::of).collect()
    }

    /// The write counter of the file as last read or written here, verified: one more on every write. A caller that
    /// keeps it elsewhere can tell an older copy of the file put back in its place.
    #[must_use]
    pub fn counter(&self) -> u64 {
        self.header.counter
    }

    /// The path it was opened at.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Sets how long every later change waits for another writer's lock (default [`DEFAULT_LOCK_TIMEOUT`]); a
    /// change that cannot take it in time answers [`Error::Busy`] and leaves the file as it was.
    pub fn set_lock_timeout(&mut self, limit: Duration) {
        self.env.lock_timeout = limit;
    }

    /// The id of the slot that opened it (1 for a file just made); `None` once that slot is removed or the file is
    /// re-keyed. Unlocking a file again with a password tells which slot that password opens.
    #[must_use]
    pub fn opened_by(&self) -> Option<u16> {
        self.opened_by
    }

    /// The payload as it is on disk now, read again and verified, in memory that is wiped when dropped. The first
    /// read after [`Locked::unlock_password`] (or its siblings) or [`create`] takes the payload that call already
    /// opened when the file is still exactly that one; every later read decrypts what it reads.
    ///
    /// # Errors
    ///
    /// [`Error::Replaced`] when the file at the path is another sealed file; [`Error::Damaged`] when it does not
    /// verify under the master key held; [`Error::RolledBack`] when it is a valid file with a lower counter than the
    /// one verified here (an older copy put back; what is held stays); [`Error::Io`] or a shape error when it cannot
    /// be read. A file opened for the first time cannot tell an older copy from the newest: only a caller that
    /// keeps [`Sealed::counter`] elsewhere can.
    pub fn read(&mut self) -> Result<Plaintext, Error> {
        let bytes = file::read(&self.path)?;
        let (header, payload) = format::parse(&bytes, self.env.floor, self.env.ceiling)?;
        if header.file_id != self.header.file_id {
            return Err(Error::Replaced);
        }
        if !header_verifies(&self.master, &header, &payload)? {
            return Err(Error::Damaged);
        }
        if header.counter < self.header.counter {
            return Err(Error::RolledBack);
        }
        // What unlocking or making the file opened is handed over once, and only while the file is still that.
        let plain = match self.ready.take() {
            Some(plain) if header == self.header && payload == self.payload => plain,
            _ => open_payload(&self.master, &header.file_id, &payload).ok_or(Error::Damaged)?,
        };
        self.header = header;
        self.payload = payload;
        Ok(Plaintext(plain))
    }

    /// Replaces the payload with `plain`, under a fresh payload key and nonce.
    ///
    /// # Errors
    ///
    /// [`Error::TooLarge`] past [`crate::MAX_PAYLOAD`]; [`Error::Changed`] when the file on disk is not the one last
    /// read or written here (another writer wrote it, at whatever counter); [`Error::RolledBack`] when it is an older
    /// state of this file; [`Error::Busy`] when the lock is not free within the time limit; [`Error::Replaced`];
    /// [`Error::Io`].
    pub fn write(&mut self, plain: &[u8]) -> Result<(), Error> {
        if plain.len() > MAX_PAYLOAD {
            return Err(Error::TooLarge);
        }
        self.commit(|env, master, header, payload| {
            *payload = seal_payload(env, master, &header.file_id, plain)?;
            Ok(())
        })
    }

    /// Adds a slot `password` opens and answers its id. Only the header is rewritten.
    ///
    /// # Errors
    ///
    /// [`Error::TooManySlots`]; [`Error::Argument`] for a long label or an empty password; as [`Sealed::write`].
    pub fn add_password(&mut self, label: &str, password: &[u8]) -> Result<u16, Error> {
        self.add(NewSlot::password(label, password))
    }

    /// Adds a slot `key` opens and answers its id. Only the header is rewritten.
    ///
    /// # Errors
    ///
    /// As [`Sealed::add_password`].
    pub fn add_key(&mut self, label: &str, key: &[u8; 32]) -> Result<u16, Error> {
        self.add(NewSlot::key(label, key))
    }

    fn add(&mut self, new: NewSlot<'_>) -> Result<u16, Error> {
        let mut made = 0;
        self.commit(|env, master, header, _| {
            if header.slots.len() >= MAX_SLOTS {
                return Err(Error::TooManySlots);
            }
            made = next_id(&header.slots);
            let slot = make_slot(env, made, &new, &header.file_id, master)?;
            header.slots.push(slot);
            Ok(())
        })?;
        Ok(made)
    }

    /// Removes the slot `id`. Only the header is rewritten.
    ///
    /// Whoever kept a copy of the file from before, and the secret of the removed slot, still opens that copy and
    /// learns the master key, which this file still uses; only [`Sealed::rekey`] ends that.
    ///
    /// # Errors
    ///
    /// [`Error::NoSlot`]; [`Error::LastSlot`] for the only slot; as [`Sealed::write`].
    pub fn remove_slot(&mut self, id: u16) -> Result<(), Error> {
        self.commit(|_, _, header, _| {
            let at = header
                .slots
                .iter()
                .position(|slot| slot.id == id)
                .ok_or(Error::NoSlot)?;
            if header.slots.len() == 1 {
                return Err(Error::LastSlot);
            }
            header.slots.remove(at);
            Ok(())
        })?;
        if self.opened_by == Some(id) {
            self.opened_by = None;
        }
        Ok(())
    }

    /// Gives the password slot `id` a new password, with a fresh salt and nonce at [`DEFAULT_COST`]; its id and label
    /// stay. Only the header is rewritten. As with [`Sealed::remove_slot`], an older copy still opens with the old
    /// password.
    ///
    /// # Errors
    ///
    /// [`Error::NoSlot`] when `id` is not a password slot; [`Error::Argument`] for an empty password; as
    /// [`Sealed::write`].
    pub fn change_password(&mut self, id: u16, password: &[u8]) -> Result<(), Error> {
        self.commit(|env, master, header, _| {
            let at = header
                .slots
                .iter()
                .position(|slot| slot.id == id && matches!(slot.body, Body::Password { .. }))
                .ok_or(Error::NoSlot)?;
            let label = header.slots[at].label.clone();
            header.slots[at] = make_slot(
                env,
                id,
                &NewSlot::password(&label, password),
                &header.file_id,
                master,
            )?;
            Ok(())
        })
    }

    /// Gives the file a new master key and file id: the payload is encrypted again, and `slots` become its only
    /// slots (ids from 1), every other slot dropped. An older copy of the file stays open to its old secrets, but
    /// says nothing of the new master key.
    ///
    /// # Errors
    ///
    /// [`Error::Argument`] for no slot; [`Error::TooManySlots`]; [`Error::Damaged`] when the payload held does not
    /// open; as [`Sealed::write`].
    pub fn rekey(&mut self, slots: &[NewSlot<'_>]) -> Result<(), Error> {
        if slots.is_empty() {
            return Err(Error::Argument { what: "no slot" });
        }
        if slots.len() > MAX_SLOTS {
            return Err(Error::TooManySlots);
        }
        self.commit(|env, master, header, payload| {
            let plain = open_payload(master, &header.file_id, payload).ok_or(Error::Damaged)?;
            let new_master = crypto::random_key(env.fill)?;
            let file_id: [u8; 16] = crypto::random(env.fill)?;
            let mut made = Vec::with_capacity(slots.len());
            for (new, id) in slots.iter().zip(1u16..) {
                made.push(make_slot(env, id, new, &file_id, &new_master)?);
            }
            *payload = seal_payload(env, &new_master, &file_id, &plain)?;
            header.file_id = file_id;
            header.slots = made;
            *master = new_master;
            Ok(())
        })?;
        self.opened_by = None;
        Ok(())
    }

    /// Changes the file under its lock: checks it is the one held, applies `change` to copies, counts the write,
    /// computes the header's code and replaces the file; what is held changes only when the file did.
    fn commit(
        &mut self,
        change: impl FnOnce(&Env, &mut Key, &mut Header, &mut Payload) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let _lock = Lock::acquire(&self.path, self.env.lock_timeout)?;
        let bytes = file::read(&self.path)?;
        let (disk, disk_payload) = format::parse(&bytes, self.env.floor, self.env.ceiling)?;
        if disk.file_id != self.header.file_id {
            return Err(Error::Replaced);
        }
        if disk.counter < self.header.counter {
            return Err(if header_verifies(&self.master, &disk, &disk_payload)? {
                Error::RolledBack
            } else {
                Error::Damaged
            });
        }
        // Two copies that began from one file reach the same counter with different contents; the code covers
        // the counter and the payload's preamble, so it tells them apart.
        if disk.counter != self.header.counter || disk.mac != self.header.mac {
            return Err(Error::Changed);
        }
        let mut master = self.master.clone();
        let mut header = self.header.clone();
        let mut payload = self.payload.clone();
        change(&self.env, &mut master, &mut header, &mut payload)?;
        header.counter = header.counter.checked_add(1).ok_or(Error::Malformed {
            what: "write counter",
        })?;
        header.mac = header_code(&master, &header, &payload)?;
        file::replace(
            &self.path,
            &format::encode(&header, &payload)?,
            self.env.fill,
        )?;
        self.master = master;
        self.header = header;
        self.payload = payload;
        self.ready = None;
        Ok(())
    }
}

/// One more than the highest id, or the lowest free one once the highest is taken.
fn next_id(slots: &[Slot]) -> u16 {
    let highest = slots.iter().map(|slot| slot.id).max().unwrap_or(0);
    highest.checked_add(1).unwrap_or_else(|| {
        (1..=u16::MAX)
            .find(|id| slots.iter().all(|slot| slot.id != *id))
            .unwrap_or(1)
    })
}
