//! What the protocol's bytes travel in: nothing, TLS, or the messages of RSA-AES.

use std::io::{ErrorKind, Read as _, Write as _};

use aes::{Aes128, Aes256};
use coqui_sslcontext::{Look, Trust};
use eax::Eax;
use eax::aead::{AeadInPlace as _, KeyInit as _};
use rustls::ClientConnection;
use rustls::pki_types::{CertificateDer, ServerName};

use super::trust;
use crate::Error;

#[derive(Debug, Default)]
pub(crate) enum Channel {
    #[default]
    Plain,
    Tls(Box<Tls>),
    Aes(Box<Aes>),
}

impl Channel {
    /// Takes in `wire` and adds to `plain` what can be read of it so far. What has to be answered goes into `answer`.
    pub(crate) fn open(
        &mut self,
        wire: &[u8],
        plain: &mut Vec<u8>,
        answer: &mut Vec<u8>,
    ) -> Result<(), Error> {
        match self {
            Self::Plain => plain.extend_from_slice(wire),
            Self::Tls(tls) => tls.open(wire, plain, answer)?,
            Self::Aes(aes) => aes.open(wire, plain)?,
        }
        Ok(())
    }

    /// Adds `plain` to `wire`, sealed.
    pub(crate) fn seal(&mut self, plain: &[u8], wire: &mut Vec<u8>) -> Result<(), Error> {
        match self {
            Self::Plain => wire.extend_from_slice(plain),
            Self::Tls(tls) => tls.seal(plain, wire)?,
            Self::Aes(aes) => aes.seal(plain, wire)?,
        }
        Ok(())
    }

    /// Adds to `wire` what tells the other side that nothing more follows.
    pub(crate) fn close(&mut self, wire: &mut Vec<u8>) {
        if let Self::Tls(tls) = self {
            tls.connection.send_close_notify();
            // A connection that failed has nothing left to say.
            let _ = tls.flush(wire);
        }
    }

    /// Whether the other side cannot be overheard here.
    pub(crate) fn is_encrypted(&self) -> bool {
        !matches!(self, Self::Plain)
    }
}

/// A TLS connection as its client.
#[derive(Debug)]
pub(crate) struct Tls {
    connection: ClientConnection,
    look: Look,
}

impl Tls {
    /// Starts a connection, whose first message goes into `wire`.
    pub(crate) fn new(server_name: &str, trust: &Trust, wire: &mut Vec<u8>) -> Result<Self, Error> {
        let (config, look) = trust::config(trust)?;
        let name = ServerName::try_from(server_name.to_owned()).map_err(|_| {
            Error::Tls("the server's name is not one a certificate can have".into())
        })?;
        let connection = ClientConnection::new(config, name).map_err(failed)?;
        let mut tls = Self { connection, look };
        tls.flush(wire)?;
        Ok(tls)
    }

    pub(crate) fn is_ready(&self) -> bool {
        !self.connection.is_handshaking()
    }

    /// The certificates the server showed, its own first, and what is wrong with them.
    pub(crate) fn certificates(&self) -> (Vec<CertificateDer<'static>>, Option<String>) {
        let certificates = self.connection.peer_certificates().unwrap_or_default();
        let problem = self.look.shown().and_then(|shown| shown.problem);
        (
            certificates.to_vec(),
            problem.map(|problem| problem.to_string()),
        )
    }

    fn open(
        &mut self,
        mut wire: &[u8],
        plain: &mut Vec<u8>,
        answer: &mut Vec<u8>,
    ) -> Result<(), Error> {
        while !wire.is_empty() {
            // It takes one record at a time, and nothing more once the other side has closed.
            if self.connection.read_tls(&mut wire).map_err(failed)? == 0 {
                break;
            }
            let state = self.connection.process_new_packets();
            // An alert for the other side is worth sending even where this side gives up.
            self.flush(answer)?;
            state.map_err(failed)?;
            match self.connection.reader().read_to_end(plain) {
                Err(error) if error.kind() != ErrorKind::WouldBlock => return Err(failed(error)),
                _ => {}
            }
        }
        Ok(())
    }

    fn seal(&mut self, mut plain: &[u8], wire: &mut Vec<u8>) -> Result<(), Error> {
        while !plain.is_empty() {
            let taken = self.connection.writer().write(plain).map_err(failed)?;
            self.flush(wire)?;
            plain = &plain[taken..];
        }
        Ok(())
    }

    fn flush(&mut self, wire: &mut Vec<u8>) -> Result<(), Error> {
        while self.connection.wants_write() {
            self.connection.write_tls(wire).map_err(failed)?;
        }
        Ok(())
    }
}

fn failed(error: impl core::fmt::Display) -> Error {
    Error::Tls(error.to_string())
}

/// The bytes of a tag, and of a nonce.
const TAG: usize = 16;
/// The most bytes put into one message. Some servers take no more.
const LARGEST_SENT: usize = 8192;

enum Cipher {
    Aes128(Eax<Aes128>),
    Aes256(Eax<Aes256>),
}

/// One direction: its key, and how many messages it has had.
struct Direction {
    cipher: Cipher,
    count: u128,
}

impl core::fmt::Debug for Direction {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Direction").finish_non_exhaustive()
    }
}

impl Direction {
    /// A key of 16 or 32 bytes.
    fn new(key: &[u8]) -> Result<Self, Error> {
        let wrong = |_| Error::Malformed("an AES key of the wrong size");
        let cipher = if key.len() == 16 {
            Cipher::Aes128(Eax::new_from_slice(key).map_err(wrong)?)
        } else {
            Cipher::Aes256(Eax::new_from_slice(key).map_err(wrong)?)
        };
        Ok(Self { cipher, count: 0 })
    }

    /// The nonce of the next message: its number, with the lowest byte first.
    fn nonce(&mut self) -> [u8; TAG] {
        let nonce = self.count.to_le_bytes();
        self.count += 1;
        nonce
    }
}

/// Messages of up to 64 KiB, each with its length in front and a tag behind.
#[derive(Debug)]
pub(crate) struct Aes {
    read: Direction,
    write: Direction,
    /// The beginning of a message that has not all arrived.
    arrived: Vec<u8>,
}

impl Aes {
    pub(crate) fn new(read_key: &[u8], write_key: &[u8]) -> Result<Self, Error> {
        Ok(Self {
            read: Direction::new(read_key)?,
            write: Direction::new(write_key)?,
            arrived: Vec::new(),
        })
    }

    fn open(&mut self, wire: &[u8], plain: &mut Vec<u8>) -> Result<(), Error> {
        self.arrived.extend_from_slice(wire);
        let mut rest = self.arrived.as_slice();
        while let Some((&length, after)) = rest.split_first_chunk::<2>() {
            let size = usize::from(u16::from_be_bytes(length));
            let Some((data, after)) = after.split_at_checked(size) else {
                break;
            };
            let Some((tag, after)) = after.split_first_chunk::<TAG>() else {
                break;
            };
            let start = plain.len();
            plain.extend_from_slice(data);
            let nonce = self.read.nonce();
            let into = &mut plain[start..];
            match &self.read.cipher {
                Cipher::Aes128(cipher) => {
                    cipher.decrypt_in_place_detached(&nonce.into(), &length, into, tag.into())
                }
                Cipher::Aes256(cipher) => {
                    cipher.decrypt_in_place_detached(&nonce.into(), &length, into, tag.into())
                }
            }
            .map_err(|_| Error::Malformed("an encrypted message that was altered"))?;
            rest = after;
        }
        let read = self.arrived.len() - rest.len();
        self.arrived.drain(..read);
        Ok(())
    }

    fn seal(&mut self, plain: &[u8], wire: &mut Vec<u8>) -> Result<(), Error> {
        for data in plain.chunks(LARGEST_SENT) {
            let length = (data.len() as u16).to_be_bytes();
            wire.extend(length);
            let start = wire.len();
            wire.extend_from_slice(data);
            let nonce = self.write.nonce();
            let into = &mut wire[start..];
            let tag = match &self.write.cipher {
                Cipher::Aes128(cipher) => {
                    cipher.encrypt_in_place_detached(&nonce.into(), &length, into)
                }
                Cipher::Aes256(cipher) => {
                    cipher.encrypt_in_place_detached(&nonce.into(), &length, into)
                }
            }
            .map_err(|_| Error::Malformed("a message that cannot be encrypted"))?;
            wire.extend_from_slice(&tag);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair(size: usize) -> (Aes, Aes) {
        let (one, two) = (vec![1; size], vec![2; size]);
        (Aes::new(&one, &two).unwrap(), Aes::new(&two, &one).unwrap())
    }

    #[test]
    fn messages_arrive_however_they_are_cut() {
        for size in [16, 32] {
            let (mut left, mut right) = pair(size);
            let long: Vec<u8> = (0..20_000).map(|n| n as u8).collect();
            let mut wire = Vec::new();
            for _ in 0..300 {
                left.seal(b"short", &mut wire).unwrap();
            }
            left.seal(&long, &mut wire).unwrap();
            assert_eq!(wire.len(), 300 * (5 + 18) + 20_000 + 3 * 18);
            let mut plain = Vec::new();
            for piece in wire.chunks(777) {
                right.open(piece, &mut plain).unwrap();
            }
            assert_eq!(plain, [b"short".repeat(300), long].concat());
        }
    }

    #[test]
    fn an_altered_message_is_refused() {
        for place in [0, 2, 10] {
            let (mut left, mut right) = pair(32);
            let mut wire = Vec::new();
            left.seal(&[0; 300], &mut wire).unwrap();
            wire[place] ^= 1;
            wire.extend([0; 300]);
            assert!(right.open(&wire, &mut Vec::new()).is_err());
        }
    }
}
