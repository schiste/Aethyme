//! Digests and lower-case hex.

use super::*;

pub(super) fn digest_text(s: &str) -> Result<(), ExchangeError> {
    if s.len() != 64
        || !s
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(invalid("object digest"));
    }
    Ok(())
}

pub(super) fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    }
}

pub(super) fn decode_lower_hex(value: &str, max_bytes: usize) -> Result<Vec<u8>, ExchangeError> {
    if !value.len().is_multiple_of(2) || value.len() / 2 > max_bytes {
        return Err(ExchangeError::Limit);
    }
    let mut decoded = Vec::with_capacity(value.len() / 2);
    for pair in value.as_bytes().as_chunks::<2>().0 {
        let Some(high) = hex_digit(pair[0]) else {
            return Err(invalid("lowercase hex payload"));
        };
        let Some(low) = hex_digit(pair[1]) else {
            return Err(invalid("lowercase hex payload"));
        };
        decoded.push((high << 4) | low);
    }
    Ok(decoded)
}

pub(super) fn lower_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push(HEX[(byte >> 4) as usize] as char);
        text.push(HEX[(byte & 0x0f) as usize] as char);
    }
    text
}
