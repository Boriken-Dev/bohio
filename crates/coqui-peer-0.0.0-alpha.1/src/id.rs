use core::fmt;
use core::str::FromStr;

use data_encoding::{BASE32_NOPAD, HEXLOWER, HEXLOWER_PERMISSIVE};
use sha2::{Digest as _, Sha256, Sha384, Sha512};
use subtle::ConstantTimeEq;

use crate::error::Error;

/// The algorithm a [`PeerId`] is made with: the `<alg>` of its `<alg>:<hash>` text.
///
/// [`Sha256`](Digest::Sha256) is the id of a peer by default. The others exist so a pin written
/// elsewhere can be read; whether a method accepts them is its own allow-list (a list of
/// `Digest` values). [`Digest::DEFAULT_ALLOWED`] is the set [`PeerId`]'s `FromStr` reads, and
/// [`PeerId::parse_allowing`] reads another set, so MD5 is read only where a caller lists it.
/// Methods whose keys are named by another algorithm add variants here, which is why the enum
/// is non-exhaustive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, coqui_builder::Leaf)]
#[map(rename_all = "lowercase")]
#[non_exhaustive]
pub enum Digest {
    /// SHA-256, 32 bytes. The default and the only digest of an identity.
    Sha256,
    /// SHA-384, 48 bytes.
    Sha384,
    /// SHA-512, 64 bytes.
    Sha512,
    /// SHA-1, 20 bytes. Legacy interoperability only.
    Sha1,
    /// MD5, 16 bytes. Names a fingerprint another tool prints; not in
    /// [`DEFAULT_ALLOWED`](Digest::DEFAULT_ALLOWED), so it is read or pinned only where a caller lists it.
    Md5,
}

impl Digest {
    /// The digests [`PeerId`]'s `FromStr` reads: every one but [`Md5`](Digest::Md5).
    pub const DEFAULT_ALLOWED: [Digest; 4] = [Self::Sha256, Self::Sha384, Self::Sha512, Self::Sha1];

    /// The lowercase name used in text: `sha256`, `sha384`, `sha512`, `sha1`, `md5`.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Sha256 => "sha256",
            Self::Sha384 => "sha384",
            Self::Sha512 => "sha512",
            Self::Sha1 => "sha1",
            Self::Md5 => "md5",
        }
    }

    /// The digest length in bytes.
    pub const fn size(self) -> usize {
        match self {
            Self::Sha256 => 32,
            Self::Sha384 => 48,
            Self::Sha512 => 64,
            Self::Sha1 => 20,
            Self::Md5 => 16,
        }
    }

    /// The id of `data` under this algorithm: what a method hashes is its public key, or the
    /// encoding of its certificate.
    pub fn of(self, data: &[u8]) -> PeerId {
        let mut bytes = [0u8; 64];
        let out = &mut bytes[..self.size()];
        match self {
            Self::Sha256 => out.copy_from_slice(&Sha256::digest(data)),
            Self::Sha384 => out.copy_from_slice(&Sha384::digest(data)),
            Self::Sha512 => out.copy_from_slice(&Sha512::digest(data)),
            Self::Sha1 => out.copy_from_slice(&sha1::Sha1::digest(data)),
            Self::Md5 => out.copy_from_slice(&md5::Md5::digest(data)),
        }
        PeerId {
            digest: self,
            bytes,
        }
    }

    fn of_length(len: usize) -> Option<Self> {
        [
            Self::Sha256,
            Self::Sha384,
            Self::Sha512,
            Self::Sha1,
            Self::Md5,
        ]
        .into_iter()
        .find(|digest| digest.size() == len)
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for Digest {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.name())
    }
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for Digest {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = <alloc::borrow::Cow<'de, str>>::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for PeerId {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for PeerId {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = <alloc::borrow::Cow<'de, str>>::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

impl fmt::Display for Digest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.name())
    }
}

impl FromStr for Digest {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "sha256" => Ok(Self::Sha256),
            "sha384" => Ok(Self::Sha384),
            "sha512" => Ok(Self::Sha512),
            "sha1" => Ok(Self::Sha1),
            "md5" => Ok(Self::Md5),
            other => Err(Error::UnknownDigest(other.to_owned())),
        }
    }
}

/// Who a peer is: the hash of its public key or certificate, the whole of what one peer is
/// told of another.
///
/// The canonical text form, and the [`Display`](fmt::Display) form, is `<alg>:<hash>`: the
/// algorithm name, a colon and lowercase hexadecimal, `sha256:3f15...`. For an X.509
/// certificate `openssl x509 -outform DER | sha256sum` reproduces the hex. [`FromStr`] also
/// accepts:
///
/// - bare hexadecimal of a supported digest's length (64 characters is SHA-256);
/// - hexadecimal pairs separated by colons (`AA:BB:...`), as most tools print it;
/// - for SHA-256 only, 52 base32 characters, grouped in fours by `-` or not
///   ([`to_base32_grouped`](PeerId::to_base32_grouped)), meant to be read aloud.
///
/// `FromStr` reads the digests of [`Digest::DEFAULT_ALLOWED`]: text that is the length of an MD5
/// digest, or names `md5`, is [`Error::DigestNotAllowed`]. [`parse_allowing`](PeerId::parse_allowing)
/// reads the digests a caller lists, MD5 among them. Equality is constant time.
#[derive(Clone, Copy, Eq, PartialOrd, Ord)]
pub struct PeerId {
    digest: Digest,
    bytes: [u8; 64],
}

impl core::hash::Hash for PeerId {
    fn hash<H: core::hash::Hasher>(&self, state: &mut H) {
        self.digest.hash(state);
        self.as_bytes().hash(state);
    }
}

impl PartialEq for PeerId {
    fn eq(&self, other: &Self) -> bool {
        // Both are compared whatever differs, so equality does not leak where it ends.
        bool::from(self.bytes.ct_eq(&other.bytes)) & (self.digest == other.digest)
    }
}

impl PeerId {
    /// The SHA-256 id of `data`.
    pub fn of(data: &[u8]) -> Self {
        Digest::Sha256.of(data)
    }

    /// A SHA-256 id from its 32 digest bytes.
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        let mut padded = [0u8; 64];
        padded[..32].copy_from_slice(&bytes);
        Self {
            digest: Digest::Sha256,
            bytes: padded,
        }
    }

    /// Reads `value` as [`FromStr`] does, with `allowed` as the digests it may be made with.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidId`] for text that is no id, [`Error::DigestNotAllowed`] for an id made
    /// with a digest outside `allowed`.
    pub fn parse_allowing(value: &str, allowed: &[Digest]) -> Result<Self, Error> {
        let id = parse(value)?;
        if allowed.contains(&id.digest) {
            Ok(id)
        } else {
            Err(Error::DigestNotAllowed(id.digest))
        }
    }

    /// The hash this id is made with.
    pub const fn digest(&self) -> Digest {
        self.digest
    }

    /// The digest bytes: 32 for SHA-256.
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.digest.size()]
    }

    /// Lowercase hexadecimal of the digest, without the name.
    pub fn hex(&self) -> String {
        HEXLOWER.encode(self.as_bytes())
    }

    /// The canonical form: the digest name, a colon and [`hex`](PeerId::hex).
    pub fn canonical(&self) -> String {
        format!("{}:{}", self.digest, self.hex())
    }

    /// SHA-256 only: 52 uppercase base32 characters in 13 groups of four separated by `-`,
    /// for screens that show it and for reading aloud. Any other digest gives its
    /// [`canonical`](PeerId::canonical) form.
    pub fn to_base32_grouped(&self) -> String {
        if self.digest != Digest::Sha256 {
            return self.canonical();
        }
        BASE32_NOPAD
            .encode(self.as_bytes())
            .as_bytes()
            .chunks(4)
            .map(|chunk| core::str::from_utf8(chunk).unwrap_or_default())
            .collect::<Vec<_>>()
            .join("-")
    }
}

impl fmt::Display for PeerId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.canonical())
    }
}

impl fmt::Debug for PeerId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "PeerId({})", self.canonical())
    }
}

impl FromStr for PeerId {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse_allowing(value, &Digest::DEFAULT_ALLOWED)
    }
}

fn parse(value: &str) -> Result<PeerId, Error> {
    let value = value.trim();
    let lower = value.to_ascii_lowercase();
    let (named, body) = match lower.split_once(':') {
        Some((name, rest))
            if !name.is_empty()
                && name.bytes().all(|b| b.is_ascii_alphanumeric())
                && name.len() > 2 =>
        {
            (Some(name.parse::<Digest>()?), rest)
        }
        _ => (None, lower.as_str()),
    };
    // Colon-separated pairs: `AA:BB:...`.
    let hex: String = if body.contains(':') {
        let pairs: Vec<&str> = body.split(':').collect();
        if !pairs
            .iter()
            .all(|pair| pair.len() == 2 && pair.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err(Error::InvalidId);
        }
        pairs.concat()
    } else {
        body.to_owned()
    };
    let is_hex = hex.bytes().all(|byte| byte.is_ascii_hexdigit());
    if let Some(digest) = named {
        return from_hex(&hex, Some(digest));
    }
    if is_hex && matches!(hex.len(), 32 | 40 | 64 | 96 | 128) {
        return from_hex(&hex, None);
    }
    from_base32(value)
}

fn from_hex(hex: &str, named: Option<Digest>) -> Result<PeerId, Error> {
    let digest = Digest::of_length(hex.len() / 2).ok_or(Error::InvalidId)?;
    if !hex.len().is_multiple_of(2) || named.is_some_and(|named| named != digest) {
        return Err(Error::InvalidId);
    }
    let mut bytes = [0u8; 64];
    HEXLOWER_PERMISSIVE
        .decode_mut(hex.as_bytes(), &mut bytes[..digest.size()])
        .map_err(|_| Error::InvalidId)?;
    Ok(PeerId { digest, bytes })
}

fn from_base32(value: &str) -> Result<PeerId, Error> {
    let letters: String = value
        .chars()
        .filter(|character| !matches!(character, '-' | ' ' | '\t' | '\n' | '\r'))
        .map(|character| character.to_ascii_uppercase())
        .collect();
    // 52 symbols carry 260 bits: the 256 of a SHA-256 digest and four padding bits, which the
    // decoder refuses unless they are zero.
    if letters.len() != 52 {
        return Err(Error::InvalidId);
    }
    let mut digest = [0u8; 32];
    BASE32_NOPAD
        .decode_mut(letters.as_bytes(), &mut digest)
        .map_err(|_| Error::InvalidId)?;
    Ok(PeerId::from_bytes(digest))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn colons(id: &PeerId) -> String {
        id.hex()
            .as_bytes()
            .chunks(2)
            .map(|pair| core::str::from_utf8(pair).unwrap().to_uppercase())
            .collect::<Vec<_>>()
            .join(":")
    }

    #[test]
    fn spellings_round_trip() {
        let id = PeerId::of(b"certificate");
        for spelling in [
            id.canonical(),
            id.hex(),
            id.hex().to_uppercase(),
            colons(&id),
            format!("sha256:{}", colons(&id)),
            id.to_base32_grouped(),
            id.to_base32_grouped().replace('-', "").to_lowercase(),
        ] {
            assert_eq!(spelling.parse::<PeerId>().unwrap(), id, "{spelling}");
        }
        assert_eq!(id.to_base32_grouped().len(), 52 + 12);
        assert_eq!(id.to_string(), id.canonical());
        assert!(id.to_string().starts_with("sha256:"));
    }

    #[test]
    fn other_digests_are_named_and_distinct() {
        for digest in [Digest::Sha384, Digest::Sha512, Digest::Sha1] {
            let id = digest.of(b"certificate");
            assert_eq!(id.digest(), digest);
            assert_eq!(id.as_bytes().len(), digest.size());
            assert!(id.to_string().starts_with(&format!("{digest}:")));
            for spelling in [id.canonical(), id.hex(), colons(&id)] {
                assert_eq!(spelling.parse::<PeerId>().unwrap(), id, "{spelling}");
            }
        }
        assert_ne!(Digest::Sha256.of(b"x"), Digest::Sha512.of(b"x"));
        // A name must agree with the length.
        let sha1 = Digest::Sha1.of(b"x").hex();
        assert!(format!("sha256:{sha1}").parse::<PeerId>().is_err());
    }

    #[test]
    fn malformed_ids_are_refused_and_md5_ids_are_not_read_by_default() {
        let id = PeerId::of(b"certificate");
        for bad in ["", "not-a-id", "sha256:abcd", "AA:BB:C", "sha256:zz"] {
            assert!(
                matches!(bad.parse::<PeerId>(), Err(Error::InvalidId)),
                "{bad}"
            );
        }
        let md5 = "b".repeat(32);
        for text in [md5.clone(), format!("md5:{md5}"), vec!["AB"; 16].join(":")] {
            assert!(
                matches!(
                    text.parse::<PeerId>(),
                    Err(Error::DigestNotAllowed(Digest::Md5))
                ),
                "{text}"
            );
        }
        let mut noncanonical = id.to_base32_grouped().replace('-', "");
        let last = noncanonical.pop().unwrap();
        noncanonical.push(if last == 'A' { 'B' } else { 'R' });
        assert!(noncanonical.parse::<PeerId>().is_err());
    }

    #[test]
    fn md5_ids_are_read_where_the_caller_lists_md5() {
        // The MD5 of the empty input.
        let empty = Digest::Md5.of(b"");
        assert_eq!(empty.hex(), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(empty.digest(), Digest::Md5);
        assert_eq!(empty.as_bytes().len(), 16);
        let allowed = [Digest::Sha256, Digest::Md5];
        let hex = empty.hex();
        let pairs = hex
            .as_bytes()
            .chunks(2)
            .map(|pair| core::str::from_utf8(pair).unwrap().to_uppercase())
            .collect::<Vec<_>>()
            .join(":");
        for text in [hex.clone(), format!("md5:{hex}"), pairs] {
            assert_eq!(
                PeerId::parse_allowing(&text, &allowed).unwrap(),
                empty,
                "{text}"
            );
            assert!(
                matches!(
                    text.parse::<PeerId>(),
                    Err(Error::DigestNotAllowed(Digest::Md5))
                ),
                "{text}"
            );
        }
        assert_eq!(empty.canonical(), format!("md5:{hex}"));
        assert_eq!(empty.canonical().parse::<PeerId>().ok(), None);
        assert_eq!(
            PeerId::parse_allowing(&empty.canonical(), &allowed).unwrap(),
            empty
        );
        // The list is the whole allowance: SHA-1 is out when the caller leaves it out.
        let sha1 = Digest::Sha1.of(b"x").canonical();
        assert!(sha1.parse::<PeerId>().is_ok());
        assert!(matches!(
            PeerId::parse_allowing(&sha1, &allowed),
            Err(Error::DigestNotAllowed(Digest::Sha1))
        ));
        // The default is the digests but MD5.
        assert!(!Digest::DEFAULT_ALLOWED.contains(&Digest::Md5));
        assert!(PeerId::of(b"x").canonical().parse::<PeerId>().is_ok());
    }
}
