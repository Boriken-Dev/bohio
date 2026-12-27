//! The keys and what they protect: a slot's key from a password or a key, the master key's wrapping, the header's
//! code and the payload's encryption.
//!
//! Every key is 32 bytes in zeroizing storage. The payload and every wrapping use XChaCha20-Poly1305; the slot and
//! payload keys come from HKDF-SHA256 (or Argon2id for a password), each under a label of its own.

use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::aead::AeadInOut;
use chacha20poly1305::{KeyInit, Tag, XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::error::Error;
use crate::format::{Cost, MAC_LEN, TAG_LEN, WRAPPED_LEN};

/// The label of the header code's key.
const HEADER_MAC: &[u8] = b"sealed-file v1 header mac";
/// The label of a payload key.
const PAYLOAD: &[u8] = b"sealed-file v1 payload";
/// The label of a key slot's wrapping key.
const KEY_SLOT: &[u8] = b"sealed-file v1 key slot";

/// A 32-byte key that is wiped when dropped.
pub type Key = Zeroizing<[u8; 32]>;

/// Where random bytes come from: the system's source, or a fixed sequence in this crate's tests.
pub type Fill = fn(&mut [u8]) -> Result<(), Error>;

/// The system's random source.
pub fn system_fill(out: &mut [u8]) -> Result<(), Error> {
    getrandom::fill(out).map_err(|_| Error::Random)
}

/// `N` random bytes from `fill`.
pub fn random<const N: usize>(fill: Fill) -> Result<[u8; N], Error> {
    let mut out = [0u8; N];
    fill(&mut out)?;
    Ok(out)
}

/// A fresh random key from `fill`.
pub fn random_key(fill: Fill) -> Result<Key, Error> {
    let mut key = Zeroizing::new([0u8; 32]);
    fill(key.as_mut_slice())?;
    Ok(key)
}

/// Argon2id (version 0x13) of `password` under `salt` at `cost`, 32 bytes.
///
/// # Errors
///
/// [`Error::Cost`] when Argon2 refuses the cost or cannot have its memory.
pub fn derive_password(password: &[u8], salt: &[u8], cost: Cost) -> Result<Key, Error> {
    let params = Params::new(cost.memory_kib, cost.iterations, cost.lanes, Some(32))
        .map_err(|_| Error::Cost)?;
    let mut key = Zeroizing::new([0u8; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(password, salt, key.as_mut_slice())
        .map_err(|_| Error::Cost)?;
    Ok(key)
}

/// HKDF-SHA256 of `ikm` under `salt`, for `label` and `context`, 32 bytes.
fn expand(ikm: &[u8], salt: Option<&[u8]>, label: &[u8], context: &[u8]) -> Key {
    let mut key = Zeroizing::new([0u8; 32]);
    // 32 bytes is far under HKDF-SHA256's limit of 255 blocks, so expansion cannot fail.
    let _ = Hkdf::<Sha256>::new(salt, ikm).expand_multi_info(&[label, context], key.as_mut_slice());
    key
}

/// The wrapping key of a key slot: HKDF-SHA256 of the caller's key under the slot's salt.
pub fn derive_key_slot(key: &[u8; 32], salt: &[u8; 16]) -> Key {
    expand(key, Some(salt), KEY_SLOT, &[])
}

/// The key of the header's code.
pub fn mac_key(master: &Key, file_id: &[u8; 16]) -> Key {
    expand(master.as_slice(), None, HEADER_MAC, file_id)
}

/// The key of one write's payload, under that write's salt.
pub fn payload_key(master: &Key, file_id: &[u8; 16], salt: &[u8; 32]) -> Key {
    expand(master.as_slice(), Some(salt), PAYLOAD, file_id)
}

/// HMAC-SHA256 under `key` over `parts`, one after another.
pub fn mac(key: &Key, parts: &[&[u8]]) -> [u8; MAC_LEN] {
    let mut code = hmac_of(key, parts).finalize().into_bytes();
    let mut out = [0u8; MAC_LEN];
    out.copy_from_slice(&code);
    zeroize::Zeroize::zeroize(code.as_mut_slice());
    out
}

/// Whether `code` is the HMAC-SHA256 under `key` over `parts`, compared in constant time.
pub fn mac_matches(key: &Key, parts: &[&[u8]], code: &[u8; MAC_LEN]) -> bool {
    hmac_of(key, parts).verify_slice(code).is_ok()
}

fn hmac_of(key: &Key, parts: &[&[u8]]) -> Hmac<Sha256> {
    let mut hmac = <Hmac<Sha256> as KeyInit>::new_from_slice(key.as_slice())
        .unwrap_or_else(|_| unreachable!("HMAC takes a key of any length"));
    for part in parts {
        hmac.update(part);
    }
    hmac
}

fn cipher(key: &Key) -> XChaCha20Poly1305 {
    XChaCha20Poly1305::new_from_slice(key.as_slice())
        .unwrap_or_else(|_| unreachable!("XChaCha20-Poly1305 takes a 32-byte key"))
}

/// `plain` encrypted under `key` with `nonce` and `aad`: the cipher text, then its tag.
pub fn seal(key: &Key, nonce: &[u8; 24], aad: &[u8], plain: &[u8]) -> Result<Vec<u8>, Error> {
    let mut out = Vec::with_capacity(plain.len() + TAG_LEN);
    out.extend_from_slice(plain);
    let tag = cipher(key)
        .encrypt_inout_detached(&XNonce::from(*nonce), aad, out.as_mut_slice().into())
        .map_err(|_| Error::TooLarge)?;
    out.extend_from_slice(tag.as_slice());
    Ok(out)
}

/// What `sealed` (cipher text, then tag) holds under `key`, `nonce` and `aad`, in zeroizing storage; `None` when it
/// does not verify.
pub fn open(key: &Key, nonce: &[u8; 24], aad: &[u8], sealed: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    let body_len = sealed.len().checked_sub(TAG_LEN)?;
    let (body, tag) = sealed.split_at(body_len);
    let tag = Tag::try_from(tag).ok()?;
    let mut plain = Zeroizing::new(Vec::with_capacity(body_len));
    plain.extend_from_slice(body);
    cipher(key)
        .decrypt_inout_detached(
            &XNonce::from(*nonce),
            aad,
            plain.as_mut_slice().into(),
            &tag,
        )
        .ok()?;
    Some(plain)
}

/// The master key wrapped under `key`.
pub fn wrap(
    key: &Key,
    nonce: &[u8; 24],
    aad: &[u8],
    master: &Key,
) -> Result<[u8; WRAPPED_LEN], Error> {
    let sealed = seal(key, nonce, aad, master.as_slice())?;
    let mut out = [0u8; WRAPPED_LEN];
    out.copy_from_slice(&sealed);
    Ok(out)
}

/// The master key `wrapped` holds under `key`; `None` when it does not open.
pub fn unwrap(key: &Key, nonce: &[u8; 24], aad: &[u8], wrapped: &[u8; WRAPPED_LEN]) -> Option<Key> {
    let plain = open(key, nonce, aad, wrapped)?;
    let mut master = Zeroizing::new([0u8; 32]);
    master.copy_from_slice(&plain);
    Some(master)
}
