//! Token boundaries.

/// End of the identifier sub-token that starts at `at`.
pub(super) fn sub_token_end(bytes: &[u8], at: usize) -> usize {
    let mut end = at + 1;
    while end < bytes.len() {
        let (prev, ch) = (bytes[end - 1], bytes[end]);
        let next_lower = bytes.get(end + 1).is_some_and(u8::is_ascii_lowercase);
        if !ch.is_ascii_alphanumeric()
            || (ch.is_ascii_uppercase() && prev.is_ascii_lowercase())
            || (ch.is_ascii_uppercase() && prev.is_ascii_uppercase() && next_lower)
            || (ch.is_ascii_alphabetic() && prev.is_ascii_digit())
        {
            break;
        }
        end += 1;
    }
    end
}

/// Identifier-ish tokens (runs of ASCII alphanumerics and `_`) in `line`:
/// the length unit of the code and comment fields.
pub(in crate::explore) fn token_count(line: &str) -> u32 {
    let mut count = 0;
    let mut inside = false;
    for byte in line.bytes() {
        let word = byte.is_ascii_alphanumeric() || byte == b'_';
        if word && !inside {
            count += 1;
        }
        inside = word;
    }
    count
}
