//! Making a new secret value from the system's random source.

use guacara_api::guatiao::{Secret, Wipe};

/// The length of a generated value when none is asked for.
pub const DEFAULT_LENGTH: usize = 24;
/// The longest value that is generated.
pub const MAX_LENGTH: usize = 4096;

const LOWER: &str = "abcdefghijklmnopqrstuvwxyz";
const UPPER: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZ";
const DIGITS: &str = "0123456789";
const SYMBOLS: &str = "!#$%&()*+,-./:;<=>?@[]^_{|}~";

/// Why a value was not generated.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum GenerateError {
    /// The length is 0 or past [`MAX_LENGTH`].
    Length,
    /// The character set is empty, or has no more than one character.
    Charset,
    /// The system gave no randomness.
    Random,
}

impl core::fmt::Display for GenerateError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::Length => "the length is 0 or more than 4096",
            Self::Charset => "the character set needs at least two different characters",
            Self::Random => "the system gave no randomness",
        })
    }
}

impl core::error::Error for GenerateError {}

/// The characters a charset name stands for: `alnum` (the default), `alpha`, `lower`, `upper`, `digits`, `hex`,
/// `symbols` (letters, digits and punctuation). Any other text is the characters themselves.
#[must_use]
pub fn charset(name: &str) -> String {
    match name {
        "alnum" => [LOWER, UPPER, DIGITS].concat(),
        "alpha" => [LOWER, UPPER].concat(),
        "lower" => LOWER.to_owned(),
        "upper" => UPPER.to_owned(),
        "digits" => DIGITS.to_owned(),
        "hex" => "0123456789abcdef".to_owned(),
        "symbols" => [LOWER, UPPER, DIGITS, SYMBOLS].concat(),
        other => other.to_owned(),
    }
}

/// A random value of `length` characters (default [`DEFAULT_LENGTH`]) drawn evenly from `charset` (a name or the
/// characters, see [`charset`]; default `alnum`), from the operating system's random source.
///
/// # Errors
///
/// [`GenerateError`] for a length or a character set that cannot make a value, or when the system gives no randomness.
pub fn generate(length: Option<usize>, set: Option<&str>) -> Result<Secret<String>, GenerateError> {
    let length = length.unwrap_or(DEFAULT_LENGTH);
    if length == 0 || length > MAX_LENGTH {
        return Err(GenerateError::Length);
    }
    let mut chars: Vec<char> = charset(set.unwrap_or("alnum")).chars().collect();
    chars.sort_unstable();
    chars.dedup();
    if chars.len() < 2 || chars.len() > 4096 {
        return Err(GenerateError::Charset);
    }
    // Draw 16 bits and refuse the part that would favour the first characters.
    let size = chars.len();
    let limit = (0x1_0000 / size) * size;
    let mut value = String::with_capacity(length);
    let mut bytes = vec![0_u8; length * 2];
    while value.chars().count() < length {
        getrandom::fill(&mut bytes).map_err(|_| GenerateError::Random)?;
        for &pair in bytes.as_chunks::<2>().0 {
            let draw = usize::from(u16::from_le_bytes(pair));
            if draw < limit && value.chars().count() < length {
                value.push(chars[draw % size]);
            }
        }
    }
    bytes.wipe();
    Ok(Secret::new(value))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_has_the_length_and_the_characters_asked() {
        let value = generate(Some(40), Some("digits")).unwrap();
        assert_eq!(value.expose().chars().count(), 40);
        assert!(value.expose().chars().all(|c| c.is_ascii_digit()));
        let default = generate(None, None).unwrap();
        assert_eq!(default.expose().len(), DEFAULT_LENGTH);
        assert!(default.expose().chars().all(|c| c.is_ascii_alphanumeric()));
    }

    #[test]
    fn a_charset_of_characters_is_taken_literally() {
        let value = generate(Some(30), Some("xy")).unwrap();
        assert!(value.expose().chars().all(|c| c == 'x' || c == 'y'));
    }

    #[test]
    fn two_values_differ() {
        assert_ne!(
            generate(Some(32), None).unwrap().expose(),
            generate(Some(32), None).unwrap().expose()
        );
    }

    #[test]
    fn what_cannot_make_a_value_is_refused() {
        assert_eq!(generate(Some(0), None), Err(GenerateError::Length));
        assert_eq!(
            generate(Some(MAX_LENGTH + 1), None),
            Err(GenerateError::Length)
        );
        assert_eq!(generate(Some(8), Some("")), Err(GenerateError::Charset));
        assert_eq!(generate(Some(8), Some("aaa")), Err(GenerateError::Charset));
    }
}
