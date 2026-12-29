//! The two cipher suites that are used, and the keys of a session (IPMI 2.0, sections 13.28 to 13.32).
//!
//! Every suite here signs and encrypts. There is no value for one that does not, so none can be chosen or proposed.

use aes::Aes128;
use cbc::cipher::{BlockModeDecrypt, BlockModeEncrypt, KeyIvInit};
use hmac::{Hmac, KeyInit, Mac};
use sha1::Sha1;
use sha2::Sha256;

/// AES's block, and the length of the initialisation vector in front of every encrypted payload.
const BLOCK: usize = 16;
/// What the session integrity key signs to give each of the two keys: twenty times 1 or 2, whatever the suite.
const CONSTANT: usize = 20;

/// A cipher suite, by its number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Suite {
    /// Suite 3: HMAC-SHA1 to sign in and to sign, AES-128 to encrypt.
    Sha1,
    /// Suite 17: HMAC-SHA256 to sign in and to sign, AES-128 to encrypt.
    Sha256,
}

fn signed<M: Mac>(mut mac: M, parts: &[&[u8]]) -> M {
    for part in parts {
        mac.update(part);
    }
    mac
}

impl Suite {
    pub(crate) fn number(self) -> u16 {
        match self {
            Self::Sha1 => 3,
            Self::Sha256 => 17,
        }
    }

    pub(crate) fn from_number(number: u16) -> Option<Self> {
        match number {
            3 => Some(Self::Sha1),
            17 => Some(Self::Sha256),
            _ => None,
        }
    }

    /// The numbers of its authentication, integrity and confidentiality algorithms.
    pub(super) fn algorithms(self) -> [u8; 3] {
        match self {
            Self::Sha1 => [0x01, 0x01, 0x01],
            Self::Sha256 => [0x03, 0x04, 0x01],
        }
    }

    /// How long its whole HMAC is.
    pub(super) fn digest_len(self) -> usize {
        match self {
            Self::Sha1 => 20,
            Self::Sha256 => 32,
        }
    }

    /// How much of an HMAC a packet carries.
    pub(super) fn code_len(self) -> usize {
        match self {
            Self::Sha1 => 12,
            Self::Sha256 => 16,
        }
    }

    /// The HMAC of `parts`, one after the other.
    pub(super) fn mac(self, key: &[u8], parts: &[&[u8]]) -> Vec<u8> {
        const ANY: &str = "HMAC takes a key of any length";
        match self {
            Self::Sha1 => {
                let mac = <Hmac<Sha1>>::new_from_slice(key).expect(ANY);
                signed(mac, parts).finalize().into_bytes().to_vec()
            }
            Self::Sha256 => {
                let mac = <Hmac<Sha256>>::new_from_slice(key).expect(ANY);
                signed(mac, parts).finalize().into_bytes().to_vec()
            }
        }
    }

    /// Whether `code` is the first `length` bytes of the HMAC of `parts`, compared in constant time.
    pub(super) fn proves(self, key: &[u8], parts: &[&[u8]], code: &[u8], length: usize) -> bool {
        const ANY: &str = "HMAC takes a key of any length";
        if code.len() != length {
            return false;
        }
        match self {
            Self::Sha1 => {
                let mac = <Hmac<Sha1>>::new_from_slice(key).expect(ANY);
                signed(mac, parts).verify_truncated_left(code).is_ok()
            }
            Self::Sha256 => {
                let mac = <Hmac<Sha256>>::new_from_slice(key).expect(ANY);
                signed(mac, parts).verify_truncated_left(code).is_ok()
            }
        }
    }
}

/// The keys of one session. It has no `Debug`.
pub(super) struct Keys {
    pub(super) suite: Suite,
    /// Signs the packets.
    integrity: Vec<u8>,
    /// Encrypts the payloads.
    confidentiality: [u8; BLOCK],
}

impl Keys {
    /// The keys that come of the session integrity key `sik`.
    pub(super) fn derive(suite: Suite, sik: &[u8]) -> Self {
        let mut confidentiality = [0; BLOCK];
        confidentiality.copy_from_slice(&suite.mac(sik, &[&[0x02; CONSTANT]])[..BLOCK]);
        Self {
            suite,
            integrity: suite.mac(sik, &[&[0x01; CONSTANT]]),
            confidentiality,
        }
    }

    /// The code that goes behind a packet whose signed span is `span`.
    pub(super) fn sign(&self, span: &[u8]) -> Vec<u8> {
        let mut code = self.suite.mac(&self.integrity, &[span]);
        code.truncate(self.suite.code_len());
        code
    }

    pub(super) fn signed(&self, span: &[u8], code: &[u8]) -> bool {
        let length = self.suite.code_len();
        self.suite.proves(&self.integrity, &[span], code, length)
    }

    /// An initialisation vector and `payload` encrypted with it. The padding is 1, 2, 3 and so on, then its length.
    pub(super) fn encrypt(&self, payload: &[u8]) -> Vec<u8> {
        let iv: [u8; BLOCK] = rand::random();
        let pad = (BLOCK - (payload.len() + 1) % BLOCK) % BLOCK;
        let mut out = iv.to_vec();
        out.extend_from_slice(payload);
        out.extend((1..=pad).map(|each| each as u8));
        out.push(pad as u8);
        let mut cipher = cbc::Encryptor::<Aes128>::new(&self.confidentiality.into(), &iv.into());
        for block in out[BLOCK..].as_chunks_mut::<BLOCK>().0 {
            cipher.encrypt_block(block.into());
        }
        out
    }

    /// The payload that [`Keys::encrypt`] encrypted; `None` for bytes that cannot be one.
    pub(super) fn decrypt(&self, data: &[u8]) -> Option<Vec<u8>> {
        let (iv, encrypted) = data.split_first_chunk::<BLOCK>()?;
        if encrypted.is_empty() || encrypted.len() % BLOCK != 0 {
            return None;
        }
        let mut plain = encrypted.to_vec();
        let mut cipher = cbc::Decryptor::<Aes128>::new(&self.confidentiality.into(), &(*iv).into());
        for block in plain.as_chunks_mut::<BLOCK>().0 {
            cipher.decrypt_block(block.into());
        }
        let pad = usize::from(*plain.last()?);
        let length = plain.len().checked_sub(pad + 1)?;
        plain.truncate(length);
        Some(plain)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    /// RFC 2202 and RFC 4231, test case 2.
    #[test]
    fn each_suite_signs_with_its_own_hmac() {
        let parts: [&[u8]; 2] = [b"what do ya want ", b"for nothing?"];
        assert_eq!(
            hex(&Suite::Sha1.mac(b"Jefe", &parts)),
            "effcdf6ae5eb2fa2d27416d5f184df9c259a7c79"
        );
        assert_eq!(
            hex(&Suite::Sha256.mac(b"Jefe", &parts)),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    #[test]
    fn a_code_is_proved_whole_or_cut_to_its_length_and_no_other() {
        for suite in [Suite::Sha1, Suite::Sha256] {
            let whole = suite.mac(b"key", &[b"data"]);
            assert!(suite.proves(b"key", &[b"data"], &whole, suite.digest_len()));
            let cut = &whole[..suite.code_len()];
            assert!(suite.proves(b"key", &[b"data"], cut, suite.code_len()));
            assert!(!suite.proves(b"key", &[b"data"], &cut[..4], suite.code_len()));
            assert!(!suite.proves(b"key", &[b"data"], &[], suite.code_len()));
            assert!(!suite.proves(b"other", &[b"data"], cut, suite.code_len()));
        }
    }

    #[test]
    fn a_payload_of_any_length_comes_back_from_encryption() {
        let keys = Keys::derive(Suite::Sha256, &[7; 32]);
        for length in 0..70 {
            let payload: Vec<u8> = (0..length).collect();
            let encrypted = keys.encrypt(&payload);
            assert_eq!(encrypted.len() % BLOCK, 0);
            assert!(encrypted.len() > BLOCK + payload.len());
            assert_eq!(keys.decrypt(&encrypted), Some(payload));
        }
    }

    #[test]
    fn bytes_that_are_no_encrypted_payload_are_nothing() {
        let keys = Keys::derive(Suite::Sha1, &[7; 20]);
        for length in 0..80 {
            // Only must not panic: most are refused, and one may decrypt to anything.
            let _ = keys.decrypt(&vec![0x5A; length]);
        }
        assert_eq!(keys.decrypt(&[0; BLOCK]), None);
        assert_eq!(keys.decrypt(&[0; BLOCK + 7]), None);
    }
}
