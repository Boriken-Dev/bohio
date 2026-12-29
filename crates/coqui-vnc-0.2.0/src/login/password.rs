//! The logins that send a password over a wire anyone may read: VNC's own, Diffie-Hellman and MS-Logon II.

use aes::Aes128;
use aes::cipher::{BlockEncrypt as _, KeyInit as _};
use des::Des;
use md5::{Digest as _, Md5};
use rand::RngCore as _;
use rand::rngs::OsRng;
use rsa::BigUint;

use super::{Credentials, fixed};
use crate::Error;
use crate::wire::{Reader, Stop};

/// The sizes of a Diffie-Hellman modulus that are taken, in bytes. The server chooses it, and the whole protection.
const MODULUS: core::ops::RangeInclusive<u16> = 128..=1024;

/// DES with the bits of each key byte in the order VNC has them, which is not that of DES.
fn des(key: [u8; 8]) -> Des {
    Des::new(&key.map(u8::reverse_bits).into())
}

/// The answer to VNC's challenge: the challenge, encrypted with the first eight bytes of the password.
pub(super) fn answer(challenge: [u8; 16], password: &str) -> [u8; 16] {
    // Servers know only bytes. Letters of Latin-1 are most likely meant as such.
    let latin: Option<Vec<u8>> = password.chars().map(|c| u8::try_from(c).ok()).collect();
    let password = latin.unwrap_or_else(|| password.as_bytes().to_vec());
    let mut key = [0; 8];
    for (key, byte) in key.iter_mut().zip(password) {
        *key = byte;
    }
    let cipher = des(key);
    let mut answer = challenge;
    for block in answer.as_chunks_mut::<8>().0 {
        cipher.encrypt_block(block.into());
    }
    answer
}

/// A Diffie-Hellman exchange as the server began it.
#[derive(Debug)]
pub(super) struct Group {
    generator: BigUint,
    modulus: BigUint,
    server: BigUint,
    /// The bytes each number takes.
    size: usize,
}

impl Group {
    /// The numbers of security type 30, whose size the server chooses.
    pub(super) fn read(input: &mut Reader<'_>) -> Result<Self, Stop> {
        let generator = BigUint::from(input.u16()?);
        let size = input.u16()?;
        if !MODULUS.contains(&size) {
            return Err(Error::Malformed("a Diffie-Hellman key too short or too long").into());
        }
        Self::numbers(generator, input, size.into())
    }

    /// The numbers of MS-Logon II, which are all of 64 bits.
    pub(super) fn read_short(input: &mut Reader<'_>) -> Result<Self, Stop> {
        let generator = BigUint::from_bytes_be(input.bytes(8)?);
        Self::numbers(generator, input, 8)
    }

    fn numbers(generator: BigUint, input: &mut Reader<'_>, size: usize) -> Result<Self, Stop> {
        let modulus = BigUint::from_bytes_be(input.bytes(size)?);
        let server = BigUint::from_bytes_be(input.bytes(size)?);
        if modulus <= BigUint::from(1_u8) {
            return Err(Error::Malformed("a Diffie-Hellman modulus of nothing").into());
        }
        Ok(Self {
            generator,
            modulus,
            server,
            size,
        })
    }

    /// The secret both sides share, and what tells the server how to get it.
    fn secret(&self) -> (Vec<u8>, Vec<u8>) {
        let mut own = vec![0; self.size];
        OsRng.fill_bytes(&mut own);
        let own = BigUint::from_bytes_be(&own);
        let shared = self.server.modpow(&own, &self.modulus);
        let public = self.generator.modpow(&own, &self.modulus);
        (fixed(&shared, self.size), fixed(&public, self.size))
    }

    /// The login of security type 30.
    pub(super) fn login(&self, who: &Credentials, out: &mut Vec<u8>) -> Result<(), Error> {
        let (shared, public) = self.secret();
        let mut fields = [field(&who.username, 64)?, field(&who.password, 64)?].concat();
        let cipher = Aes128::new(&Md5::digest(shared));
        for block in fields.as_chunks_mut::<16>().0 {
            cipher.encrypt_block(block.into());
        }
        out.extend(fields);
        out.extend(public);
        Ok(())
    }

    /// The login of MS-Logon II.
    pub(super) fn short_login(&self, who: &Credentials, out: &mut Vec<u8>) -> Result<(), Error> {
        let (shared, public) = self.secret();
        out.extend(public);
        let mut key = [0; 8];
        key.copy_from_slice(&shared[..8]);
        for (value, size) in [(&who.username, 256), (&who.password, 64)] {
            let mut field = field(value, size)?;
            chain(&mut field, key);
            out.extend(field);
        }
        Ok(())
    }
}

/// Encrypts with DES, each block mixed with the one before it and the first with the key.
fn chain(field: &mut [u8], key: [u8; 8]) {
    let cipher = des(key);
    let mut before = key;
    for block in field.as_chunks_mut::<8>().0 {
        for (byte, before) in block.iter_mut().zip(before) {
            *byte ^= before;
        }
        cipher.encrypt_block(block.into());
        before = *block;
    }
}

/// A text that ends with a zero, followed by random bytes up to `size`.
fn field(value: &str, size: usize) -> Result<Vec<u8>, Error> {
    if value.len() >= size {
        return Err(Error::TooLarge {
            what: "the user name or the password",
            size: value.len() as u64,
        });
    }
    let mut field = vec![0; size];
    OsRng.fill_bytes(&mut field);
    field[..value.len()].copy_from_slice(value.as_bytes());
    field[value.len()] = 0;
    Ok(field)
}

#[cfg(test)]
mod tests {
    use aes::cipher::BlockDecrypt as _;

    use super::*;

    fn who() -> Credentials {
        Credentials::new("somebody", "a long password")
    }

    fn text(field: &[u8]) -> &str {
        let end = field.iter().position(|byte| *byte == 0).unwrap();
        core::str::from_utf8(&field[..end]).unwrap()
    }

    #[test]
    fn a_challenge_is_answered_with_the_first_eight_bytes() {
        let challenge: [u8; 16] = core::array::from_fn(|n| n as u8);
        // The bytes of "password", each with its bits reversed.
        let key = 0x0e86_cece_eef6_4e26_u64.to_be_bytes();
        let reference = Des::new(&key.into());
        let mut expected = challenge;
        for block in expected.as_chunks_mut::<8>().0 {
            reference.encrypt_block(block.into());
        }
        assert_eq!(answer(challenge, "password"), expected);
        assert_eq!(answer(challenge, "password and more"), expected);
        assert_ne!(answer(challenge, "Password"), expected);
        assert_ne!(answer(challenge, "ñ"), answer(challenge, "Ã±"));
    }

    #[test]
    fn the_server_reads_a_diffie_hellman_login() {
        // Any odd number does for the arithmetic; nothing here depends on it being prime.
        let modulus = (BigUint::from(1_u8) << 1024) - BigUint::from(105_u8);
        let own = BigUint::from(0x1234_5678_9abc_def0_u64);
        let generator = BigUint::from(5_u8);
        let public = generator.modpow(&own, &modulus);
        let offer = [
            &[0, 5, 0, 128][..],
            &fixed(&modulus, 128),
            &fixed(&public, 128),
        ]
        .concat();
        let group = Group::read(&mut Reader::new(&offer)).unwrap();
        let mut out = Vec::new();
        group.login(&who(), &mut out).unwrap();

        let (mut fields, client) = (out[..128].to_vec(), &out[128..]);
        let shared = BigUint::from_bytes_be(client).modpow(&own, &modulus);
        let cipher = Aes128::new(&Md5::digest(fixed(&shared, 128)));
        for block in fields.as_chunks_mut::<16>().0 {
            cipher.decrypt_block(block.into());
        }
        assert_eq!(text(&fields[..64]), "somebody");
        assert_eq!(text(&fields[64..]), "a long password");
    }

    #[test]
    fn the_server_reads_an_ms_logon() {
        let modulus = BigUint::from(0xffff_ffff_ffff_ffc5_u64);
        let own = BigUint::from(0x0fed_cba9_8765_4321_u64);
        let public = BigUint::from(3_u8).modpow(&own, &modulus);
        let offer = [
            fixed(&BigUint::from(3_u8), 8),
            fixed(&modulus, 8),
            fixed(&public, 8),
        ];
        let group = Group::read_short(&mut Reader::new(&offer.concat())).unwrap();
        let mut out = Vec::new();
        group.short_login(&who(), &mut out).unwrap();
        assert_eq!(out.len(), 8 + 256 + 64);

        let shared = BigUint::from_bytes_be(&out[..8]).modpow(&own, &modulus);
        let key: [u8; 8] = fixed(&shared, 8).try_into().unwrap();
        let cipher = des(key);
        for (range, expected) in [(8..264, "somebody"), (264..328, "a long password")] {
            let mut before = key;
            let mut field = out[range].to_vec();
            for block in field.as_chunks_mut::<8>().0 {
                let sealed = *block;
                cipher.decrypt_block(block.into());
                for (byte, before) in block.iter_mut().zip(before) {
                    *byte ^= before;
                }
                before = sealed;
            }
            assert_eq!(text(&field), expected);
        }
    }

    #[test]
    fn what_does_not_fit_is_told() {
        assert!(field(&"x".repeat(63), 64).is_ok());
        assert!(matches!(
            field(&"x".repeat(64), 64),
            Err(Error::TooLarge { size: 64, .. })
        ));
        for offer in [[0, 2, 0, 8].as_slice(), &[0, 2, 0xff, 0xff]] {
            assert!(matches!(
                Group::read(&mut Reader::new(offer)),
                Err(Stop::Failed(_))
            ));
        }
        assert!(Group::read_short(&mut Reader::new(&[0; 24])).is_err());
    }
}
