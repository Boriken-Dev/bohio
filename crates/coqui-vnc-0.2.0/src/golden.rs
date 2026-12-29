//! Golden frames stored as hex text (`tests/golden_fixtures/*.hex`), decoded here for the tests.

/// The bytes of a hex fixture; whitespace between digits is ignored.
pub(crate) fn hex(text: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(text.len() / 2);
    let mut high = None;
    for byte in text.bytes().filter(|byte| !byte.is_ascii_whitespace()) {
        let digit = match byte {
            b'0'..=b'9' => byte - b'0',
            b'a'..=b'f' => byte - b'a' + 10,
            other => panic!("not a lowercase hex digit: {other:#x}"),
        };
        match high.take() {
            None => high = Some(digit),
            Some(high) => bytes.push(high << 4 | digit),
        }
    }
    assert!(high.is_none(), "an odd number of hex digits");
    bytes
}
