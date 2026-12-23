//! The one form in which chut reads 32 bytes: 64 lowercase hexadecimal digits.

/// Fills `bytes` from `digits`, and returns whether they had exactly that form. It
/// writes in place, so that a secret leaves no copy behind.
#[must_use]
pub fn decode(digits: &[u8], bytes: &mut [u8; 32]) -> bool {
    let value = |digit: u8| match digit {
        b'0'..=b'9' => Some(digit - b'0'),
        b'a'..=b'f' => Some(digit - b'a' + 10),
        _ => None,
    };
    let (pairs, []) = digits.as_chunks::<2>() else {
        return false;
    };
    pairs.len() == bytes.len()
        && pairs
            .iter()
            .zip(bytes)
            .all(|([high, low], byte)| match (value(*high), value(*low)) {
                (Some(high), Some(low)) => {
                    *byte = high << 4 | low;
                    true
                }
                _ => false,
            })
}
