//! RSA-AES, security types 5, 6, 129 and 130: both sides show an RSA key and send each other a random number under it, from
//! which the AES keys are made.
//!
//! The server proves only that it holds the key it showed. Whether that is the right key is for the program to say.

use rand::RngCore as _;
use rand::rngs::OsRng;
use rsa::traits::PublicKeyParts as _;
use rsa::{BigUint, Pkcs1v15Encrypt, RsaPrivateKey, RsaPublicKey};
use sha1::Sha1;
use sha2::{Digest, Sha256};

use super::channel::Aes;
use super::fixed;
use crate::Error;
use crate::wire::{Reader, Stop};

/// The sizes of a server's key that are taken, in bits. Weaker ones protect nothing, longer ones keep this side busy.
const KEY_BITS: core::ops::RangeInclusive<u32> = 1024..=8192;
/// The longest key made here. Making one takes time that grows quickly with its size.
const LONGEST_OWN: u32 = 4096;

/// Which of the four it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Variant {
    /// Whether keys have 256 bits, and hashes are SHA-256. Otherwise 128 and SHA-1.
    pub(super) long: bool,
    /// Whether everything after the login is encrypted as well.
    pub(super) whole: bool,
}

impl Variant {
    fn random_size(self) -> usize {
        if self.long { 32 } else { 16 }
    }

    pub(super) fn hash_size(self) -> usize {
        if self.long { 32 } else { 20 }
    }

    fn hash(self, first: &[u8], second: &[u8]) -> Vec<u8> {
        if self.long {
            Sha256::new()
                .chain_update(first)
                .chain_update(second)
                .finalize()
                .to_vec()
        } else {
            Sha1::new()
                .chain_update(first)
                .chain_update(second)
                .finalize()
                .to_vec()
        }
    }

    /// The channel of the side that has made the random number `ours`.
    fn channel(self, ours: &[u8], theirs: &[u8]) -> Result<Aes, Error> {
        let key = |first, second| {
            let mut key = self.hash(first, second);
            key.truncate(self.random_size());
            key
        };
        Aes::new(&key(ours, theirs), &key(theirs, ours))
    }
}

/// A public key as it is sent: its size, its modulus and its exponent.
#[derive(Debug)]
struct Public {
    key: RsaPublicKey,
    bytes: Vec<u8>,
}

impl Public {
    fn new(key: RsaPublicKey, bits: u32) -> Self {
        let size = bits.div_ceil(8) as usize;
        let numbers = [fixed(key.n(), size), fixed(key.e(), size)].concat();
        Self {
            key,
            bytes: [&bits.to_be_bytes()[..], &numbers].concat(),
        }
    }

    fn read(input: &mut Reader<'_>) -> Result<Self, Stop> {
        let bits = input.u32()?;
        if !KEY_BITS.contains(&bits) {
            return Err(Error::Malformed("an RSA key too short or too long").into());
        }
        let size = bits.div_ceil(8) as usize;
        let modulus = BigUint::from_bytes_be(input.bytes(size)?);
        let exponent = BigUint::from_bytes_be(input.bytes(size)?);
        let key = RsaPublicKey::new_with_max_size(modulus, exponent, *KEY_BITS.end() as usize)
            .map_err(|_| Error::Malformed("an RSA key that is none"))?;
        Ok(Self::new(key, bits))
    }

    fn encrypt(&self, data: &[u8]) -> Result<Vec<u8>, Error> {
        let sealed = self
            .key
            .encrypt(&mut OsRng, Pkcs1v15Encrypt, data)
            .map_err(|_| Error::Malformed("an RSA key that does not work"))?;
        let size = sealed.len() as u16;
        Ok([&size.to_be_bytes()[..], &sealed].concat())
    }
}

/// The server's key, before anything has been sent for it.
#[derive(Debug)]
pub(super) struct Offer {
    variant: Variant,
    server: Public,
}

impl Offer {
    pub(super) fn read(variant: Variant, input: &mut Reader<'_>) -> Result<Self, Stop> {
        Ok(Self {
            variant,
            server: Public::read(input)?,
        })
    }

    /// The key as it was sent.
    pub(super) fn key(&self) -> &[u8] {
        &self.server.bytes
    }

    /// Goes on with this key: sends one of this side and a random number.
    pub(super) fn accept(self, out: &mut Vec<u8>) -> Result<Exchange, Error> {
        let bits = (self.server.key.n().bits() as u32)
            .next_multiple_of(8)
            .clamp(*KEY_BITS.start(), LONGEST_OWN);
        let private = RsaPrivateKey::new(&mut OsRng, bits as usize)
            .map_err(|_| Error::Malformed("no RSA key could be made"))?;
        let client = Public::new(RsaPublicKey::from(&private), bits);
        let mut random = vec![0; self.variant.random_size()];
        OsRng.fill_bytes(&mut random);
        out.extend_from_slice(&client.bytes);
        out.extend(self.server.encrypt(&random)?);
        Ok(Exchange {
            variant: self.variant,
            server: self.server.bytes,
            client: client.bytes,
            private,
            random,
        })
    }
}

/// Between the two random numbers.
#[derive(Debug)]
pub(super) struct Exchange {
    variant: Variant,
    server: Vec<u8>,
    client: Vec<u8>,
    private: RsaPrivateKey,
    random: Vec<u8>,
}

/// What both sides know once they have each other's random number.
#[derive(Debug)]
pub(super) struct Agreed {
    pub(super) variant: Variant,
    pub(super) channel: Aes,
    /// What the server is to be sent first, to prove that it was meant.
    pub(super) ours: Vec<u8>,
    /// What it has to answer.
    pub(super) theirs: Vec<u8>,
}

impl Exchange {
    /// Reads the server's random number.
    pub(super) fn read(&self, input: &mut Reader<'_>) -> Result<Agreed, Stop> {
        let size = usize::from(input.u16()?);
        let sealed = input.bytes(size)?;
        let random = self
            .private
            .decrypt(Pkcs1v15Encrypt, sealed)
            .ok()
            .filter(|random| random.len() == self.variant.random_size())
            .ok_or(Error::Malformed("a random number for another key"))?;
        Ok(Agreed {
            variant: self.variant,
            channel: self.variant.channel(&self.random, &random)?,
            ours: self.variant.hash(&self.client, &self.server),
            theirs: self.variant.hash(&self.server, &self.client),
        })
    }
}

/// The first eight bytes of the SHA-1 of a key, as other clients show them.
pub(super) fn fingerprint(key: &[u8]) -> String {
    let digest = Sha1::digest(key);
    let pairs: Vec<String> = digest[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    pairs.join("-")
}

/// The other side, for the tests of the login.
#[cfg(test)]
pub(super) mod server {
    use super::*;

    #[derive(Debug)]
    pub(crate) struct Server {
        variant: Variant,
        private: RsaPrivateKey,
        public: Vec<u8>,
    }

    impl Server {
        /// A server whose key goes into `out`.
        pub(crate) fn new(variant: Variant, out: &mut Vec<u8>) -> Self {
            let private = RsaPrivateKey::new(&mut OsRng, 1024).unwrap();
            let public = Public::new(RsaPublicKey::from(&private), 1024).bytes;
            out.extend_from_slice(&public);
            Self {
                variant,
                private,
                public,
            }
        }

        /// Reads the client's key and random number. Answers the channel, and the hashes to expect and to send.
        pub(crate) fn agree(
            &self,
            input: &mut Reader<'_>,
            out: &mut Vec<u8>,
        ) -> (Aes, Vec<u8>, Vec<u8>) {
            let client = Public::read(input).unwrap();
            let size = usize::from(input.u16().unwrap());
            let theirs = self
                .private
                .decrypt(Pkcs1v15Encrypt, input.bytes(size).unwrap())
                .unwrap();
            let ours = vec![7; self.variant.random_size()];
            out.extend(client.encrypt(&ours).unwrap());
            (
                self.variant.channel(&ours, &theirs).unwrap(),
                self.variant.hash(&client.bytes, &self.public),
                self.variant.hash(&self.public, &client.bytes),
            )
        }
    }
}
