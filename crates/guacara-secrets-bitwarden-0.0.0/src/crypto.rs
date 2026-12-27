//! The vault's cryptography, as Bitwarden's clients do it: the master key from the master password and the account's
//! KDF, the hash that proves the password to the server, the stretched key that opens the account's key, and the
//! EncStrings every value of the vault is kept in.
//!
//! Every key lives in memory that is wiped when dropped. An error names what failed and never holds a key, a value or
//! what the server sent.

use core::fmt;

use aes::Aes256;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use cbc::cipher::block_padding::Pkcs7;
use cbc::cipher::{BlockModeDecrypt, KeyIvInit};
use hmac::{Hmac, KeyInit, Mac};
use rsa::pkcs8::DecodePrivateKey;
use rsa::{Oaep, PrivateKey};
use sha1::Sha1;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

/// Why a cryptographic step failed. Holds nothing it was given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CryptoError {
    /// The text is not an EncString of a type this provider reads, or a part has the wrong length.
    Malformed,
    /// The MAC does not verify: the key is not the one it was made with, or the data was changed.
    Mac,
    /// The MAC verified and the plaintext still could not be read (its padding, its encoding).
    Content,
    /// The account's KDF is one this provider does not know, or its parameters are outside what Bitwarden's
    /// clients accept.
    Kdf,
}

/// A symmetric key of the vault: 32 bytes for AES-256-CBC and 32 for HMAC-SHA256. The account's key, an
/// organisation's key and an item's own key are each one of these.
#[derive(Clone)]
pub(crate) struct SymmetricKey {
    enc: Zeroizing<[u8; 32]>,
    mac: Zeroizing<[u8; 32]>,
}

impl fmt::Debug for SymmetricKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SymmetricKey([redacted])")
    }
}

impl SymmetricKey {
    /// The key whose 64 bytes are the encryption key, then the MAC key.
    pub(crate) fn from_bytes(bytes: &[u8]) -> Result<Self, CryptoError> {
        if bytes.len() != 64 {
            return Err(CryptoError::Malformed);
        }
        let mut enc = Zeroizing::new([0_u8; 32]);
        let mut mac = Zeroizing::new([0_u8; 32]);
        enc.copy_from_slice(&bytes[..32]);
        mac.copy_from_slice(&bytes[32..]);
        Ok(Self { enc, mac })
    }
}

/// The account's key derivation, as the server describes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kdf {
    /// PBKDF2-HMAC-SHA256 with this many iterations (`kdf` 0).
    Pbkdf2 { iterations: u32 },
    /// Argon2id, version 0x13 (`kdf` 1); `memory_mib` in mebibytes.
    Argon2id {
        iterations: u32,
        memory_mib: u32,
        parallelism: u32,
    },
}

impl Kdf {
    /// The KDF the server's numbers describe, within the bounds Bitwarden's clients accept: a server that asks for
    /// less would get a password hash that is cheap to guess from, so it is refused.
    pub(crate) fn of(
        kind: u32,
        iterations: Option<u32>,
        memory_mib: Option<u32>,
        parallelism: Option<u32>,
    ) -> Result<Self, CryptoError> {
        match kind {
            0 => {
                let iterations = iterations.ok_or(CryptoError::Kdf)?;
                (5_000..=2_000_000)
                    .contains(&iterations)
                    .then_some(Self::Pbkdf2 { iterations })
                    .ok_or(CryptoError::Kdf)
            }
            1 => {
                let (Some(iterations), Some(memory_mib), Some(parallelism)) =
                    (iterations, memory_mib, parallelism)
                else {
                    return Err(CryptoError::Kdf);
                };
                ((2..=10).contains(&iterations)
                    && (16..=1024).contains(&memory_mib)
                    && (1..=16).contains(&parallelism))
                .then_some(Self::Argon2id {
                    iterations,
                    memory_mib,
                    parallelism,
                })
                .ok_or(CryptoError::Kdf)
            }
            _ => Err(CryptoError::Kdf),
        }
    }
}

/// The master key: the master password through the account's KDF, salted with the account's e-mail address.
pub(crate) struct MasterKey(Zeroizing<[u8; 32]>);

impl fmt::Debug for MasterKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MasterKey([redacted])")
    }
}

/// The salt Bitwarden's clients use: the e-mail address trimmed and lower-cased.
pub(crate) fn salt_of(email: &str) -> String {
    email.trim().to_lowercase()
}

impl MasterKey {
    /// Derives the master key. PBKDF2 is salted with the e-mail address itself, Argon2id with its SHA-256.
    pub(crate) fn derive(password: &str, email: &str, kdf: Kdf) -> Result<Self, CryptoError> {
        let salt = salt_of(email);
        let mut key = Zeroizing::new([0_u8; 32]);
        match kdf {
            Kdf::Pbkdf2 { iterations } => {
                pbkdf2::pbkdf2_hmac::<Sha256>(
                    password.as_bytes(),
                    salt.as_bytes(),
                    iterations,
                    &mut *key,
                );
            }
            Kdf::Argon2id {
                iterations,
                memory_mib,
                parallelism,
            } => {
                let salt = Sha256::digest(salt.as_bytes());
                let params = argon2::Params::new(
                    memory_mib.saturating_mul(1024),
                    iterations,
                    parallelism,
                    Some(32),
                )
                .map_err(|_| CryptoError::Kdf)?;
                argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params)
                    .hash_password_into(password.as_bytes(), &salt, &mut *key)
                    .map_err(|_| CryptoError::Kdf)?;
            }
        }
        Ok(Self(key))
    }

    /// The master key as it is, for a test that checks the derivation.
    #[cfg(test)]
    pub(crate) fn bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// What proves the master password to the server: PBKDF2-HMAC-SHA256 of the master key, salted with the
    /// password, one iteration, in base64.
    pub(crate) fn password_hash(&self, password: &str) -> Zeroizing<String> {
        password_hash(&*self.0, password.as_bytes())
    }

    /// The stretched master key: HKDF-Expand (SHA-256) of the master key with the infos `enc` and `mac`.
    pub(crate) fn stretch(&self) -> SymmetricKey {
        let (enc, mac) = stretch(&*self.0);
        SymmetricKey { enc, mac }
    }
}

/// PBKDF2-HMAC-SHA256 of `key` salted with `password`, one iteration, 32 bytes, in base64.
fn password_hash(key: &[u8], password: &[u8]) -> Zeroizing<String> {
    let mut hash = Zeroizing::new([0_u8; 32]);
    pbkdf2::pbkdf2_hmac::<Sha256>(key, password, 1, &mut *hash);
    Zeroizing::new(STANDARD.encode(*hash))
}

/// HKDF-Expand of `prk` with the infos `enc` and `mac`, 32 bytes each.
fn stretch(prk: &[u8]) -> (Zeroizing<[u8; 32]>, Zeroizing<[u8; 32]>) {
    let mut enc = Zeroizing::new([0_u8; 32]);
    let mut mac = Zeroizing::new([0_u8; 32]);
    // A PRK of at least the hash's length is always accepted, and 32 bytes is always a length it can give.
    if let Ok(hkdf) = hkdf::Hkdf::<Sha256>::from_prk(prk) {
        let _ = hkdf.expand(b"enc", &mut *enc);
        let _ = hkdf.expand(b"mac", &mut *mac);
    }
    (enc, mac)
}

/// An encrypted value of the vault, as `<type>.<parts>` text.
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum EncString {
    /// Type 2: AES-256-CBC with PKCS#7 padding, and an HMAC-SHA256 over the IV and the ciphertext.
    Aes {
        iv: [u8; 16],
        data: Vec<u8>,
        mac: [u8; 32],
    },
    /// Type 4 (RSA-OAEP with SHA-1) or type 3 (with SHA-256), under the account's RSA key: an organisation's key.
    Rsa { sha256: bool, data: Vec<u8> },
}

impl fmt::Debug for EncString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("EncString")
    }
}

fn decoded(part: &str) -> Result<Vec<u8>, CryptoError> {
    STANDARD.decode(part).map_err(|_| CryptoError::Malformed)
}

impl EncString {
    /// Reads `text`. Type 0 (AES with no MAC) and the other types are refused: a value that cannot be authenticated is
    /// not decrypted.
    pub(crate) fn parse(text: &str) -> Result<Self, CryptoError> {
        let (kind, rest) = text.split_once('.').ok_or(CryptoError::Malformed)?;
        let parts: Vec<&str> = rest.split('|').collect();
        match (kind, parts.as_slice()) {
            ("2", [iv, data, mac]) => {
                let iv: [u8; 16] = decoded(iv)?
                    .try_into()
                    .map_err(|_| CryptoError::Malformed)?;
                let mac: [u8; 32] = decoded(mac)?
                    .try_into()
                    .map_err(|_| CryptoError::Malformed)?;
                let data = decoded(data)?;
                if data.is_empty() || data.len() % 16 != 0 {
                    return Err(CryptoError::Malformed);
                }
                Ok(Self::Aes { iv, data, mac })
            }
            ("3" | "4", [data]) => Ok(Self::Rsa {
                sha256: kind == "3",
                data: decoded(data)?,
            }),
            _ => Err(CryptoError::Malformed),
        }
    }

    /// The text of this EncString, as a server keeps it.
    #[cfg(test)]
    pub(crate) fn to_text(&self) -> String {
        match self {
            Self::Aes { iv, data, mac } => format!(
                "2.{}|{}|{}",
                STANDARD.encode(iv),
                STANDARD.encode(data),
                STANDARD.encode(mac)
            ),
            Self::Rsa { sha256, data } => {
                format!("{}.{}", if *sha256 { 3 } else { 4 }, STANDARD.encode(data))
            }
        }
    }

    /// Decrypts a type 2 value with `key`. The MAC is checked first, in constant time; nothing is decrypted when it
    /// does not verify.
    pub(crate) fn decrypt(&self, key: &SymmetricKey) -> Result<Zeroizing<Vec<u8>>, CryptoError> {
        let Self::Aes { iv, data, mac } = self else {
            return Err(CryptoError::Malformed);
        };
        let mut check =
            <Hmac<Sha256> as KeyInit>::new_from_slice(&*key.mac).map_err(|_| CryptoError::Mac)?;
        check.update(iv);
        check.update(data);
        let tag = check.finalize().into_bytes();
        if !bool::from(tag.as_slice().ct_eq(mac.as_slice())) {
            return Err(CryptoError::Mac);
        }
        let mut plain = Zeroizing::new(data.clone());
        let length = cbc::Decryptor::<Aes256>::new_from_slices(&*key.enc, iv)
            .map_err(|_| CryptoError::Malformed)?
            .decrypt_padded::<Pkcs7>(&mut plain)
            .map_err(|_| CryptoError::Content)?
            .len();
        plain.truncate(length);
        Ok(plain)
    }

    /// Decrypts a type 2 value that holds text.
    pub(crate) fn decrypt_text(
        &self,
        key: &SymmetricKey,
    ) -> Result<Zeroizing<String>, CryptoError> {
        let mut bytes = self.decrypt(key)?;
        let text = core::str::from_utf8(&bytes)
            .map_err(|_| CryptoError::Content)?
            .to_owned();
        zeroize::Zeroize::zeroize(&mut *bytes);
        Ok(Zeroizing::new(text))
    }

    /// Decrypts a type 2 value that holds a key of the vault.
    pub(crate) fn decrypt_key(&self, key: &SymmetricKey) -> Result<SymmetricKey, CryptoError> {
        SymmetricKey::from_bytes(&self.decrypt(key)?).map_err(|_| CryptoError::Content)
    }

    /// Decrypts a type 3 or 4 value with the account's RSA key: an organisation's key.
    pub(crate) fn decrypt_rsa(&self, key: &PrivateKey) -> Result<SymmetricKey, CryptoError> {
        let Self::Rsa { sha256, data } = self else {
            return Err(CryptoError::Malformed);
        };
        let plain = Zeroizing::new(
            if *sha256 {
                key.decrypt(Oaep::<Sha256>::new(), data)
            } else {
                key.decrypt(Oaep::<Sha1>::new(), data)
            }
            .map_err(|_| CryptoError::Content)?,
        );
        SymmetricKey::from_bytes(&plain).map_err(|_| CryptoError::Content)
    }
}

/// The account's RSA key from its PKCS#8 DER, which arrives as a type 2 value under the account's key.
pub(crate) fn private_key(der: &[u8]) -> Result<PrivateKey, CryptoError> {
    PrivateKey::from_pkcs8_der(der).map_err(|_| CryptoError::Content)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cbc::cipher::BlockModeEncrypt;

    fn hex(text: &str) -> Vec<u8> {
        data_encoding::HEXLOWER
            .decode(text.as_bytes())
            .expect("hex")
    }

    /// RFC 7914, section 11: PBKDF2-HMAC-SHA256, P = "passwd", S = "salt", c = 1, dkLen = 64. The master password
    /// hash is this construction with the master key as P and the password as S.
    #[test]
    fn the_master_password_hash_is_pbkdf2_sha256_of_one_iteration() {
        let expected = hex(
            "55ac046e56e3089fec1691c22544b605f94185216dde0465e68b9d57c20dacbc49ca9cccf179b645991664b39d77ef317c71b845b1e30bd509112041d3a19783",
        );
        let hash = password_hash(b"passwd", b"salt");
        assert_eq!(
            STANDARD.decode(hash.as_bytes()).expect("base64"),
            expected[..32]
        );
    }

    /// RFC 7914, section 11: P = "Password", S = "NaCl", c = 80000, dkLen = 64.
    #[test]
    fn pbkdf2_sha256_gives_the_rfc_7914_vector() {
        let expected = hex(
            "4ddcd8f60b98be21830cee5ef22701f9641a4418d04c0414aeff08876b34ab56a1d425a1225833549adb841b51c9b3176a272bdebba1d078478f62b397f33c8d",
        );
        let mut out = [0_u8; 64];
        pbkdf2::pbkdf2_hmac::<Sha256>(b"Password", b"NaCl", 80_000, &mut out);
        assert_eq!(out.as_slice(), expected);
    }

    /// The PBKDF2 master key is that construction with the lower-cased e-mail address as the salt.
    #[test]
    fn the_pbkdf2_master_key_is_salted_with_the_trimmed_lower_cased_email() {
        let key = MasterKey::derive("passwd", " SALT ", Kdf::Pbkdf2 { iterations: 5_000 })
            .expect("derived");
        let mut out = [0_u8; 32];
        pbkdf2::pbkdf2_hmac::<Sha256>(b"passwd", b"salt", 5_000, &mut out);
        assert_eq!(key.bytes(), &out);
    }

    /// RFC 9106, section 5.3: Argon2id, version 0x13, m = 32 KiB, t = 3, p = 4, with its secret and associated data.
    #[test]
    fn argon2id_gives_the_rfc_9106_vector() {
        let expected = hex("0d640df58d78766c08c037a34a8b53c9d01ef0452d75b65eb52520e96b01e659");
        let params = argon2::ParamsBuilder::new()
            .m_cost(32)
            .t_cost(3)
            .p_cost(4)
            .output_len(32)
            .data(argon2::AssociatedData::new(&[4; 12]).expect("data"))
            .build()
            .expect("params");
        let secret = [3_u8; 8];
        let mut out = [0_u8; 32];
        argon2::Argon2::new_with_secret(
            &secret,
            argon2::Algorithm::Argon2id,
            argon2::Version::V0x13,
            params,
        )
        .expect("argon2")
        .hash_password_into(&[1; 32], &[2; 16], &mut out)
        .expect("hashed");
        assert_eq!(out.as_slice(), expected);
    }

    /// The Argon2id master key is salted with the SHA-256 of the lower-cased e-mail address, memory in MiB.
    #[test]
    fn the_argon2id_master_key_is_salted_with_the_sha256_of_the_email() {
        let kdf = Kdf::Argon2id {
            iterations: 2,
            memory_mib: 16,
            parallelism: 1,
        };
        let key = MasterKey::derive("passwd", "User@Example.COM", kdf).expect("derived");
        let params = argon2::Params::new(16 * 1024, 2, 1, Some(32)).expect("params");
        let mut out = [0_u8; 32];
        argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params)
            .hash_password_into(b"passwd", &Sha256::digest(b"user@example.com"), &mut out)
            .expect("hashed");
        assert_eq!(key.bytes(), &out);
    }

    /// RFC 5869, appendix A.1: HKDF-Expand with SHA-256 from the test case's PRK.
    #[test]
    fn hkdf_expand_gives_the_rfc_5869_vector() {
        let prk = hex("077709362c2e32df0ddc3f0dc47bba6390b6c73bb50f9c3122ec844ad7c2b3e5");
        let info = hex("f0f1f2f3f4f5f6f7f8f9");
        let expected = hex(
            "3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865",
        );
        let mut okm = [0_u8; 42];
        hkdf::Hkdf::<Sha256>::from_prk(&prk)
            .expect("prk")
            .expand(&info, &mut okm)
            .expect("expanded");
        assert_eq!(okm.as_slice(), expected);
        let (enc, mac) = stretch(&prk);
        let mut first = [0_u8; 32];
        hkdf::Hkdf::<Sha256>::from_prk(&prk)
            .expect("prk")
            .expand(b"enc", &mut first)
            .expect("expanded");
        assert_eq!(*enc, first);
        assert_ne!(*enc, *mac);
    }

    /// RFC 4231, test case 2: HMAC-SHA256 with the key "Jefe".
    #[test]
    fn hmac_sha256_gives_the_rfc_4231_vector() {
        let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(b"Jefe").expect("key");
        mac.update(b"what do ya want for nothing?");
        assert_eq!(
            mac.finalize().into_bytes().as_slice(),
            hex("5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843")
        );
    }

    /// NIST SP 800-38A, F.2.5 and F.2.6: CBC-AES256, the first block.
    #[test]
    fn aes_256_cbc_gives_the_sp_800_38a_vector() {
        let key = hex("603deb1015ca71be2b73aef0857d77811f352c073b6108d72d9810a30914dff4");
        let iv = hex("000102030405060708090a0b0c0d0e0f");
        let mut block = hex("6bc1bee22e409f96e93d7e117393172a");
        cbc::Encryptor::<Aes256>::new_from_slices(&key, &iv)
            .expect("key")
            .encrypt_padded::<cbc::cipher::block_padding::NoPadding>(&mut block, 16)
            .expect("one block");
        assert_eq!(block, hex("f58c4c04d6e5f1ba779eabfb5f7bfbd6"));
    }

    /// An EncString made by another implementation (the OpenSSL 3.5 command line: `openssl enc -aes-256-cbc` and
    /// `openssl dgst -sha256 -mac HMAC`) from the SP 800-38A key and IV: the plaintext `guacara`, its MAC under the
    /// 32 bytes 0x01.
    #[test]
    fn an_encstring_made_elsewhere_decrypts() {
        let mut bytes = hex("603deb1015ca71be2b73aef0857d77811f352c073b6108d72d9810a30914dff4");
        bytes.extend([1_u8; 32]);
        let key = SymmetricKey::from_bytes(&bytes).expect("a key");
        let text = EncString::parse(OPENSSL_ENCSTRING).expect("parsed");
        assert_eq!(&*text.decrypt_text(&key).expect("decrypted"), "guacara");
    }

    const OPENSSL_ENCSTRING: &str = "2.AAECAwQFBgcICQoLDA0ODw==|szUPe8GWCXq7PLUxogwMcQ==|R/nx4z1Pn64yjIX8CfKo4m7tJO20QQ7or+Bh6yhkAW0=";

    fn encrypt(key: &SymmetricKey, iv: [u8; 16], plain: &[u8]) -> EncString {
        let mut buf = plain.to_vec();
        buf.resize(plain.len() + 16 - plain.len() % 16, 0);
        let data = cbc::Encryptor::<Aes256>::new_from_slices(&*key.enc, &iv)
            .expect("key")
            .encrypt_padded::<Pkcs7>(&mut buf, plain.len())
            .expect("padded")
            .to_vec();
        let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(&*key.mac).expect("key");
        mac.update(&iv);
        mac.update(&data);
        EncString::Aes {
            iv,
            data,
            mac: mac.finalize().into_bytes().into(),
        }
    }

    #[test]
    fn a_changed_ciphertext_fails_its_mac_before_anything_is_decrypted() {
        let key = SymmetricKey::from_bytes(&[7; 64]).expect("a key");
        let good = encrypt(&key, [9; 16], b"a value");
        assert_eq!(
            &*EncString::parse(&good.to_text())
                .expect("parsed")
                .decrypt_text(&key)
                .expect("decrypted"),
            "a value"
        );
        let EncString::Aes { iv, mut data, mac } = good.clone() else {
            unreachable!()
        };
        // A flipped last byte breaks the padding: only a MAC checked first answers `Mac` here.
        let last = data.len() - 1;
        data[last] ^= 0xff;
        assert_eq!(
            EncString::Aes { iv, data, mac }.decrypt(&key).err(),
            Some(CryptoError::Mac)
        );
        let EncString::Aes { iv, data, mut mac } = good else {
            unreachable!()
        };
        mac[0] ^= 1;
        assert_eq!(
            EncString::Aes { iv, data, mac }.decrypt(&key).err(),
            Some(CryptoError::Mac)
        );
    }

    #[test]
    fn another_key_fails_the_mac() {
        let key = SymmetricKey::from_bytes(&[7; 64]).expect("a key");
        let other = SymmetricKey::from_bytes(&[8; 64]).expect("a key");
        assert_eq!(
            encrypt(&key, [1; 16], b"x").decrypt(&other).err(),
            Some(CryptoError::Mac)
        );
    }

    #[test]
    fn what_is_not_an_encstring_of_a_known_type_is_malformed() {
        for text in [
            "",
            "2.",
            "0.AAAA|AAAA",
            "1.AAAA|AAAA|AAAA",
            "2.AAAA|AAAA",
            "2.not base64|x|y",
            "2.AAECAwQFBgcICQoLDA0ODw==|AAAA|AAAA",
            "7.whatever",
        ] {
            assert_eq!(
                EncString::parse(text).err(),
                Some(CryptoError::Malformed),
                "{text:?}"
            );
        }
    }

    #[test]
    fn a_kdf_outside_the_clients_bounds_is_refused() {
        assert!(Kdf::of(0, Some(600_000), None, None).is_ok());
        assert_eq!(Kdf::of(0, Some(1), None, None), Err(CryptoError::Kdf));
        assert_eq!(Kdf::of(0, None, None, None), Err(CryptoError::Kdf));
        assert!(Kdf::of(1, Some(3), Some(64), Some(4)).is_ok());
        assert_eq!(Kdf::of(1, Some(3), Some(1), Some(4)), Err(CryptoError::Kdf));
        assert_eq!(Kdf::of(1, Some(3), None, Some(4)), Err(CryptoError::Kdf));
        assert_eq!(
            Kdf::of(2, Some(3), Some(64), Some(4)),
            Err(CryptoError::Kdf)
        );
    }

    #[test]
    fn no_key_prints() {
        let key = SymmetricKey::from_bytes(&[0x41; 64]).expect("a key");
        assert!(!format!("{key:?}").contains("65"));
        assert!(!format!("{key:?}").contains('A'.to_string().repeat(4).as_str()));
    }
}
