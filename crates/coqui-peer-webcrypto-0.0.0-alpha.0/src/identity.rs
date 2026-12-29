use alloc::sync::Arc;
use core::fmt;

use coqui_peer::storage::{Access, Storage, read_or_create};
use coqui_peer::{KeyMaterial, PeerId, Random};
use data_encoding::BASE64;
use p256::ecdsa::SigningKey;
use p256::pkcs8::{DecodePrivateKey, EncodePrivateKey};
use zeroize::Zeroizing;

use crate::error::Error;
use crate::handshake::METHOD;
use crate::message::{SPKI_LEN, Spki};

const PEM_BEGIN: &str = "-----BEGIN PRIVATE KEY-----";
const PEM_END: &str = "-----END PRIVATE KEY-----";
const PEM_LINE: usize = 64;
/// The label a [`KeyMaterial`] of this method carries, what standard tools read an SPKI under.
const KEY_LABEL: &str = "PUBLIC KEY";
/// Drawing an invalid scalar has a chance near 2^-32, so a source that keeps doing it is broken.
const DRAWS: usize = 8;

struct Inner {
    signing: SigningKey,
    spki: Spki,
}

/// A peer's long-term P-256 key. Cloning shares one copy of the private key, which is zeroed
/// when the last clone is dropped.
#[derive(Clone)]
pub struct Identity(Arc<Inner>);

/// A secret scalar drawn from `random`.
pub(crate) fn draw_scalar<T>(
    random: &Random,
    parse: impl Fn(&[u8]) -> Option<T>,
) -> Result<T, Error> {
    let mut bytes = Zeroizing::new([0u8; 32]);
    for _ in 0..DRAWS {
        random.fill(&mut *bytes).map_err(|_| Error::Random)?;
        if let Some(value) = parse(&*bytes) {
            return Ok(value);
        }
    }
    Err(Error::Random)
}

impl Identity {
    fn from_signing(signing: SigningKey) -> Self {
        let spki = Spki::of(signing.verifying_key());
        Self(Arc::new(Inner { signing, spki }))
    }

    /// A new key from the operating system's generator.
    ///
    /// # Errors
    ///
    /// [`Error::Random`] when the generator fails.
    pub fn generate() -> Result<Self, Error> {
        Self::generate_with(&crate::random())
    }

    /// A new key from `random`, which must be cryptographically secure.
    ///
    /// # Errors
    ///
    /// [`Error::Random`] when the source fails.
    pub fn generate_with(random: &Random) -> Result<Self, Error> {
        draw_scalar(random, |bytes| SigningKey::from_slice(bytes).ok()).map(Self::from_signing)
    }

    /// The key in a PKCS#8 DER document.
    ///
    /// # Errors
    ///
    /// [`Error::Key`] when it is not a P-256 private key.
    pub fn from_pkcs8_der(der: &[u8]) -> Result<Self, Error> {
        SigningKey::from_pkcs8_der(der)
            .map(Self::from_signing)
            .map_err(|_| Error::Key)
    }

    /// The key in PKCS#8 PEM text (`-----BEGIN PRIVATE KEY-----`), as `openssl genpkey` writes it.
    ///
    /// # Errors
    ///
    /// [`Error::Key`] when it is not a P-256 private key.
    pub fn from_pkcs8_pem(text: &str) -> Result<Self, Error> {
        let mut lines = text.lines().map(str::trim);
        if !lines.by_ref().any(|line| line == PEM_BEGIN) {
            return Err(Error::Key);
        }
        // Sized up front: a buffer that grew would leave copies of the key in what it freed.
        let mut body = Zeroizing::new(Vec::with_capacity(text.len()));
        let mut ended = false;
        for line in lines {
            if line == PEM_END {
                ended = true;
                break;
            }
            body.extend_from_slice(line.as_bytes());
        }
        if !ended {
            return Err(Error::Key);
        }
        let length = BASE64.decode_len(body.len()).map_err(|_| Error::Key)?;
        let mut der = Zeroizing::new(vec![0u8; length]);
        let written = BASE64.decode_mut(&body, &mut der).map_err(|_| Error::Key)?;
        Self::from_pkcs8_der(&der[..written])
    }

    /// The key as PKCS#8 PEM text, zeroed when dropped.
    ///
    /// # Errors
    ///
    /// [`Error::Key`] when it cannot be encoded.
    pub fn to_pkcs8_pem(&self) -> Result<Zeroizing<String>, Error> {
        let der = self.0.signing.to_pkcs8_der().map_err(|_| Error::Key)?;
        let mut body = Zeroizing::new(vec![0u8; BASE64.encode_len(der.as_bytes().len())]);
        BASE64.encode_mut(der.as_bytes(), &mut body);
        let lines = body.len().div_ceil(PEM_LINE);
        let mut pem = Zeroizing::new(String::with_capacity(
            PEM_BEGIN.len() + PEM_END.len() + body.len() + lines + 2,
        ));
        pem.push_str(PEM_BEGIN);
        pem.push('\n');
        for line in body.chunks(PEM_LINE) {
            pem.push_str(core::str::from_utf8(line).map_err(|_| Error::Key)?);
            pem.push('\n');
        }
        pem.push_str(PEM_END);
        pem.push('\n');
        Ok(pem)
    }

    /// The key a record of a storage holds.
    fn from_record(record: &[u8]) -> Result<Self, Error> {
        let text = core::str::from_utf8(record).map_err(|_| Error::Key)?;
        Self::from_pkcs8_pem(text)
    }

    /// The key in the record `name` of `storage`, or `None` when there is none. It never makes one.
    ///
    /// # Errors
    ///
    /// [`Error::Io`] with the storage's own error, unchanged; [`Error::Key`] when the record is not
    /// such a key.
    pub fn read<S: Storage + ?Sized>(storage: &S, name: &str) -> Result<Option<Self>, Error> {
        match storage.read(name)? {
            Some(record) => Self::from_record(&record).map(Some),
            None => Ok(None),
        }
    }

    /// Writes the key to a new record `name` of `storage`, for its owner alone
    /// ([`Access::OwnerOnly`]), and returns `true`. When a record is there it returns `false` and
    /// changes nothing: it never replaces one.
    ///
    /// # Errors
    ///
    /// [`Error::Io`] with the storage's own error, unchanged; [`Error::Key`] as
    /// [`to_pkcs8_pem`](Identity::to_pkcs8_pem).
    pub fn create<S: Storage + ?Sized>(&self, storage: &S, name: &str) -> Result<bool, Error> {
        let pem = self.to_pkcs8_pem()?;
        Ok(storage.create(name, pem.as_bytes(), Access::OwnerOnly)?)
    }

    /// The key in the record `name` of `storage`, generating and writing one when there is none. Of
    /// concurrent callers one creates the record, and all return its key.
    ///
    /// # Errors
    ///
    /// As [`read`](Identity::read), [`generate`](Identity::generate) and
    /// [`create`](Identity::create).
    pub fn open_or_create<S: Storage + ?Sized>(storage: &S, name: &str) -> Result<Self, Error> {
        let record = read_or_create(storage, name, Access::OwnerOnly, || {
            let mut pem = Self::generate()?.to_pkcs8_pem()?;
            // The text's own buffer, so no copy of it is left behind.
            Ok::<_, Error>(Zeroizing::new(core::mem::take(&mut *pem).into_bytes()))
        })?;
        Self::from_record(&record)
    }

    /// This peer's id: the SHA-256 of [`spki_der`](Identity::spki_der).
    #[must_use]
    pub fn peer_id(&self) -> PeerId {
        PeerId::of(&self.0.spki.der)
    }

    /// The public key, as SubjectPublicKeyInfo DER: always 91 bytes, with an uncompressed point.
    #[must_use]
    pub fn spki_der(&self) -> &[u8; SPKI_LEN] {
        &self.0.spki.der
    }

    /// The public key as a trust store holds it: method `webcrypto`, label `PUBLIC KEY`.
    #[must_use]
    pub fn key_material(&self) -> KeyMaterial {
        key_material(&self.0.spki.der)
    }

    pub(crate) fn signing(&self) -> &SigningKey {
        &self.0.signing
    }

    pub(crate) fn spki(&self) -> &Spki {
        &self.0.spki
    }
}

/// The trust store's form of a proven key.
pub(crate) fn key_material(der: &[u8; SPKI_LEN]) -> KeyMaterial {
    KeyMaterial {
        method: METHOD.to_owned(),
        label: KEY_LABEL.to_owned(),
        bytes: der.to_vec(),
    }
}

impl fmt::Debug for Identity {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("Identity")
            .field(&self.peer_id())
            .finish()
    }
}
