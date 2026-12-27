//! Replacing known values in a stream of bytes, whatever the chunks it arrives in.

use alloc::sync::Arc;

use guacara_api::guatiao::Wipe;

/// What a masked value is written as.
pub const MASK: &[u8] = b"****";

/// The shortest value that is masked: a shorter one would hide ordinary text.
pub const MIN_MASKED: usize = 4;

/// The values to hide, kept in memory that is wiped when the last holder is dropped.
#[derive(Clone)]
pub struct Patterns(Arc<Held>);

struct Held(Vec<Vec<u8>>);

impl Drop for Held {
    fn drop(&mut self) {
        for pattern in &mut self.0 {
            pattern.wipe();
        }
    }
}

impl core::fmt::Debug for Patterns {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "Patterns({} values)", self.0.0.len())
    }
}

impl Patterns {
    /// The values to mask; those shorter than [`MIN_MASKED`] bytes are left out, and empty ones too.
    #[must_use]
    pub fn new<'a>(values: impl IntoIterator<Item = &'a [u8]>) -> Self {
        let mut kept: Vec<Vec<u8>> = Vec::new();
        for value in values {
            if value.len() >= MIN_MASKED && !kept.iter().any(|k| k == value) {
                kept.push(value.to_vec());
            }
        }
        Self(Arc::new(Held(kept)))
    }

    /// Whether there is nothing to mask.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.0.is_empty()
    }

    /// A masker for one stream.
    #[must_use]
    pub fn masker(&self) -> Masker {
        Masker {
            patterns: self.clone(),
            held: Vec::new(),
        }
    }
}

/// Masks one stream. Bytes that could be the start of a value are held back until the next chunk shows whether they
/// are, so a value split across chunks is still found; [`Masker::finish`] gives up what is left.
#[derive(Debug)]
pub struct Masker {
    patterns: Patterns,
    held: Vec<u8>,
}

impl Masker {
    /// Takes the next bytes of the stream and answers what may be written now.
    #[must_use]
    pub fn push(&mut self, chunk: &[u8]) -> Vec<u8> {
        self.held.extend_from_slice(chunk);
        self.scan(false)
    }

    /// The end of the stream: answers what was held back.
    #[must_use]
    pub fn finish(&mut self) -> Vec<u8> {
        self.scan(true)
    }

    fn scan(&mut self, last: bool) -> Vec<u8> {
        let patterns = &self.patterns.0.0;
        let held = &self.held;
        let mut out = Vec::with_capacity(held.len());
        let mut i = 0;
        while i < held.len() {
            let rest = &held[i..];
            let mut longest = 0;
            let mut partial = false;
            for pattern in patterns {
                if rest.starts_with(pattern) {
                    longest = longest.max(pattern.len());
                } else if pattern.len() > rest.len() && pattern.starts_with(rest) {
                    partial = true;
                }
            }
            if partial && !last {
                break;
            }
            if longest > 0 {
                out.extend_from_slice(MASK);
                i += longest;
            } else {
                out.push(held[i]);
                i += 1;
            }
        }
        let mut rest = self.held.split_off(i);
        self.held.wipe();
        core::mem::swap(&mut self.held, &mut rest);
        out
    }
}

impl Drop for Masker {
    fn drop(&mut self) {
        self.held.wipe();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(values: &[&str], chunks: &[&[u8]]) -> Vec<u8> {
        let patterns = Patterns::new(values.iter().map(|v| v.as_bytes()));
        let mut masker = patterns.masker();
        let mut out = Vec::new();
        for chunk in chunks {
            out.extend(masker.push(chunk));
        }
        out.extend(masker.finish());
        out
    }

    #[test]
    fn a_value_is_replaced() {
        assert_eq!(run(&["hunter22"], &[b"a hunter22 b"]), b"a **** b");
    }

    #[test]
    fn a_value_split_at_every_point_is_still_replaced() {
        let text = b"x=hunter22;y=hunter22";
        for cut in 1..text.len() {
            let (a, b) = text.split_at(cut);
            assert_eq!(run(&["hunter22"], &[a, b]), b"x=****;y=****", "cut {cut}");
        }
    }

    #[test]
    fn a_value_one_byte_at_a_time_is_still_replaced() {
        let chunks: Vec<&[u8]> = b"say hunter22 now".chunks(1).collect();
        assert_eq!(run(&["hunter22"], &chunks), b"say **** now");
    }

    #[test]
    fn a_near_miss_comes_out_whole() {
        assert_eq!(run(&["hunter22"], &[b"hunter2", b"3"]), b"hunter23");
        assert_eq!(run(&["hunter22"], &[b"hunter2"]), b"hunter2");
    }

    #[test]
    fn the_longest_value_wins() {
        assert_eq!(run(&["abcd", "abcdef"], &[b"-abcdef-"]), b"-****-");
    }

    #[test]
    fn short_values_are_not_masked() {
        let patterns = Patterns::new([b"abc".as_slice(), b"".as_slice()]);
        assert!(patterns.is_empty());
        assert_eq!(run(&["abc"], &[b"abc"]), b"abc");
    }

    #[test]
    fn several_values_and_binary_bytes() {
        assert_eq!(
            run(&["aaaa", "bbbb"], &[b"\x00aaaa\xffbb", b"bb\n"]),
            b"\x00****\xff****\n"
        );
    }
}
