//! One-time codes from an item's seed: TOTP (RFC 6238) over HOTP (RFC 4226).
//!
//! A seed is an `otpauth://totp/` address, which may name its `algorithm` (`SHA1`, `SHA256`, `SHA512`), `digits` and
//! `period`, or the bare base32 secret, which means SHA-1, 6 digits and 30 seconds. Other forms (`otpauth://hotp/`,
//! `steam://`) make no code.

use hmac::{Hmac, KeyInit, Mac};
use percent_encoding::percent_decode_str;
use sha1::Sha1;
use sha2::{Sha256, Sha512};
use zeroize::Zeroizing;

/// The hash a code is made with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Algorithm {
    Sha1,
    Sha256,
    Sha512,
}

/// What a seed says: the secret, and how its codes are made.
pub(crate) struct Totp {
    secret: Zeroizing<Vec<u8>>,
    digits: u32,
    period: u64,
    algorithm: Algorithm,
}

/// The base32 secret, read loosely as authenticator apps do: case, spaces and padding are ignored.
fn base32(text: &str) -> Option<Zeroizing<Vec<u8>>> {
    let clean: Zeroizing<String> = Zeroizing::new(
        text.chars()
            .filter(|c| !c.is_whitespace() && *c != '=' && *c != '-')
            .map(|c| c.to_ascii_uppercase())
            .collect(),
    );
    let mut spec = data_encoding::BASE32_NOPAD.specification();
    spec.check_trailing_bits = false;
    let secret = spec.encoding().ok()?.decode(clean.as_bytes()).ok()?;
    (!secret.is_empty()).then(|| Zeroizing::new(secret))
}

impl Totp {
    /// What `seed` says, or `None` for a seed that makes no code.
    pub(crate) fn parse(seed: &str) -> Option<Self> {
        let seed = seed.trim();
        let Some(rest) = seed
            .get(..15)
            .filter(|scheme| scheme.eq_ignore_ascii_case("otpauth://totp/"))
            .map(|_| &seed[15..])
        else {
            if seed.contains("://") {
                return None;
            }
            return Some(Self {
                secret: base32(seed)?,
                digits: 6,
                period: 30,
                algorithm: Algorithm::Sha1,
            });
        };
        let query = rest.split_once('?').map_or("", |(_, query)| query);
        let mut totp = Self {
            secret: Zeroizing::new(Vec::new()),
            digits: 6,
            period: 30,
            algorithm: Algorithm::Sha1,
        };
        for pair in query.split('&') {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            let value: Zeroizing<String> =
                Zeroizing::new(percent_decode_str(value).decode_utf8_lossy().into_owned());
            match name.to_ascii_lowercase().as_str() {
                "secret" => totp.secret = base32(&value)?,
                "digits" => {
                    totp.digits = value
                        .parse()
                        .ok()
                        .filter(|digits| (1..=10).contains(digits))?;
                }
                "period" => totp.period = value.parse().ok().filter(|period| *period > 0)?,
                "algorithm" => {
                    totp.algorithm = match value.to_ascii_uppercase().as_str() {
                        "SHA1" => Algorithm::Sha1,
                        "SHA256" => Algorithm::Sha256,
                        "SHA512" => Algorithm::Sha512,
                        _ => return None,
                    };
                }
                _ => {}
            }
        }
        (!totp.secret.is_empty()).then_some(totp)
    }

    /// The code at `unix` seconds since the epoch.
    pub(crate) fn code_at(&self, unix: u64) -> Zeroizing<String> {
        let code = hotp(&self.secret, unix / self.period, self.algorithm);
        let modulus = 10_u64.pow(self.digits);
        Zeroizing::new(format!(
            "{:0width$}",
            u64::from(code) % modulus,
            width = self.digits as usize
        ))
    }

    /// The seconds from `unix` to the end of the code's period.
    pub(crate) fn left_at(&self, unix: u64) -> u64 {
        self.period - unix % self.period
    }
}

/// HOTP's 31-bit value for `counter` (RFC 4226, section 5.3), before it is cut to digits.
fn hotp(secret: &[u8], counter: u64, algorithm: Algorithm) -> u32 {
    fn mac<M: Mac + KeyInit>(secret: &[u8], counter: u64) -> Zeroizing<Vec<u8>> {
        // Any key length is accepted by HMAC.
        let mut mac = <M as KeyInit>::new_from_slice(secret).unwrap_or_else(|_| unreachable!());
        mac.update(&counter.to_be_bytes());
        Zeroizing::new(mac.finalize().into_bytes().to_vec())
    }
    let digest = match algorithm {
        Algorithm::Sha1 => mac::<Hmac<Sha1>>(secret, counter),
        Algorithm::Sha256 => mac::<Hmac<Sha256>>(secret, counter),
        Algorithm::Sha512 => mac::<Hmac<Sha512>>(secret, counter),
    };
    let offset = usize::from(digest[digest.len() - 1] & 0x0f);
    u32::from_be_bytes([
        digest[offset] & 0x7f,
        digest[offset + 1],
        digest[offset + 2],
        digest[offset + 3],
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seed_of(secret: &[u8], algorithm: &str) -> String {
        format!(
            "otpauth://totp/Example:alice?secret={}&algorithm={algorithm}&digits=8&period=30",
            data_encoding::BASE32_NOPAD.encode(secret)
        )
    }

    /// RFC 6238, appendix B: every time of the table, for each of the three hashes, with its seed.
    #[test]
    fn codes_are_the_rfc_6238_vectors() {
        let table: [(u64, &str, &str, &str); 6] = [
            (59, "94287082", "46119246", "90693936"),
            (1_111_111_109, "07081804", "68084774", "25091201"),
            (1_111_111_111, "14050471", "67062674", "99943326"),
            (1_234_567_890, "89005924", "91819424", "93441116"),
            (2_000_000_000, "69279037", "90698825", "38618901"),
            (20_000_000_000, "65353130", "77737706", "47863826"),
        ];
        let sha1 = Totp::parse(&seed_of(b"12345678901234567890", "SHA1")).expect("a seed");
        let sha256 =
            Totp::parse(&seed_of(b"12345678901234567890123456789012", "SHA256")).expect("a seed");
        let sha512 = Totp::parse(&seed_of(
            b"1234567890123456789012345678901234567890123456789012345678901234",
            "sha512",
        ))
        .expect("a seed");
        for (time, one, two, five) in table {
            assert_eq!(&*sha1.code_at(time), one, "SHA-1 at {time}");
            assert_eq!(&*sha256.code_at(time), two, "SHA-256 at {time}");
            assert_eq!(&*sha512.code_at(time), five, "SHA-512 at {time}");
        }
    }

    /// RFC 4226, appendix D: HOTP of the counters 0 to 9, six digits.
    #[test]
    fn hotp_values_are_the_rfc_4226_vectors() {
        let expected = [
            755_224, 287_082, 359_152, 969_429, 338_314, 254_676, 287_922, 162_583, 399_871,
            520_489,
        ];
        for (counter, code) in expected.into_iter().enumerate() {
            let value = hotp(b"12345678901234567890", counter as u64, Algorithm::Sha1);
            assert_eq!(value % 1_000_000, code, "counter {counter}");
        }
    }

    #[test]
    fn a_bare_seed_is_sha1_six_digits_thirty_seconds_read_loosely() {
        let bare = Totp::parse("gezd gnbv gy3t qojq gezd gnbv gy3t qojq").expect("a seed");
        assert_eq!(bare.algorithm, Algorithm::Sha1);
        assert_eq!(&*bare.code_at(59), "287082");
        assert_eq!(bare.left_at(59), 1);
        assert_eq!(bare.left_at(60), 30);
    }

    #[test]
    fn an_address_names_its_digits_and_period() {
        let totp = Totp::parse(
            "otpauth://totp/x?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&digits=8&period=60",
        )
        .expect("a seed");
        assert_eq!(totp.code_at(59).len(), 8);
        assert_eq!(totp.left_at(59), 1);
        assert_eq!(totp.left_at(61), 59);
    }

    #[test]
    fn what_makes_no_code_is_none() {
        for seed in [
            "",
            "otpauth://hotp/x?secret=GEZDGNBV&counter=1",
            "steam://GEZDGNBVGY3TQOJQ",
            "otpauth://totp/x?digits=6",
            "otpauth://totp/x?secret=GEZDGNBV&algorithm=MD5",
            "otpauth://totp/x?secret=GEZDGNBV&period=0",
            "not base32 !",
        ] {
            assert!(Totp::parse(seed).is_none(), "{seed:?}");
        }
    }
}
