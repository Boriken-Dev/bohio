//! AES-256-GCM from Windows' CNG (`bcrypt.dll`), which picks the processor's AES instructions at
//! run time and uses its own code on a chip without them. Built for ARM64 Windows only, where
//! RustCrypto's `aes` does not detect those instructions.
//!
//! The key object lives in a buffer of ours, on the heap, so it does not move and its erasure is
//! ours to make: [`Key`]'s drop destroys the key and then zeroes that buffer, whatever
//! `BCryptDestroyKey` does with it, which Microsoft's documentation leaves unsaid.
//!
//! This is the crate's only `unsafe` code; each block says why it holds.

#![deny(clippy::undocumented_unsafe_blocks)]

use alloc::vec;
use alloc::vec::Vec;
use core::ptr;

use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_AES_GCM_ALG_HANDLE, BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO,
    BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO_VERSION, BCRYPT_KEY_HANDLE, BCRYPT_OBJECT_LENGTH,
    BCryptDecrypt, BCryptDestroyKey, BCryptEncrypt, BCryptGenerateSymmetricKey, BCryptGetProperty,
};
use zeroize::Zeroize as _;

use super::{KEYLEN, TAGLEN};

const NONCELEN: usize = 12;

/// A CNG AES-256-GCM key, in a key object buffer this value owns.
pub(super) struct Key {
    handle: BCRYPT_KEY_HANDLE,
    /// The key object: the expanded key and GHASH's tables. 16-byte units, for its alignment. A
    /// `Vec` and not a `Box`: CNG writes through its own pointer while this value moves, and a
    /// moved `Box` claims to be the only way to its memory.
    object: Vec<u128>,
}

// SAFETY: the handle names memory in `object`, which this value owns, and CNG keeps no reference
// to the thread that made it. Every call into CNG takes `&mut self`, so a shared `&Key` gives no
// access to it, and nothing is ever used by two threads at once.
unsafe impl Send for Key {}
// SAFETY: as above, `&Key` reaches nothing.
unsafe impl Sync for Key {}

impl Key {
    /// A key from its 32 bytes; `None` when CNG refuses it, for the caller to use another cipher.
    pub(super) fn new(secret: &[u8]) -> Option<Self> {
        if secret.len() != KEYLEN {
            return None;
        }
        let mut length = 0u32;
        let mut written = 0u32;
        // SAFETY: the algorithm handle is a pseudo-handle, valid in every process from Windows 10
        // on; the output is a live u32 of the size passed, and `written` a live u32.
        let status = unsafe {
            BCryptGetProperty(
                BCRYPT_AES_GCM_ALG_HANDLE,
                BCRYPT_OBJECT_LENGTH,
                ptr::from_mut(&mut length).cast(),
                4,
                &mut written,
                0,
            )
        };
        if status != 0 || written != 4 {
            return None;
        }
        let units = usize::try_from(length).ok()?.div_ceil(16);
        let mut object = vec![0u128; units];
        let object_length = u32::try_from(units * 16).ok()?;
        let mut handle: BCRYPT_KEY_HANDLE = ptr::null_mut();
        // SAFETY: `object` is live, writable and `object_length` bytes long, and outlives the
        // handle: `Drop` destroys the handle before the buffer is freed. `secret` is 32 live bytes.
        let status = unsafe {
            BCryptGenerateSymmetricKey(
                BCRYPT_AES_GCM_ALG_HANDLE,
                &mut handle,
                object.as_mut_ptr().cast(),
                object_length,
                secret.as_ptr(),
                32,
                0,
            )
        };
        if status != 0 {
            object.zeroize();
            return None;
        }
        Some(Self { handle, object })
    }

    /// The ciphertext followed by the tag; `None` when CNG refuses.
    pub(super) fn encrypt(
        &mut self,
        nonce: &[u8; NONCELEN],
        ad: &[u8],
        plaintext: &[u8],
    ) -> Option<Vec<u8>> {
        let length = u32::try_from(plaintext.len()).ok()?;
        let mut out = vec![0u8; plaintext.len() + TAGLEN];
        let (body, tag) = out.split_at_mut(plaintext.len());
        let mut nonce = *nonce;
        let mut info = mode_info(&mut nonce, ad, tag.as_mut_ptr())?;
        let mut written = 0u32;
        // SAFETY: the key handle is live while `self` is. `info` points at the nonce, the tag's 16
        // writable bytes and `ad`, all live for the call; CNG only reads `ad`, though the field is
        // `*mut`. Input and output are distinct live buffers of `length` bytes.
        let status = unsafe {
            BCryptEncrypt(
                self.handle,
                plaintext.as_ptr(),
                length,
                ptr::from_mut(&mut info).cast(),
                ptr::null_mut(),
                0,
                body.as_mut_ptr(),
                length,
                &mut written,
                0,
            )
        };
        (status == 0 && written == length).then_some(out)
    }

    /// The plaintext of a ciphertext followed by its tag; `None` when it does not authenticate.
    pub(super) fn decrypt(
        &mut self,
        nonce: &[u8; NONCELEN],
        ad: &[u8],
        sealed: &[u8],
    ) -> Option<Vec<u8>> {
        let body_length = sealed.len().checked_sub(TAGLEN)?;
        let (body, tag) = sealed.split_at(body_length);
        let length = u32::try_from(body_length).ok()?;
        let mut tag: [u8; TAGLEN] = tag.try_into().ok()?;
        let mut nonce = *nonce;
        let mut info = mode_info(&mut nonce, ad, tag.as_mut_ptr())?;
        let mut out = vec![0u8; body_length];
        let mut written = 0u32;
        // SAFETY: as in `encrypt`; here CNG reads the tag, and writes `length` bytes into `out`.
        let status = unsafe {
            BCryptDecrypt(
                self.handle,
                body.as_ptr(),
                length,
                ptr::from_mut(&mut info).cast(),
                ptr::null_mut(),
                0,
                out.as_mut_ptr(),
                length,
                &mut written,
                0,
            )
        };
        (status == 0 && written == length).then_some(out)
    }
}

/// GCM's parameters for one call. The pointers are valid as long as `nonce`, `ad` and the tag are.
fn mode_info(
    nonce: &mut [u8; NONCELEN],
    ad: &[u8],
    tag: *mut u8,
) -> Option<BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO> {
    Some(BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO {
        cbSize: u32::try_from(size_of::<BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO>()).ok()?,
        dwInfoVersion: BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO_VERSION,
        pbNonce: nonce.as_mut_ptr(),
        cbNonce: NONCELEN as u32,
        // An empty `ad` is passed as no pointer at all.
        pbAuthData: if ad.is_empty() {
            ptr::null_mut()
        } else {
            ad.as_ptr().cast_mut()
        },
        cbAuthData: u32::try_from(ad.len()).ok()?,
        pbTag: tag,
        cbTag: TAGLEN as u32,
        ..BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO::default()
    })
}

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: the handle is live and destroyed once, here, before `object` is freed.
        unsafe {
            BCryptDestroyKey(self.handle);
        }
        self.object.zeroize();
    }
}
